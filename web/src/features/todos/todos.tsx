"use client";
import Link from "next/link";
import { usePathname, useSearchParams } from "next/navigation";
import {
  useMutation,
  useQuery,
  useQueryClient,
  type InfiniteData,
} from "@tanstack/react-query";
import { Check, CheckCheck, ListTodo, Undo2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { describeFailure, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { LoadMore, usePages } from "@/features/shared/pages";
import { UserAvatar } from "@/features/profile/avatar";
import { CountTabs, StateBadge, TimeAgo } from "@/features/issues/components";
import { MrStateBadge } from "@/features/merge_requests/components";
import { useAccount } from "@/features/auth/account";
import { api, complete, read, type Models } from "@/lib/api/client";

type Todo = Models["Todo"];
type Pages = InfiniteData<{ data: Todo[]; next?: number }>;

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

/** `/dashboard/todos`: pending ("To Do") and done to-dos, GitLab style. */
export function TodosPage() {
  const params = useSearchParams();
  const pathname = usePathname();
  const state = params.get("state") === "done" ? "done" : "pending";
  const key = ["todos", state];
  const client = useQueryClient();
  const account = useAccount();
  const count = useQuery({
    queryKey: ["todos", "count"],
    staleTime: 30000,
    queryFn: () => read(api.GET("/api/v1/todos/count")),
  });
  const list = usePages<Todo>(key, (query) =>
    api.GET("/api/v1/todos", { params: { query: { ...query, state } } }),
  );
  // Moves one to-do to the other tab: done, or back to pending.
  const move = useMutation({
    mutationFn: (id: number) => {
      const params = { params: { path: { id } } };
      return complete(
        state === "pending"
          ? api.POST("/api/v1/todos/{id}/done", params)
          : api.POST("/api/v1/todos/{id}/restore", params),
      );
    },
    onMutate: async (id) => {
      await client.cancelQueries({ queryKey: key });
      const previous = client.getQueryData<Pages>(key);
      client.setQueryData<Pages>(
        key,
        (data) =>
          data && {
            ...data,
            pages: data.pages.map((page) => ({
              ...page,
              data: page.data.filter((todo) => todo.id !== id),
            })),
          },
      );
      return { previous };
    },
    onError: (error, _id, context) => {
      client.setQueryData(key, context?.previous);
      toast.error(
        (state === "pending"
          ? "The to-do couldn’t be marked as done. "
          : "The to-do couldn’t be restored. ") + describeFailure(error),
      );
    },
    onSettled: () => client.invalidateQueries({ queryKey: ["todos"] }),
  });
  const all = useMutation({
    mutationFn: () => complete(api.POST("/api/v1/todos/mark_all_done")),
    onMutate: async () => {
      await client.cancelQueries({ queryKey: key });
      const previous = client.getQueryData<Pages>(key);
      client.setQueryData<Pages>(
        key,
        (data) => data && { pages: [{ data: [] }], pageParams: [0] },
      );
      return { previous };
    },
    onSuccess: () => {
      toast.success("Everything is done");
    },
    onError: (error, _vars, context) => {
      client.setQueryData(key, context?.previous);
      toast.error(
        "To-dos couldn’t be marked as done. " + describeFailure(error),
      );
    },
    onSettled: () => client.invalidateQueries({ queryKey: ["todos"] }),
  });
  return (
    <div className="grid min-w-0 gap-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="grid gap-1">
          <h1 className="text-2xl font-semibold tracking-tight">To-Do List</h1>
          <p className="text-muted">
            Issues and merge requests that need your attention.
          </p>
        </div>
        {state === "pending" && list.items.length > 0 && (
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
      </div>
      <div className="border-b border-line">
        <CountTabs
          label="To-do state"
          current={state}
          href={(value) => pathname + (value === "done" ? "?state=done" : "")}
          tabs={[
            { value: "pending", label: "To Do", count: count.data?.pending },
            { value: "done", label: "Done" },
          ]}
        />
      </div>
      {list.isPending ? (
        <Loading variant="page" />
      ) : list.isError ? (
        <Retry error={list.error} refetch={list.refetch} />
      ) : list.items.length ? (
        <>
          <Panel className="p-0 sm:p-0">
            <ul aria-label="To-do items" className="divide-y divide-line">
              {list.items.map((todo) => {
                const { who, what } = todoSummary(todo, account.data?.id);
                return (
                  <li
                    key={todo.id}
                    className="flex flex-wrap items-start gap-3 p-4"
                  >
                    <UserAvatar user={todo.author} size={32} />
                    <div className="grid min-w-0 flex-1 basis-[calc(100%-3rem)] gap-1 sm:basis-0">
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
                          {todo.project.full_path}
                          {todo.target_type === "issue" ? "#" : "!"}
                          {todo.target.iid}
                        </span>
                        {" · "}
                        <TimeAgo value={todo.created_at} />
                      </p>
                      <div className="flex min-w-0 flex-wrap items-center gap-2">
                        {todo.target.state !== "opened" &&
                          (todo.target_type === "mr" ? (
                            <MrStateBadge state={todo.target.state} />
                          ) : (
                            <StateBadge state={todo.target.state} />
                          ))}
                        <Link
                          href={todoHref(todo)}
                          className="min-w-0 font-semibold wrap-anywhere hover:text-accent hover:underline"
                        >
                          {todo.target.title}
                        </Link>
                      </div>
                    </div>
                    <Button
                      variant="outline"
                      className="ml-11 h-9 px-3 sm:ml-0"
                      aria-label={
                        (state === "pending" ? "Mark as done: " : "Restore: ") +
                        todo.target.title
                      }
                      onClick={() => {
                        move.mutate(todo.id);
                      }}
                    >
                      {state === "pending" ? <Check /> : <Undo2 />}
                      {state === "pending" ? "Mark as done" : "Restore"}
                    </Button>
                  </li>
                );
              })}
            </ul>
          </Panel>
          <LoadMore list={list} />
        </>
      ) : (
        <Panel className="grid justify-items-center gap-3 py-14 text-center">
          <ListTodo className="text-accent" size={36} aria-hidden />
          <h2 className="text-lg font-semibold">
            {state === "pending"
              ? "Your to-do list is empty"
              : "No done to-dos"}
          </h2>
          <p className="max-w-md text-muted">
            {state === "pending"
              ? "When you are assigned, mentioned or asked for a review, or a pipeline of your merge request fails, it appears here. You can also add a to-do item from the sidebar of any issue or merge request."
              : "To-dos you mark as done appear here."}
          </p>
        </Panel>
      )}
    </div>
  );
}
