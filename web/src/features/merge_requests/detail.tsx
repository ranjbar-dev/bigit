"use client";
import { GitAuthor } from "@/features/shared/avatar";
import { useMemo, useState } from "react";
import Link from "next/link";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { GitCommitHorizontal, Pencil } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useAccount } from "@/features/auth/account";
import { CommentForm, Discussions } from "@/features/discussions/thread";
import { ReactionBar, useReactions } from "@/features/discussions/reactions";
import { MarkdownEditor } from "@/features/markdown/editor";
import { markdownTooLong } from "@/features/markdown/format";
import { RenderedMarkdown } from "@/features/markdown/rendered";
import { useUnsavedChanges } from "@/features/markdown/unsaved";
import { toggleTask } from "@/features/markdown/tasks";
import { Alert, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useLiveUpdates } from "@/features/shared/events";
import { api, complete, type Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import {
  Breadcrumbs,
  NotFound,
  Person,
  TimeAgo,
} from "@/features/issues/components";
import {
  isNotFound,
  projectLink,
  type Project,
  type UserRef,
} from "@/features/issues/model";
import { link } from "@/features/repository/model";
import { mrKeys, mrReactions, useCommits, useMergeRequest } from "./api";
import { BranchName, DraftBadge, MrStateBadge } from "./components";
import { Changes } from "./diffs";
import { mrFailure } from "./failures";
import { mrLink, mrPermissions, type MergeRequest, type MrTab } from "./model";
import { BatchBar, ReviewProvider, useReview, useReviewExtras } from "./review";
import { MrSidebar, useUpdateMr } from "./sidebar";
import { MergeWidget } from "./widget";
import { MrPipelinesTab, useMrPipelines } from "@/features/ci/mr";
import { BotChip } from "@/features/ai/components";
import {
  BotDraftNotice,
  DescriptionGenerator,
  MrAiBar,
} from "@/features/ai/mr";
import { keepDraft } from "@/features/ai/model";
import { DiffShortcuts, IssuableShortcuts } from "@/features/shortcuts/pages";

/** `/-/merge_requests/<iid>[/commits|/diffs]`. */
export function MergeRequestDetail({
  project,
  iid,
  tab,
}: {
  project: Project;
  iid: number;
  tab: MrTab;
}) {
  const account = useAccount();
  const mr = useMergeRequest(project, iid);
  const client = useQueryClient();
  const mrId = mr.data?.id;
  // Live refresh: the server names what changed (docs/API.md, event stream).
  useLiveUpdates(mrId ? ["mr:" + String(mrId)] : [], ({ change }) => {
    const part = (name: string) =>
      client.invalidateQueries({
        queryKey: mrKeys.part(project.id, iid, name),
      });
    const all = change === "resync";
    if (all || change === "updated" || change === "reactions") {
      void client.invalidateQueries({
        queryKey: mrKeys.mr(project.id, iid),
        exact: true,
      });
      void part("mergeability");
    }
    if (all || change === "notes" || change === "reactions") {
      void client.invalidateQueries({
        queryKey: mrKeys.discussions(project.id, iid),
      });
      void part("mergeability");
    }
    if (all || change === "approvals") {
      void part("approvals");
      void part("mergeability");
    }
    if (all || change === "versions") {
      void client.invalidateQueries({ queryKey: mrKeys.mr(project.id, iid) });
    }
  });
  const trail = [
    { label: "Merge requests", href: projectLink(project, "merge_requests") },
    { label: "!" + String(iid) },
  ];
  if (mr.isPending || !account.data)
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={trail} />
        <Loading variant="page" />
      </div>
    );
  if (mr.isError)
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={trail} />
        {isNotFound(mr.error) ? (
          <NotFound
            what="merge request"
            back={{
              href: projectLink(project, "merge_requests"),
              label: "Back to merge requests",
            }}
          />
        ) : (
          <Retry
            heading="Merge request"
            error={mr.error}
            refetch={mr.refetch}
          />
        )}
      </div>
    );
  return (
    <ReviewProvider project={project} mr={mr.data} me={account.data.id}>
      <div className="grid min-w-0 gap-5">
        <Breadcrumbs
          path={project.full_path}
          trail={trail}
          title={[mr.data.title + " (!" + String(iid) + ")", "Merge requests"]}
        />
        <IssuableShortcuts />
        {tab === "diffs" && <DiffShortcuts />}
        <Header project={project} mr={mr.data} me={account.data.id} />
        <Tabs project={project} mr={mr.data} tab={tab} />
        {tab === "overview" ? (
          <Overview me={account.data} />
        ) : tab === "commits" ? (
          <Commits />
        ) : tab === "pipelines" ? (
          <MrPipelinesTab project={project} mr={mr.data} />
        ) : (
          <Changes />
        )}
      </div>
    </ReviewProvider>
  );
}

function Tabs({
  project,
  mr,
  tab,
}: {
  project: Project;
  mr: MergeRequest;
  tab: MrTab;
}) {
  const commits = useCommits(project, mr.iid);
  const pipelines = useMrPipelines(project, mr);
  const tabs: { value: MrTab; label: string; count?: number }[] = [
    { value: "overview", label: "Overview", count: mr.user_notes_count },
    { value: "commits", label: "Commits", count: commits.data?.length },
    ...(pipelines.isError
      ? []
      : [
          {
            value: "pipelines" as const,
            label: "Pipelines",
            count: pipelines.data?.length,
          },
        ]),
    { value: "diffs", label: "Changes" },
  ];
  return (
    <nav
      aria-label="Merge request tabs"
      className="flex min-w-0 gap-1 overflow-x-auto border-b border-line"
    >
      {tabs.map((item) => {
        const active = item.value === tab;
        return (
          <Link
            key={item.value}
            href={mrLink(project, mr.iid, item.value)}
            aria-current={active ? "page" : undefined}
            className={cn(
              "flex shrink-0 items-center gap-2 border-b-2 px-2 py-2.5 font-medium",
              active
                ? "border-accent text-zinc-950 dark:text-zinc-50"
                : "border-transparent text-muted hover:text-zinc-950 dark:hover:text-zinc-50",
            )}
          >
            {item.label}
            {item.count !== undefined && (
              <span className="rounded-full bg-zinc-100 px-2 text-xs dark:bg-zinc-800">
                {item.count}
              </span>
            )}
          </Link>
        );
      })}
    </nav>
  );
}

function Header({
  project,
  mr,
  me,
}: {
  project: Project;
  mr: MergeRequest;
  me: number;
}) {
  const can = mrPermissions(project, me, mr);
  const update = useUpdateMr(project, mr.iid);
  const [editing, setEditing] = useState(false);
  const [title, setTitle] = useState(mr.title);
  const [error, setError] = useState("");
  useUnsavedChanges(editing && title !== mr.title);
  const open = mr.state === "opened";
  function save() {
    if (!title.trim()) {
      setError("A title is required.");
      return;
    }
    setError("");
    if (title.trim() === mr.title) {
      setEditing(false);
      return;
    }
    update.mutate(
      { title: title.trim() },
      {
        onSuccess: () => {
          setEditing(false);
        },
        onError: (failure) => {
          setError(mrFailure(failure, "update"));
        },
      },
    );
  }
  return (
    <header className="grid min-w-0 gap-3">
      {editing ? (
        <form
          aria-label="Edit title"
          className="grid gap-3"
          onSubmit={(event) => {
            event.preventDefault();
            save();
          }}
        >
          <label className="grid gap-1.5">
            <span className="font-medium">Title</span>
            <Input
              value={title}
              required
              maxLength={255}
              autoFocus
              onChange={(event) => {
                setTitle(event.target.value);
              }}
            />
          </label>
          {error && <Alert>{error}</Alert>}
          <div className="flex flex-wrap gap-2">
            <Button type="submit" disabled={update.isPending}>
              {update.isPending ? "Saving…" : "Save changes"}
            </Button>
            <Button
              type="button"
              variant="ghost"
              onClick={() => {
                setEditing(false);
                setTitle(mr.title);
                setError("");
              }}
            >
              Cancel
            </Button>
          </div>
        </form>
      ) : (
        <div className="flex flex-wrap items-start justify-between gap-3">
          <h1 className="min-w-0 text-2xl font-semibold tracking-tight wrap-anywhere">
            {mr.title}
          </h1>
          {can.update && (
            <div className="flex flex-wrap gap-2">
              <Button
                variant="outline"
                onClick={() => {
                  setTitle(mr.title);
                  setEditing(true);
                }}
              >
                <Pencil />
                Edit
              </Button>
              {mr.state !== "merged" && (
                <Button
                  variant="outline"
                  disabled={update.isPending}
                  onClick={() => {
                    update.mutate(
                      { state_event: open ? "close" : "reopen" },
                      {
                        onSuccess: () => {
                          toast.success(
                            open
                              ? "Merge request closed"
                              : "Merge request reopened",
                          );
                        },
                      },
                    );
                  }}
                >
                  {open ? "Close merge request" : "Reopen merge request"}
                </Button>
              )}
            </div>
          )}
        </div>
      )}
      <p className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-muted">
        <MrStateBadge state={mr.state} />
        {mr.draft && <DraftBadge />}
        <span className="inline-flex min-w-0 flex-wrap items-center gap-1">
          <Person user={mr.author} />
          <BotChip user={mr.author} /> requested to merge
          <BranchName project={project} name={mr.source_branch} />
          into
          <BranchName project={project} name={mr.target_branch} />
          <TimeAgo value={mr.created_at} />
        </span>
      </p>
      <BotDraftNotice mr={mr} />
      <MrAiBar project={project} mr={mr} />
    </header>
  );
}

function Overview({ me }: { me: Models["User"] }) {
  const { project, mr, notes } = useReview();
  const client = useQueryClient();
  const can = mrPermissions(project, me.id, mr);
  const update = useUpdateMr(project, mr.iid);
  const reactions = useMemo(
    () => mrReactions(project.id, mr.iid),
    [project.id, mr.iid],
  );
  const awards = useReactions(reactions, mr.award_emoji);
  const discussions = useQuery({ queryKey: notes.key, queryFn: notes.list });
  const extras = useReviewExtras({ context: true });
  const [editing, setEditing] = useState(false);
  const [description, setDescription] = useState(mr.description);
  // A title the AI generated, shown in the form until it is saved or dropped.
  const [aiTitle, setAiTitle] = useState<string>();
  const [error, setError] = useState("");
  useUnsavedChanges(
    editing && (description !== mr.description || aiTitle !== undefined),
  );
  const unresolved = (discussions.data ?? []).filter(
    (d) => d.resolvable && !d.resolved,
  ).length;
  const people = new Map<number, UserRef>();
  for (const person of [
    mr.author,
    ...mr.assignees,
    ...mr.reviewers.map((r) => r.user),
    ...(discussions.data ?? []).flatMap((d) =>
      d.notes.filter((n) => !n.system).map((n) => n.author),
    ),
  ])
    people.set(person.id, person);
  const open = mr.state === "opened";
  const saveDescription = () => {
    if (markdownTooLong(description)) return;
    const title = aiTitle?.trim();
    if (aiTitle !== undefined && !title) {
      setError("A title is required.");
      return;
    }
    update.mutate(
      { description, ...(title && title !== mr.title ? { title } : {}) },
      {
        onSuccess: () => {
          setEditing(false);
          setAiTitle(undefined);
          setError("");
        },
        onError: (failure) => {
          setError(mrFailure(failure, "update"));
        },
      },
    );
  };
  return (
    <div className="grid min-w-0 gap-6 lg:grid-cols-[minmax(0,1fr)_18rem] lg:items-start">
      <div className="grid min-w-0 gap-6">
        {editing ? (
          <form
            aria-label="Edit description"
            className="grid gap-3"
            onSubmit={(event) => {
              event.preventDefault();
              saveDescription();
            }}
          >
            {aiTitle !== undefined && (
              <label className="grid gap-1.5">
                <span className="font-medium">Title</span>
                <Input
                  value={aiTitle}
                  required
                  maxLength={255}
                  onChange={(event) => {
                    setAiTitle(event.target.value);
                  }}
                />
              </label>
            )}
            <MarkdownEditor
              label="Description"
              value={description}
              onChange={setDescription}
              onSubmit={saveDescription}
              placeholder="Describe the goal of the changes…"
              disabled={update.isPending}
              minHeight={180}
            />
            <DescriptionGenerator
              project={project}
              request={{ target_type: "merge_request", target_id: mr.iid }}
              current={{ title: aiTitle, description }}
              pristine={{ description: mr.description }}
              onApply={(generated) => {
                setDescription(generated.description);
                setAiTitle(keepDraft(generated.title, mr.draft));
              }}
            />
            {error && <Alert>{error}</Alert>}
            <div className="flex flex-wrap gap-2">
              <Button type="submit" disabled={update.isPending}>
                {update.isPending ? "Saving…" : "Save changes"}
              </Button>
              <Button
                type="button"
                variant="ghost"
                onClick={() => {
                  setEditing(false);
                  setDescription(mr.description);
                  setAiTitle(undefined);
                  setError("");
                }}
              >
                Cancel
              </Button>
            </div>
          </form>
        ) : (
          <div className="grid gap-2">
            {mr.description_html ? (
              <RenderedMarkdown
                html={mr.description_html}
                className="rounded-xl border border-line bg-panel p-4 shadow-xs sm:p-5"
                onToggleTask={
                  can.update
                    ? (index, checked) =>
                        toggleTask(
                          () =>
                            complete(
                              api.PUT(
                                "/api/v1/projects/{id}/merge_requests/{iid}/tasks",
                                {
                                  params: {
                                    path: {
                                      id: String(project.id),
                                      iid: mr.iid,
                                    },
                                  },
                                  body: {
                                    index,
                                    checked,
                                    expected: mr.description,
                                  },
                                },
                              ),
                            ),
                          () =>
                            Promise.all([
                              client.invalidateQueries({
                                queryKey: mrKeys.mr(project.id, mr.iid),
                              }),
                              client.invalidateQueries({ queryKey: notes.key }),
                            ]),
                        )
                    : undefined
                }
              />
            ) : (
              <p className="text-muted">No description provided.</p>
            )}
            {can.update && (
              <div>
                <Button
                  variant="ghost"
                  className="h-8 px-2 text-xs"
                  data-shortcut="edit"
                  onClick={() => {
                    setDescription(mr.description);
                    setEditing(true);
                  }}
                >
                  <Pencil />
                  Edit description
                </Button>
              </div>
            )}
          </div>
        )}
        <ReactionBar reactions={awards} canReact={can.comment} />
        <MergeWidget project={project} mr={mr} me={me.id} />
        <BatchBar />
        <section aria-labelledby="activity" className="grid gap-4">
          <div className="flex flex-wrap items-baseline justify-between gap-2 border-b border-line pb-2">
            <h2 id="activity" className="text-lg font-semibold">
              Activity
            </h2>
            {discussions.isSuccess && (
              <p className="text-sm text-muted" aria-live="polite">
                {unresolved === 0
                  ? "All threads resolved"
                  : String(unresolved) +
                    (unresolved === 1
                      ? " unresolved thread"
                      : " unresolved threads")}
              </p>
            )}
          </div>
          <Discussions
            api={notes}
            me={me}
            can={{
              comment: can.comment,
              resolve: can.resolve,
              moderate: can.moderate,
            }}
            extras={extras}
          />
          {can.comment ? (
            <CommentForm
              api={notes}
              stateAction={
                can.update && mr.state !== "merged"
                  ? {
                      label: open
                        ? "Close merge request"
                        : "Reopen merge request",
                      withComment: open
                        ? "Comment & close merge request"
                        : "Comment & reopen merge request",
                      run: () =>
                        update.mutateAsync({
                          state_event: open ? "close" : "reopen",
                        }),
                    }
                  : undefined
              }
            />
          ) : (
            <p className="rounded-lg border border-line bg-panel p-4 text-muted">
              This project is archived. Comments are read-only.
            </p>
          )}
        </section>
      </div>
      <MrSidebar
        project={project}
        mr={mr}
        me={me.id}
        participants={[...people.values()]}
      />
    </div>
  );
}

function Commits() {
  const { project, mr } = useReview();
  const commits = useCommits(project, mr.iid);
  if (commits.isPending) return <Loading />;
  if (commits.isError)
    return <Retry error={commits.error} refetch={commits.refetch} />;
  if (!commits.data.length)
    return <p className="text-muted">No commits to merge.</p>;
  return (
    <Panel className="p-0 sm:p-0">
      <ol aria-label="Commits" className="divide-y divide-line">
        {commits.data.map((commit) => (
          <li
            key={commit.id}
            className="flex min-w-0 flex-col gap-1 p-4 sm:flex-row sm:items-center sm:gap-4"
          >
            <GitCommitHorizontal
              size={18}
              aria-hidden
              className="hidden shrink-0 text-muted sm:block"
            />
            <div className="grid min-w-0 flex-1 gap-0.5">
              <Link
                href={link(project, "commit", commit.id)}
                className="truncate font-semibold hover:text-accent hover:underline"
              >
                {commit.title}
              </Link>
              <span className="flex min-w-0 flex-wrap items-center gap-x-1 text-xs text-muted">
                <GitAuthor
                  user={commit.author_user}
                  name={commit.author_name}
                  className="font-medium text-zinc-900 dark:text-zinc-100"
                />{" "}
                authored <TimeAgo value={commit.authored_date} />
              </span>
            </div>
            <Link
              href={link(project, "commit", commit.id)}
              className="shrink-0 rounded-md bg-zinc-500/10 px-2 py-0.5 font-mono text-xs hover:underline"
            >
              {commit.short_id}
            </Link>
          </li>
        ))}
      </ol>
    </Panel>
  );
}
