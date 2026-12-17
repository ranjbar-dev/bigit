"use client";
import { useEffect, useId, useState } from "react";
import Link from "next/link";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlarmClock,
  AlarmClockOff,
  CalendarDays,
  Check,
  CheckCheck,
  EllipsisVertical,
  FolderGit2,
  ListTodo,
  Pencil,
  Plus,
  Trash2,
  Undo2,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { describeFailure, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { LoadMore, usePages } from "@/features/shared/pages";
import { UserAvatar } from "@/features/profile/avatar";
import { CountTabs, StateBadge, TimeAgo } from "@/features/issues/components";
import { MrStateBadge } from "@/features/merge_requests/components";
import { useAccount } from "@/features/auth/account";
import { useFormat } from "@/features/shared/format";
import { UserPicker } from "@/features/users/user-picker";
import type { PickerUser } from "@/features/users/queries";
import { api, complete, read, type Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import { PersonalTodoDialog, useLinkableProjects } from "./personal";
import {
  SNOOZE_LABELS,
  snoozeUntil,
  snoozeUntilDate,
  type SnoozePreset,
} from "./snooze";

type Todo = Models["Todo"];

/**
 * What the author did, for every action a to-do can carry (the `todos.action`
 * check in the database; GitLab's wording). The server never creates
 * `approval_required`: BiGit has no approval rules that name people.
 */
const ACTIONS: Record<string, string> = {
  assigned: "assigned you",
  mentioned: "mentioned you on",
  directly_addressed: "mentioned you on",
  review_requested: "requested a review of",
  approval_required: "set you as an approver for",
  build_failed: "had a failed pipeline on",
  marked: "added a to-do for",
  unmergeable: "can’t merge",
};

/** The action filter's choices, in GitLab's order. */
const ACTION_FILTERS: [string, string][] = [
  ["assigned", "Assigned"],
  ["mentioned", "Mentioned"],
  ["directly_addressed", "Directly addressed"],
  ["review_requested", "Review requested"],
  ["build_failed", "Pipeline failed"],
  ["unmergeable", "Merge failed"],
  ["marked", "Added"],
  ["personal", "Personal"],
];

/** The wording when the author is the reader ("You …"). */
const OWN_ACTIONS: Record<string, string> = {
  assigned: "assigned yourself",
  mentioned: "mentioned yourself on",
  directly_addressed: "mentioned yourself on",
  review_requested: "requested your own review of",
};

/** To-dos BiGit creates itself, so no person is named. */
const SYSTEM_ACTIONS: Record<string, string> = {
  build_failed: "The pipeline failed in",
  unmergeable: "The automatic merge failed for",
};

/** Who did what: `who` is empty for to-dos no person caused. */
export function todoSummary(
  todo: Pick<Todo, "action_name" | "author">,
  me?: number,
): { who: string; what: string } {
  const action = todo.action_name;
  if (Object.hasOwn(SYSTEM_ACTIONS, action))
    return { who: "", what: SYSTEM_ACTIONS[action] };
  if (todo.author.id !== me)
    return { who: todo.author.name, what: todoAction(action) };
  return {
    who: "You",
    what: Object.hasOwn(OWN_ACTIONS, action)
      ? OWN_ACTIONS[action]
      : todoAction(action),
  };
}

/** The verb phrase for a to-do's action ("updated" for an unknown one). */
export function todoAction(action: string) {
  return Object.hasOwn(ACTIONS, action) ? ACTIONS[action] : "updated";
}

/** The page a to-do points at, with the note anchor when there is one. */
export function todoHref(todo: Todo) {
  if (!todo.target || !todo.project) return undefined;
  const view = todo.target_type === "issue" ? "issues" : "merge_requests";
  return (
    "/" +
    todo.project.full_path +
    "/-/" +
    view +
    "/" +
    String(todo.target.iid) +
    (todo.note_id ? "#note_" + String(todo.note_id) : "")
  );
}

/** A to-do's name: the personal title, or the issue or merge request title. */
export function todoTitle(todo: Todo) {
  return todo.title ?? todo.target?.title ?? "To-do";
}

type Tab = "pending" | "snoozed" | "done";
type BulkAction = "done" | "restore" | "snooze" | "unsnooze";
const FILTER_KEYS = ["type", "action", "project_id", "author_id", "sort"];

/** Today's date (`YYYY-MM-DD`) in the browser's time zone. */
function today() {
  const now = new Date();
  return [
    now.getFullYear(),
    String(now.getMonth() + 1).padStart(2, "0"),
    String(now.getDate()).padStart(2, "0"),
  ].join("-");
}

function useBulk() {
  const client = useQueryClient();
  return useMutation({
    mutationFn: ({
      ids,
      action,
      until,
    }: {
      ids: number[];
      action: BulkAction;
      until?: string;
    }) =>
      read(
        api.POST("/api/v1/todos/bulk", {
          body: { ids, action, snoozed_until: until ?? null },
        }),
      ),
    onSuccess: (result, { action }) => {
      const n = result.updated;
      const items = n === 1 ? "1 to-do" : String(n) + " to-dos";
      toast.success(
        action === "done"
          ? items + " marked as done"
          : action === "restore"
            ? items + " restored"
            : action === "snooze"
              ? items + " snoozed"
              : items + " woken up",
      );
    },
    onError: (error) => {
      toast.error("The to-dos couldn’t be changed. " + describeFailure(error));
    },
    onSettled: () => client.invalidateQueries({ queryKey: ["todos"] }),
  });
}

/** "Snooze" choices: presets and a date. */
function SnoozeItems({ onSnooze }: { onSnooze: (until: string) => void }) {
  return (
    <>
      {(Object.keys(SNOOZE_LABELS) as SnoozePreset[]).map((preset) => (
        <DropdownMenuItem
          key={preset}
          onSelect={() => {
            onSnooze(snoozeUntil(preset));
          }}
        >
          <AlarmClock />
          {SNOOZE_LABELS[preset]}
        </DropdownMenuItem>
      ))}
    </>
  );
}

/** Snooze until a chosen date (the bulk bar and the row menu share it). */
function SnoozeDate({ onSnooze }: { onSnooze: (until: string) => void }) {
  const id = useId();
  const [date, setDate] = useState("");
  const until = snoozeUntilDate(date);
  return (
    <div className="flex items-center gap-2 px-2.5 py-1.5">
      <label htmlFor={id} className="sr-only">
        Snooze until a date
      </label>
      <Input
        id={id}
        type="date"
        min={today()}
        value={date}
        onChange={(event) => {
          setDate(event.target.value);
        }}
        onKeyDown={(event) => {
          event.stopPropagation();
        }}
        className="h-8"
      />
      <Button
        variant="outline"
        className="h-8 px-2"
        disabled={!until || new Date(until) <= new Date()}
        onClick={() => {
          if (until) onSnooze(until);
        }}
      >
        Snooze
      </Button>
    </div>
  );
}

function TodoMenu({
  todo,
  tab,
  bulk,
  onEdit,
}: {
  todo: Todo;
  tab: Tab;
  bulk: ReturnType<typeof useBulk>;
  onEdit: () => void;
}) {
  const client = useQueryClient();
  const remove = useMutation({
    mutationFn: () =>
      complete(
        api.DELETE("/api/v1/todos/{id}", { params: { path: { id: todo.id } } }),
      ),
    onSuccess: () => {
      toast.success("To-do deleted");
    },
    onError: (error) => {
      toast.error("The to-do couldn’t be deleted. " + describeFailure(error));
    },
    onSettled: () => client.invalidateQueries({ queryKey: ["todos"] }),
  });
  const personal = todo.target_type === "personal";
  const snooze = (until: string) => {
    bulk.mutate({ ids: [todo.id], action: "snooze", until });
  };
  if (tab === "done" && !personal) return null;
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          variant="ghost"
          size="icon"
          className="size-9"
          aria-label={"More actions: " + todoTitle(todo)}
        >
          <EllipsisVertical />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        {tab === "pending" && <SnoozeItems onSnooze={snooze} />}
        {tab === "pending" && <SnoozeDate onSnooze={snooze} />}
        {tab === "snoozed" && (
          <DropdownMenuItem
            onSelect={() => {
              bulk.mutate({ ids: [todo.id], action: "unsnooze" });
            }}
          >
            <AlarmClockOff />
            Remove snooze
          </DropdownMenuItem>
        )}
        {personal && (
          <>
            {tab !== "done" && <DropdownMenuSeparator />}
            <DropdownMenuItem onSelect={onEdit}>
              <Pencil />
              Edit
            </DropdownMenuItem>
            <DropdownMenuItem
              className="text-red-700 dark:text-red-400"
              onSelect={() => {
                remove.mutate();
              }}
            >
              <Trash2 />
              Delete
            </DropdownMenuItem>
          </>
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function TodoRow({
  todo,
  tab,
  me,
  selected,
  onSelect,
  bulk,
}: {
  todo: Todo;
  tab: Tab;
  me?: number;
  selected: boolean;
  onSelect: (selected: boolean) => void;
  bulk: ReturnType<typeof useBulk>;
}) {
  const format = useFormat();
  const [editing, setEditing] = useState(false);
  const personal = todo.target_type === "personal";
  const title = todoTitle(todo);
  const href = todoHref(todo);
  const overdue =
    personal && tab !== "done" && !!todo.due_date && todo.due_date < today();
  return (
    <li
      className={cn(
        "flex flex-wrap items-start gap-3 p-4",
        selected && "bg-indigo-50/60 dark:bg-indigo-400/5",
      )}
    >
      <input
        type="checkbox"
        aria-label={"Select: " + title}
        checked={selected}
        onChange={(event) => {
          onSelect(event.target.checked);
        }}
        className="mt-2 size-4 shrink-0 accent-indigo-600"
      />
      {personal ? (
        <span className="grid size-8 shrink-0 place-items-center rounded-full bg-indigo-50 text-accent dark:bg-indigo-400/10">
          <ListTodo size={16} aria-hidden />
        </span>
      ) : (
        <UserAvatar user={todo.author} size={32} />
      )}
      <div className="grid min-w-0 flex-1 basis-[calc(100%-5rem)] gap-1 sm:basis-0">
        {personal ? (
          <p className="text-muted wrap-anywhere">
            Your to-do
            {todo.project && (
              <>
                {" in "}
                <Link
                  href={"/" + todo.project.full_path}
                  className="inline-flex items-center gap-1 font-medium text-zinc-950 hover:underline dark:text-zinc-50"
                >
                  <FolderGit2 size={13} aria-hidden />
                  {todo.project.full_path}
                </Link>
              </>
            )}
            {" · "}
            <TimeAgo value={todo.created_at} />
          </p>
        ) : (
          (() => {
            const { who, what } = todoSummary(todo, me);
            return (
              <p className="text-muted wrap-anywhere">
                {who && (
                  <>
                    <strong className="font-semibold text-zinc-950 dark:text-zinc-50">
                      {who}
                    </strong>{" "}
                  </>
                )}
                {what}{" "}
                <span className="font-medium text-zinc-950 dark:text-zinc-50">
                  {todo.project?.full_path}
                  {todo.target_type === "issue" ? "#" : "!"}
                  {todo.target?.iid}
                </span>
                {" · "}
                <TimeAgo value={todo.created_at} />
              </p>
            );
          })()
        )}
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          {todo.target &&
            todo.target.state !== "opened" &&
            (todo.target_type === "mr" ? (
              <MrStateBadge state={todo.target.state} />
            ) : (
              <StateBadge state={todo.target.state} />
            ))}
          {href ? (
            <Link
              href={href}
              className="min-w-0 font-semibold wrap-anywhere hover:text-accent hover:underline"
            >
              {title}
            </Link>
          ) : (
            <span className="min-w-0 font-semibold wrap-anywhere">{title}</span>
          )}
        </div>
        {personal && todo.description && (
          <p className="text-sm whitespace-pre-line text-muted wrap-anywhere">
            {todo.description}
          </p>
        )}
        {(todo.due_date || (tab === "snoozed" && todo.snoozed_until)) && (
          <p className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
            {todo.due_date && (
              <span
                className={cn(
                  "inline-flex items-center gap-1",
                  overdue
                    ? "font-medium text-red-700 dark:text-red-400"
                    : "text-muted",
                )}
              >
                <CalendarDays size={13} aria-hidden />
                {overdue ? "Overdue: " : "Due "}
                {format.date(todo.due_date)}
              </span>
            )}
            {tab === "snoozed" && todo.snoozed_until && (
              <span className="inline-flex items-center gap-1 text-muted">
                <AlarmClock size={13} aria-hidden />
                Snoozed until {format.dateTime(todo.snoozed_until)}
              </span>
            )}
          </p>
        )}
      </div>
      <div className="ml-12 flex items-center gap-1 sm:ml-0">
        <Button
          variant="outline"
          className="h-9 px-3"
          aria-label={(tab === "done" ? "Restore: " : "Mark as done: ") + title}
          disabled={bulk.isPending}
          onClick={() => {
            bulk.mutate({
              ids: [todo.id],
              action: tab === "done" ? "restore" : "done",
            });
          }}
        >
          {tab === "done" ? <Undo2 /> : <Check />}
          {tab === "done" ? "Restore" : "Mark as done"}
        </Button>
        <TodoMenu
          todo={todo}
          tab={tab}
          bulk={bulk}
          onEdit={() => {
            setEditing(true);
          }}
        />
      </div>
      {personal && (
        <PersonalTodoDialog
          todo={todo}
          open={editing}
          onOpenChange={setEditing}
        />
      )}
    </li>
  );
}

function Filters({
  params,
  set,
  authors,
}: {
  params: URLSearchParams;
  set: (key: string, value: string) => void;
  authors: Models["UserRef"][];
}) {
  const ids = useId();
  const projects = useLinkableProjects(true);
  const authorId = Number(params.get("author_id")) || 0;
  const [author, setAuthor] = useState<PickerUser[]>([]);
  // The URL has the ID only; show the name once a listed to-do names them.
  useEffect(() => {
    if (!authorId) {
      setAuthor([]);
      return;
    }
    setAuthor((current) => {
      if (current[0]?.id === authorId && current[0].name) return current;
      const known = authors.find((user) => user.id === authorId);
      return [
        known ?? {
          id: authorId,
          username: "",
          name: "User #" + String(authorId),
        },
      ];
    });
  }, [authorId, authors]);
  const select = (key: string, label: string, options: [string, string][]) => (
    <div className="grid gap-1">
      <label htmlFor={ids + key} className="text-xs font-medium text-muted">
        {label}
      </label>
      <Select
        id={ids + key}
        value={params.get(key) ?? ""}
        onChange={(event) => {
          set(key, event.target.value);
        }}
        className="h-9"
      >
        {options.map(([value, text]) => (
          <option key={value} value={value}>
            {text}
          </option>
        ))}
      </Select>
    </div>
  );
  return (
    <div
      role="group"
      aria-label="Filter to-dos"
      className="grid gap-3 sm:grid-cols-2 lg:grid-cols-5"
    >
      {select("type", "Type", [
        ["", "All types"],
        ["issue", "Issues"],
        ["mr", "Merge requests"],
        ["personal", "Personal"],
      ])}
      {select("action", "Action", [["", "Any action"], ...ACTION_FILTERS])}
      {select("project_id", "Project", [
        ["", "Any project"],
        ...(projects.data ?? []).map((p): [string, string] => [
          String(p.id),
          p.full_path,
        ]),
      ])}
      <div className="grid gap-1">
        <span className="text-xs font-medium text-muted">Author</span>
        <UserPicker
          label="Author"
          source={{ kind: "instance" }}
          value={author}
          onChange={(value) => {
            setAuthor(value);
            set("author_id", value[0] ? String(value[0].id) : "");
          }}
          placeholder="Any author"
          className="min-w-0"
        />
      </div>
      {select("sort", "Sort", [
        ["", "Newest first"],
        ["created_asc", "Oldest first"],
      ])}
    </div>
  );
}

/**
 * `/dashboard/todos`: GitLab's To-Do List (To Do, Snoozed and Done) with
 * filters, sort, bulk actions and snooze, plus personal to-dos the user writes
 * themselves.
 */
export function TodosPage() {
  const params = useSearchParams();
  const pathname = usePathname();
  const router = useRouter();
  const state = params.get("state");
  const tab: Tab = state === "done" || state === "snoozed" ? state : "pending";
  const filters = Object.fromEntries(
    FILTER_KEYS.flatMap((key) => {
      const value = params.get(key);
      return value ? [[key, value]] : [];
    }),
  );
  const key = ["todos", tab, filters];
  const account = useAccount();
  const count = useQuery({
    queryKey: ["todos", "count"],
    staleTime: 30000,
    queryFn: () => read(api.GET("/api/v1/todos/count")),
  });
  const list = usePages<Todo>(
    key,
    (query) =>
      api.GET("/api/v1/todos", {
        params: {
          query: {
            ...query,
            state: tab,
            type: filters.type,
            action: filters.action,
            sort: filters.sort,
            project_id: filters.project_id
              ? Number(filters.project_id)
              : undefined,
            author_id: filters.author_id
              ? Number(filters.author_id)
              : undefined,
          },
        },
      }),
    { scope: 1 },
  );
  const bulk = useBulk();
  const client = useQueryClient();
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const view = JSON.stringify(key);
  // A new tab or filter starts a new selection.
  useEffect(() => {
    setSelected(new Set());
  }, [view]);
  const all = useMutation({
    mutationFn: () => complete(api.POST("/api/v1/todos/mark_all_done")),
    onSuccess: () => {
      toast.success("Everything is done");
    },
    onError: (error) => {
      toast.error(
        "To-dos couldn’t be marked as done. " + describeFailure(error),
      );
    },
    onSettled: () => client.invalidateQueries({ queryKey: ["todos"] }),
  });
  const href = (next: URLSearchParams) =>
    pathname + (next.size ? "?" + next.toString() : "");
  const set = (name: string, value: string) => {
    const next = new URLSearchParams(params);
    if (value) next.set(name, value);
    else next.delete(name);
    router.replace(href(next));
  };
  const tabHref = (value: Tab) => {
    const next = new URLSearchParams(params);
    if (value === "pending") next.delete("state");
    else next.set("state", value);
    return href(next);
  };
  const items = list.items;
  const ids = items.map((todo) => todo.id);
  const chosen = ids.filter((id) => selected.has(id));
  const filtered = Object.keys(filters).some((k) => k !== "sort");
  const run = (action: BulkAction, until?: string) => {
    bulk.mutate(
      { ids: chosen, action, until },
      {
        onSuccess: () => {
          setSelected(new Set());
        },
      },
    );
  };
  return (
    <div className="grid min-w-0 gap-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="grid gap-1">
          <h1 className="text-2xl font-semibold tracking-tight">To-Do List</h1>
          <p className="text-muted">
            Issues, merge requests and your own to-dos that need your attention.
          </p>
        </div>
        <div className="flex flex-wrap gap-2">
          {tab === "pending" && items.length > 0 && !filtered && (
            <Button
              variant="outline"
              disabled={all.isPending}
              onClick={() => {
                all.mutate();
              }}
            >
              <CheckCheck />
              Mark all as done
            </Button>
          )}
          <PersonalTodoDialog
            trigger={
              <Button>
                <Plus />
                New to-do
              </Button>
            }
          />
        </div>
      </div>
      <div className="border-b border-line">
        <CountTabs
          label="To-do state"
          current={tab}
          href={tabHref}
          tabs={[
            { value: "pending", label: "To Do", count: count.data?.pending },
            { value: "snoozed", label: "Snoozed" },
            { value: "done", label: "Done" },
          ]}
        />
      </div>
      <Filters
        params={params}
        set={set}
        authors={items.map((todo) => todo.author)}
      />
      {list.isPending ? (
        <Loading variant="page" />
      ) : list.isError ? (
        <Retry error={list.error} refetch={list.refetch} />
      ) : items.length ? (
        <>
          <Panel className="p-0 sm:p-0">
            <div className="flex min-h-14 flex-wrap items-center gap-3 border-b border-line px-4 py-2">
              <input
                type="checkbox"
                aria-label="Select all to-dos on this page"
                checked={chosen.length === ids.length}
                ref={(box) => {
                  if (box)
                    box.indeterminate =
                      chosen.length > 0 && chosen.length < ids.length;
                }}
                onChange={(event) => {
                  setSelected(new Set(event.target.checked ? ids : []));
                }}
                className="size-4 accent-indigo-600"
              />
              <span className="text-sm text-muted" aria-live="polite">
                {chosen.length
                  ? String(chosen.length) + " selected"
                  : "Select to-dos to change several at once"}
              </span>
              {chosen.length > 0 && (
                <div className="ml-auto flex flex-wrap gap-2">
                  {tab === "done" ? (
                    <Button
                      variant="outline"
                      className="h-9 px-3"
                      disabled={bulk.isPending}
                      onClick={() => {
                        run("restore");
                      }}
                    >
                      <Undo2 />
                      Restore selected
                    </Button>
                  ) : (
                    <Button
                      variant="outline"
                      className="h-9 px-3"
                      disabled={bulk.isPending}
                      onClick={() => {
                        run("done");
                      }}
                    >
                      <Check />
                      Mark selected as done
                    </Button>
                  )}
                  {tab === "pending" && (
                    <DropdownMenu>
                      <DropdownMenuTrigger asChild>
                        <Button
                          variant="outline"
                          className="h-9 px-3"
                          disabled={bulk.isPending}
                        >
                          <AlarmClock />
                          Snooze selected
                        </Button>
                      </DropdownMenuTrigger>
                      <DropdownMenuContent align="end">
                        <SnoozeItems
                          onSnooze={(until) => {
                            run("snooze", until);
                          }}
                        />
                        <SnoozeDate
                          onSnooze={(until) => {
                            run("snooze", until);
                          }}
                        />
                      </DropdownMenuContent>
                    </DropdownMenu>
                  )}
                  {tab === "snoozed" && (
                    <Button
                      variant="outline"
                      className="h-9 px-3"
                      disabled={bulk.isPending}
                      onClick={() => {
                        run("unsnooze");
                      }}
                    >
                      <AlarmClockOff />
                      Remove snooze
                    </Button>
                  )}
                </div>
              )}
            </div>
            <ul
              aria-label="To-do items"
              aria-busy={list.isPlaceholderData}
              className="divide-y divide-line"
            >
              {items.map((todo) => (
                <TodoRow
                  key={todo.id}
                  todo={todo}
                  tab={tab}
                  me={account.data?.id}
                  bulk={bulk}
                  selected={selected.has(todo.id)}
                  onSelect={(on) => {
                    setSelected((current) => {
                      const next = new Set(current);
                      if (on) next.add(todo.id);
                      else next.delete(todo.id);
                      return next;
                    });
                  }}
                />
              ))}
            </ul>
          </Panel>
          <LoadMore list={list} />
        </>
      ) : (
        <Panel className="grid justify-items-center gap-3 py-14 text-center">
          <ListTodo className="text-accent" size={36} aria-hidden />
          <h2 className="text-lg font-semibold">
            {filtered
              ? "No to-dos match these filters"
              : tab === "pending"
                ? "Your to-do list is empty"
                : tab === "snoozed"
                  ? "No snoozed to-dos"
                  : "No done to-dos"}
          </h2>
          <p className="max-w-md text-muted">
            {filtered
              ? "Change or clear the filters to see more."
              : tab === "pending"
                ? "When you are assigned, mentioned or asked for a review, or a pipeline of your merge request fails, it appears here. Add your own with New to-do, or add an issue or merge request from its sidebar."
                : tab === "snoozed"
                  ? "Snooze a to-do to hide it until later."
                  : "To-dos you mark as done appear here."}
          </p>
        </Panel>
      )}
    </div>
  );
}
