"use client";
import { useEffect, useState, type ReactNode } from "react";
import {
  useMutation,
  useQuery,
  useQueryClient,
  type QueryKey,
} from "@tanstack/react-query";
import {
  ChevronDown,
  ChevronRight,
  CircleCheck,
  History,
  MessageSquare,
  Pencil,
  Trash2,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { describeFailure, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { UserAvatar } from "@/features/profile/avatar";
import { MarkdownEditor } from "@/features/markdown/editor";
import { markdownTooLong } from "@/features/markdown/format";
import { RenderedMarkdown } from "@/features/markdown/rendered";
import { useUnsavedChanges } from "@/features/markdown/unsaved";
import { toggleTask } from "@/features/markdown/tasks";
import { TimeAgo } from "@/features/issues/components";
import type { Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import {
  ReactionBar,
  ReactionPicker,
  useReactions,
  type ReactionsApi,
} from "./reactions";

import { BotChip } from "@/features/ai/components";
type Discussion = Models["Discussion"];
type Note = Models["Note"];
type Me = Pick<Models["User"], "id" | "username" | "name" | "avatar_path">;

/** Discussion endpoints of one issue or merge request. */
export type NotesApi = {
  key: QueryKey;
  list: () => Promise<Discussion[]>;
  /** A plain comment, or a resolvable thread when `thread` is true. */
  create: (body: string, thread: boolean) => Promise<unknown>;
  reply: (discussion: number, body: string) => Promise<unknown>;
  update: (note: number, body: string) => Promise<unknown>;
  remove: (note: number) => Promise<unknown>;
  resolve: (discussion: number, resolved: boolean) => Promise<unknown>;
  reactions: (note: number) => ReactionsApi;
  /** `PUT …/notes/:id/tasks`; without it task checkboxes stay read-only. */
  toggleTask?: (note: number, body: Models["ToggleTask"]) => Promise<unknown>;
};

export type ThreadPermissions = {
  comment: boolean;
  resolve: boolean;
  moderate: (author: number) => boolean;
};

/**
 * Optional merge request additions: `context` renders above a thread (the
 * diff lines it is about), `noteExtra` below a note's text (a suggestion
 * preview); when `noteExtra` returns content, the server-rendered suggestion
 * block in the note is hidden in its favour.
 */
export type ThreadExtras = {
  context?: (discussion: Discussion) => ReactNode;
  noteExtra?: (note: Note, discussion: Discussion) => ReactNode;
  /** The line a reply's "Insert suggestion" button starts from. */
  suggestion?: (discussion: Discussion) => string | undefined;
};

const firstAt = (discussion: Discussion) =>
  discussion.notes[0]?.created_at ?? "";

/** The activity timeline: system notes, comments and threads, oldest first. */
export function Discussions({
  api,
  me,
  can,
  extras,
  filter,
}: {
  api: NotesApi;
  me: Me;
  can: ThreadPermissions;
  extras?: ThreadExtras;
  /** Which discussions to show (all by default). */
  filter?: (discussion: Discussion) => boolean;
}) {
  const discussions = useQuery({ queryKey: api.key, queryFn: api.list });
  const loaded = discussions.isSuccess;
  useEffect(() => {
    if (!loaded || !/^#note_\d+$/.test(location.hash)) return;
    document
      .getElementById(location.hash.slice(1))
      ?.scrollIntoView({ block: "center" });
  }, [loaded]);
  if (discussions.isPending) return <Loading />;
  if (discussions.isError)
    return <Retry error={discussions.error} refetch={discussions.refetch} />;
  const sorted = discussions.data
    .filter((discussion) => discussion.notes.length)
    .filter((discussion) => !filter || filter(discussion))
    .sort((a, b) => firstAt(a).localeCompare(firstAt(b)));
  if (!sorted.length) return null;
  return (
    <ol aria-label="Activity" className="grid gap-3">
      {sorted.map((discussion) =>
        discussion.notes.every((note) => note.system) ? (
          discussion.notes.map((note) => (
            <SystemNote key={note.id} note={note} />
          ))
        ) : discussion.individual_note ? (
          <li key={discussion.id}>
            <NoteCard
              note={discussion.notes[0]}
              discussion={discussion}
              api={api}
              me={me}
              can={can}
              extras={extras}
              card
            />
          </li>
        ) : (
          <Thread
            key={discussion.id}
            discussion={discussion}
            api={api}
            me={me}
            can={can}
            extras={extras}
          />
        ),
      )}
    </ol>
  );
}

function SystemNote({ note }: { note: Note }) {
  return (
    <li
      id={"note_" + String(note.id)}
      className="flex scroll-mt-24 items-start gap-3 rounded-lg px-2 py-1 text-muted target:bg-indigo-50 dark:target:bg-indigo-400/10"
    >
      <span className="mt-1 grid size-6 shrink-0 place-items-center rounded-full border border-line bg-panel">
        <History size={13} aria-hidden />
      </span>
      <div className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-1.5 leading-7">
        <span className="inline-flex items-center gap-1.5 self-center">
          <UserAvatar user={note.author} size={16} />
          <strong className="font-semibold text-zinc-950 dark:text-zinc-50">
            {note.author.name}
          </strong>
        </span>
        <RenderedMarkdown
          html={note.body_html}
          className="[&_p]:my-0 [&>*]:inline"
        />
        <span aria-hidden>·</span>
        <a
          href={"#note_" + String(note.id)}
          className="text-xs hover:underline"
        >
          <TimeAgo value={note.created_at} />
        </a>
      </div>
    </li>
  );
}

function useNoteMutations(api: NotesApi) {
  const client = useQueryClient();
  const refresh = () => client.invalidateQueries({ queryKey: api.key });
  const remove = useMutation({
    mutationFn: (note: number) => api.remove(note),
    onMutate: async (note) => {
      await client.cancelQueries({ queryKey: api.key });
      const previous = client.getQueryData<Discussion[]>(api.key);
      client.setQueryData<Discussion[]>(api.key, (list = []) =>
        list
          .map((d) => ({ ...d, notes: d.notes.filter((n) => n.id !== note) }))
          .filter((d) => d.notes.length),
      );
      return { previous };
    },
    onError: (error, _note, context) => {
      client.setQueryData(api.key, context?.previous);
      toast.error("The comment couldn’t be deleted. " + describeFailure(error));
    },
    onSettled: refresh,
  });
  const resolve = useMutation({
    mutationFn: ({ id, resolved }: { id: number; resolved: boolean }) =>
      api.resolve(id, resolved),
    onMutate: async ({ id, resolved }) => {
      await client.cancelQueries({ queryKey: api.key });
      const previous = client.getQueryData<Discussion[]>(api.key);
      client.setQueryData<Discussion[]>(api.key, (list = []) =>
        list.map((d) => (d.id === id ? { ...d, resolved } : d)),
      );
      return { previous };
    },
    onError: (error, _vars, context) => {
      client.setQueryData(api.key, context?.previous);
      toast.error("The thread couldn’t be updated. " + describeFailure(error));
    },
    onSettled: refresh,
  });
  return { remove, resolve, refresh };
}

/** One resolvable thread; also used inline under diff lines. */
export function Thread({
  discussion,
  api,
  me,
  can,
  extras,
  as: Tag = "li",
}: {
  discussion: Discussion;
  api: NotesApi;
  me: Me;
  can: ThreadPermissions;
  extras?: ThreadExtras;
  as?: "li" | "div";
}) {
  const [expanded, setExpanded] = useState(!discussion.resolved);
  const { resolve } = useNoteMutations(api);
  const [first, ...replies] = discussion.notes;
  const resolvedBy = discussion.resolved_by;
  const resolvable = discussion.resolvable && can.resolve;
  const toggle = (
    <Button
      type="button"
      variant="outline"
      className="h-8 px-3 text-xs"
      disabled={resolve.isPending}
      onClick={() => {
        resolve.mutate({ id: discussion.id, resolved: !discussion.resolved });
      }}
    >
      <CircleCheck />
      {discussion.resolved ? "Unresolve thread" : "Resolve thread"}
    </Button>
  );
  return (
    <Tag
      aria-label={Tag === "div" ? "Thread on this line" : undefined}
      role={Tag === "div" ? "group" : undefined}
      className="overflow-hidden rounded-xl border border-line bg-panel shadow-xs"
    >
      {extras?.context?.(discussion)}
      {discussion.resolved && (
        <button
          type="button"
          aria-expanded={expanded}
          onClick={() => {
            setExpanded(!expanded);
          }}
          className="flex w-full cursor-pointer flex-wrap items-center gap-2 bg-emerald-50 px-4 py-2.5 text-left text-sm text-emerald-900 dark:bg-emerald-400/10 dark:text-emerald-200"
        >
          {expanded ? <ChevronDown size={16} /> : <ChevronRight size={16} />}
          <CircleCheck size={16} aria-hidden />
          <span className="font-medium">Thread resolved</span>
          {resolvedBy && <span>by {resolvedBy.name}</span>}
          <span className="text-xs">
            · {discussion.notes.length}{" "}
            {discussion.notes.length === 1 ? "comment" : "comments"}
          </span>
        </button>
      )}
      {expanded && (
        <ol aria-label="Thread" className="divide-y divide-line">
          {[first, ...replies].map((note) => (
            <li key={note.id}>
              <NoteCard
                note={note}
                discussion={discussion}
                api={api}
                me={me}
                can={can}
                extras={extras}
              />
            </li>
          ))}
          {(can.comment || resolvable) && (
            <li className="grid gap-3 bg-zinc-50/70 p-3 sm:px-4 dark:bg-zinc-900/40">
              {can.comment ? (
                <ReplyForm
                  api={api}
                  discussion={discussion.id}
                  extra={resolvable ? toggle : undefined}
                  suggestion={extras?.suggestion?.(discussion)}
                />
              ) : (
                <div>{toggle}</div>
              )}
            </li>
          )}
        </ol>
      )}
    </Tag>
  );
}

function ReplyForm({
  api,
  discussion,
  extra,
  suggestion,
}: {
  api: NotesApi;
  discussion: number;
  extra?: ReactNode;
  suggestion?: string;
}) {
  const [open, setOpen] = useState(false);
  const [body, setBody] = useState("");
  const client = useQueryClient();
  useUnsavedChanges(open && body.trim().length > 0);
  const reply = useMutation({
    mutationFn: () => api.reply(discussion, body),
    onSuccess: async () => {
      setBody("");
      setOpen(false);
      await client.invalidateQueries({ queryKey: api.key });
    },
    onError: (error) => {
      toast.error("Your reply couldn’t be posted. " + describeFailure(error));
    },
  });
  const ready = body.trim().length > 0 && !markdownTooLong(body);
  if (!open)
    return (
      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          onClick={() => {
            setOpen(true);
          }}
          className="h-9 min-w-0 flex-1 cursor-text rounded-lg border border-zinc-300 bg-panel px-3 text-left text-muted dark:border-zinc-600"
        >
          Reply…
        </button>
        {extra}
      </div>
    );
  return (
    <form
      className="grid gap-2"
      onSubmit={(event) => {
        event.preventDefault();
        if (ready && !reply.isPending) reply.mutate();
      }}
    >
      <MarkdownEditor
        label="Reply"
        hideLabel
        value={body}
        onChange={setBody}
        onSubmit={() => {
          if (ready && !reply.isPending) reply.mutate();
        }}
        placeholder="Write a reply…"
        autoFocus
        disabled={reply.isPending}
        suggestion={suggestion}
      />
      <div className="flex flex-wrap items-center gap-2">
        <Button type="submit" disabled={!ready || reply.isPending}>
          {reply.isPending ? "Replying…" : "Reply"}
        </Button>
        <Button
          type="button"
          variant="ghost"
          onClick={() => {
            setOpen(false);
            setBody("");
          }}
        >
          Cancel
        </Button>
        <span className="ml-auto">{extra}</span>
      </div>
    </form>
  );
}

function NoteCard({
  note,
  discussion,
  api,
  can,
  extras,
  card = false,
}: {
  note: Note;
  discussion: Discussion;
  api: NotesApi;
  me: Me;
  can: ThreadPermissions;
  extras?: ThreadExtras;
  card?: boolean;
}) {
  const [editing, setEditing] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [draft, setDraft] = useState(note.body);
  const { remove, refresh } = useNoteMutations(api);
  const moderate = can.moderate(note.author.id);
  useUnsavedChanges(editing && draft !== note.body);
  const update = useMutation({
    mutationFn: () => api.update(note.id, draft),
    onSuccess: async () => {
      await refresh();
      setEditing(false);
    },
    onError: (error) => {
      toast.error("Your changes couldn’t be saved. " + describeFailure(error));
    },
  });
  const reactions = useReactions(api.reactions(note.id), note.award_emoji);
  const toggleNoteTask = api.toggleTask;
  const anchor = "note_" + String(note.id);
  const extra = editing ? null : extras?.noteExtra?.(note, discussion);
  const ready = draft.trim().length > 0 && !markdownTooLong(draft);
  return (
    <article
      id={anchor}
      aria-label={"Comment by " + note.author.name}
      className={cn(
        "flex scroll-mt-24 gap-3 p-3 target:bg-indigo-50/70 sm:p-4 dark:target:bg-indigo-400/10",
        card && "rounded-xl border border-line bg-panel shadow-xs",
      )}
    >
      <UserAvatar user={note.author} size={32} className="hidden sm:grid" />
      <div className="grid min-w-0 flex-1 gap-2">
        <header className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5">
          <strong className="font-semibold wrap-anywhere">
            {note.author.name}
          </strong>
          <span className="text-muted wrap-anywhere">
            @{note.author.username}
          </span>
          <BotChip user={note.author} />
          <a href={"#" + anchor} className="text-xs text-muted hover:underline">
            <TimeAgo value={note.created_at} />
          </a>
          {note.edited_at && (
            <span className="text-xs text-muted">· edited</span>
          )}
          <div className="ml-auto flex items-center gap-1">
            {can.comment && <ReactionPicker reactions={reactions} />}
            {moderate && !editing && (
              <DropdownMenu modal={false}>
                <DropdownMenuTrigger
                  aria-label="Comment actions"
                  className="grid size-8 cursor-pointer place-items-center rounded-md text-muted hover:bg-zinc-100 data-[state=open]:bg-zinc-100 dark:hover:bg-zinc-800 dark:data-[state=open]:bg-zinc-800"
                >
                  <span aria-hidden className="text-lg leading-none">
                    ⋯
                  </span>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end" className="min-w-40">
                  <DropdownMenuItem
                    onSelect={() => {
                      setDraft(note.body);
                      setEditing(true);
                    }}
                  >
                    <Pencil />
                    Edit comment
                  </DropdownMenuItem>
                  <DropdownMenuItem
                    className="text-red-700 dark:text-red-300"
                    onSelect={() => {
                      setConfirming(true);
                    }}
                  >
                    <Trash2 />
                    Delete comment
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            )}
          </div>
        </header>
        {editing ? (
          <form
            className="grid gap-2"
            onSubmit={(event) => {
              event.preventDefault();
              if (ready && !update.isPending) update.mutate();
            }}
          >
            <MarkdownEditor
              label="Edit comment"
              hideLabel
              value={draft}
              onChange={setDraft}
              onSubmit={() => {
                if (ready && !update.isPending) update.mutate();
              }}
              autoFocus
              disabled={update.isPending}
            />
            <div className="flex gap-2">
              <Button type="submit" disabled={!ready || update.isPending}>
                {update.isPending ? "Saving…" : "Save comment"}
              </Button>
              <Button
                type="button"
                variant="ghost"
                onClick={() => {
                  setEditing(false);
                }}
              >
                Cancel
              </Button>
            </div>
          </form>
        ) : (
          <RenderedMarkdown
            html={note.body_html}
            className={extra ? "[&_.md-suggestion]:hidden" : undefined}
            onToggleTask={
              toggleNoteTask && moderate
                ? (index, checked) =>
                    toggleTask(
                      () =>
                        toggleNoteTask(note.id, {
                          index,
                          checked,
                          expected: note.body,
                        }),
                      refresh,
                    )
                : undefined
            }
          />
        )}
        {extra}
        {confirming && (
          <div
            role="alertdialog"
            aria-label="Delete comment"
            className="flex flex-wrap items-center gap-2 rounded-lg border border-red-500/30 bg-red-500/5 p-3"
          >
            <span className="mr-auto">
              Delete this comment? This can’t be undone.
            </span>
            <Button
              type="button"
              autoFocus
              className="bg-red-600 hover:bg-red-700"
              onClick={() => {
                setConfirming(false);
                remove.mutate(note.id);
              }}
            >
              Delete comment
            </Button>
            <Button
              type="button"
              variant="ghost"
              onClick={() => {
                setConfirming(false);
              }}
            >
              Cancel
            </Button>
          </div>
        )}
        <ReactionBar
          reactions={reactions}
          canReact={can.comment}
          picker={false}
        />
      </div>
    </article>
  );
}

/**
 * The comment box under the timeline: "Comment" (or "Start thread") plus an
 * optional state action such as "Close issue" / "Comment & close issue".
 */
export function CommentForm({
  api,
  stateAction,
}: {
  api: NotesApi;
  stateAction?: {
    label: string;
    withComment: string;
    run: () => Promise<unknown>;
  };
}) {
  const [body, setBody] = useState("");
  const [thread, setThread] = useState(false);
  const client = useQueryClient();
  useUnsavedChanges(body.trim().length > 0);
  const post = useMutation({
    mutationFn: async (andState: boolean) => {
      if (body.trim()) await api.create(body, thread);
      if (andState && stateAction) await stateAction.run();
    },
    onSuccess: async () => {
      setBody("");
      await client.invalidateQueries({ queryKey: api.key });
    },
    onError: async (error) => {
      toast.error("Your comment couldn’t be posted. " + describeFailure(error));
      await client.invalidateQueries({ queryKey: api.key });
    },
  });
  const ready = body.trim().length > 0 && !markdownTooLong(body);
  const submit = () => {
    if (ready && !post.isPending) post.mutate(false);
  };
  return (
    <form
      aria-label="Add a comment"
      className="grid gap-3"
      onSubmit={(event) => {
        event.preventDefault();
        submit();
      }}
    >
      <MarkdownEditor
        label="Comment"
        value={body}
        onChange={setBody}
        onSubmit={submit}
        disabled={post.isPending}
      />
      <div className="flex flex-wrap items-center gap-2">
        <div className="flex">
          <Button
            type="submit"
            disabled={!ready || post.isPending}
            className="rounded-r-none"
          >
            <MessageSquare />
            {thread ? "Start thread" : "Comment"}
          </Button>
          <DropdownMenu modal={false}>
            <DropdownMenuTrigger
              aria-label="Choose comment type"
              className="grid h-10 w-9 cursor-pointer place-items-center rounded-r-lg border-l border-indigo-400 bg-indigo-600 text-white hover:bg-indigo-700"
            >
              <ChevronDown size={16} />
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start" className="w-72">
              {(
                [
                  [false, "Comment", "Add a general comment."],
                  [
                    true,
                    "Start thread",
                    "Discuss a point that can be resolved.",
                  ],
                ] as const
              ).map(([value, title, text]) => (
                <DropdownMenuItem
                  key={title}
                  className="grid items-start gap-0.5 py-2"
                  onSelect={() => {
                    setThread(value);
                  }}
                >
                  <span className="font-medium">
                    {thread === value ? "✓ " : ""}
                    {title}
                  </span>
                  <span className="text-xs text-muted">{text}</span>
                </DropdownMenuItem>
              ))}
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
        {stateAction && (
          <Button
            type="button"
            variant="outline"
            disabled={post.isPending || markdownTooLong(body)}
            onClick={() => {
              post.mutate(true);
            }}
          >
            {body.trim() ? stateAction.withComment : stateAction.label}
          </Button>
        )}
      </div>
    </form>
  );
}
