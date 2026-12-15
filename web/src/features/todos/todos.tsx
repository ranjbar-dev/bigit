"use client";
import Link from "next/link";
import { usePathname, useSearchParams } from "next/navigation";
import {
  useMutation,
  useQueryClient,
  type InfiniteData,
} from "@tanstack/react-query";
import { CheckCheck, ListTodo } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { describeFailure, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { LoadMore, usePages } from "@/features/shared/pages";
import { UserAvatar } from "@/features/profile/avatar";
import { CountTabs, StateBadge, TimeAgo } from "@/features/issues/components";
import { api, complete, type Models } from "@/lib/api/client";

type Todo = Models["Todo"];
type Pages = InfiniteData<{ data: Todo[]; next?: number }>;

/**
 * What the author did, for every action a to-do can carry (the `todos.action`
 * check in the database; GitLab's wording). The server creates `assigned`,
 * `mentioned`, `directly_addressed` and `review_requested` to-dos today.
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
  const list = usePages<Todo>(key, (query) =>
    api.GET("/api/v1/todos", { params: { query: { ...query, state } } }),
  );
  const done = useMutation({
    mutationFn: (id: number) =>
      complete(
        api.POST("/api/v1/todos/{id}/done", { params: { path: { id } } }),
      ),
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
        "The to-do couldn’t be marked as done. " + describeFailure(error),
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
            Issues where you were assigned or mentioned.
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
            { value: "pending", label: "To Do" },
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
              {list.items.map((todo) => (
                <li
                  key={todo.id}
                  className="flex flex-wrap items-start gap-3 p-4"
                >
                  <UserAvatar user={todo.author} size={32} />
                  <div className="grid min-w-0 flex-1 basis-[calc(100%-3rem)] gap-1 sm:basis-0">
                    <p className="text-muted wrap-anywhere">
                      <strong className="font-semibold text-zinc-950 dark:text-zinc-50">
                        {todo.author.name}
                      </strong>{" "}
                      {todoAction(todo.action_name)}{" "}
                      <span className="font-medium text-zinc-950 dark:text-zinc-50">
                        {todo.project.full_path}
                        {todo.target_type === "issue" ? "#" : "!"}
                        {todo.target.iid}
                      </span>
                      {" · "}
                      <TimeAgo value={todo.created_at} />
                    </p>
                    <div className="flex min-w-0 flex-wrap items-center gap-2">
                      {todo.target.state === "closed" && (
                        <StateBadge state="closed" />
                      )}
                      <Link
                        href={todoHref(todo)}
                        className="min-w-0 font-semibold wrap-anywhere hover:text-accent hover:underline"
                      >
                        {todo.target.title}
                      </Link>
                    </div>
                  </div>
                  {state === "pending" && (
                    <Button
                      variant="outline"
                      className="ml-11 h-9 px-3 sm:ml-0"
                      aria-label={"Mark as done: " + todo.target.title}
                      onClick={() => {
                        done.mutate(todo.id);
                      }}
                    >
                      Mark as done
                    </Button>
                  )}
                </li>
              ))}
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
              ? "When someone assigns an issue to you or mentions you, it appears here."
              : "To-dos you mark as done appear here."}
          </p>
        </Panel>
      )}
    </div>
  );
}
