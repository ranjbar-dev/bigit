"use client";
import { UserLink } from "@/features/shared/avatar";
import { useMemo, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Pencil } from "lucide-react";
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
import { Alert, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { api, complete, read, type Models } from "@/lib/api/client";
import { useLiveUpdates } from "@/features/shared/events";
import {
  Breadcrumbs,
  ConfidentialBadge,
  NotFound,
  Person,
  StateBadge,
  TimeAgo,
} from "./components";
import {
  isNotFound,
  permissions,
  projectLink,
  type Issue,
  type Project,
  type UserRef,
} from "./model";
import { updateFailure, useUpdateIssue } from "./mutations";
import { issueNotes, issueReactions } from "./notes";
import { keys } from "./queries";
import { IssueSidebar } from "./sidebar";
import { BotChip } from "@/features/ai/components";
import { IssueAiActions } from "@/features/ai/issue";
import { IssuableShortcuts } from "@/features/shortcuts/pages";

export function IssueDetail({
  project,
  iid,
}: {
  project: Project;
  iid: number;
}) {
  const account = useAccount();
  const issue = useQuery({
    queryKey: keys.issue(project.id, iid),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/issues/{iid}", {
          params: { path: { id: String(project.id), iid } },
        }),
      ),
  });
  const notes = useMemo(() => issueNotes(project.id, iid), [project.id, iid]);
  const reactions = useMemo(
    () => issueReactions(project.id, iid),
    [project.id, iid],
  );
  const discussions = useQuery({ queryKey: notes.key, queryFn: notes.list });
  const update = useUpdateIssue(project, iid);
  const awards = useReactions(reactions, issue.data?.award_emoji ?? []);
  const client = useQueryClient();
  const issueId = issue.data?.id;
  useLiveUpdates(issueId ? ["issue:" + String(issueId)] : [], ({ change }) => {
    if (change === "updated" || change === "reactions" || change === "resync")
      void client.invalidateQueries({ queryKey: keys.issue(project.id, iid) });
    if (change === "notes" || change === "reactions" || change === "resync")
      void client.invalidateQueries({ queryKey: notes.key });
  });
  const trail = [
    { label: "Issues", href: projectLink(project, "issues") },
    { label: "#" + String(iid) },
  ];
  if (issue.isPending || !account.data)
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={trail} />
        <Loading variant="page" />
      </div>
    );
  if (issue.isError)
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={trail} />
        {isNotFound(issue.error) ? (
          <NotFound
            what="issue"
            back={{
              href: projectLink(project, "issues"),
              label: "Back to issues",
            }}
          />
        ) : (
          <Retry heading="Issue" error={issue.error} refetch={issue.refetch} />
        )}
      </div>
    );
  const me = account.data;
  const item = issue.data;
  const can = permissions(project, me.id, item);
  const open = item.state === "opened";
  const people = new Map<number, UserRef>();
  for (const person of [
    item.author,
    ...item.assignees,
    ...(discussions.data ?? []).flatMap((d) =>
      d.notes.filter((n) => !n.system).map((n) => n.author),
    ),
  ])
    people.set(person.id, person);
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs
        path={project.full_path}
        trail={trail}
        title={[item.title + " (#" + String(iid) + ")", "Issues"]}
      />
      <div className="grid min-w-0 gap-6 lg:grid-cols-[minmax(0,1fr)_18rem] lg:items-start">
        <div className="grid min-w-0 gap-6">
          <IssuableShortcuts />
          <Header project={project} issue={item} me={me} />
          <ReactionBar reactions={awards} canReact={can.comment} />
          <section aria-labelledby="activity" className="grid gap-4">
            <h2
              id="activity"
              className="border-b border-line pb-2 text-lg font-semibold"
            >
              Activity
            </h2>
            <Discussions
              api={notes}
              me={me}
              can={{
                comment: can.comment,
                resolve: can.update,
                moderate: can.moderate,
              }}
            />
            {can.comment ? (
              <CommentForm
                api={notes}
                stateAction={
                  can.update
                    ? {
                        label: open ? "Close issue" : "Reopen issue",
                        withComment: open
                          ? "Comment & close issue"
                          : "Comment & reopen issue",
                        run: () =>
                          update.mutateAsync({
                            body: { state_event: open ? "close" : "reopen" },
                            optimistic: { state: open ? "closed" : "opened" },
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
        <IssueSidebar
          project={project}
          issue={item}
          me={me}
          participants={[...people.values()]}
        />
      </div>
    </div>
  );
}

function Header({
  project,
  issue,
  me,
}: {
  project: Project;
  issue: Issue;
  me: Models["User"];
}) {
  const can = permissions(project, me.id, issue);
  const update = useUpdateIssue(project, issue.iid);
  const client = useQueryClient();
  const [editing, setEditing] = useState(false);
  const [title, setTitle] = useState(issue.title);
  const [description, setDescription] = useState(issue.description);
  const [error, setError] = useState("");
  const dirty =
    editing && (title !== issue.title || description !== issue.description);
  useUnsavedChanges(dirty);
  const open = issue.state === "opened";
  function save() {
    if (!title.trim()) {
      setError("A title is required.");
      return;
    }
    if (markdownTooLong(description)) return;
    setError("");
    const body: Models["UpdateIssue"] = {};
    if (title !== issue.title) body.title = title.trim();
    if (description !== issue.description) body.description = description;
    if (!Object.keys(body).length) {
      setEditing(false);
      return;
    }
    update.mutate(
      { body },
      {
        onSuccess: () => {
          setEditing(false);
        },
        onError: (failure) => {
          setError(updateFailure(failure));
        },
      },
    );
  }
  const toggleState = () => {
    update.mutate(
      {
        body: { state_event: open ? "close" : "reopen" },
        optimistic: { state: open ? "closed" : "opened" },
      },
      {
        onSuccess: () => {
          toast.success(open ? "Issue closed" : "Issue reopened");
        },
      },
    );
  };
  return (
    <header className="grid min-w-0 gap-4">
      {editing ? (
        <form
          aria-label="Edit issue"
          className="grid gap-4"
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
          <MarkdownEditor
            label="Description"
            value={description}
            onChange={setDescription}
            onSubmit={save}
            placeholder="Write a description…"
            disabled={update.isPending}
            minHeight={180}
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
                setTitle(issue.title);
                setDescription(issue.description);
                setError("");
              }}
            >
              Cancel
            </Button>
          </div>
        </form>
      ) : (
        <>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <p className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-muted">
              <StateBadge state={issue.state} />
              {issue.confidential && <ConfidentialBadge />}
              <span className="inline-flex flex-wrap items-center gap-1">
                Issue created <TimeAgo value={issue.created_at} /> by{" "}
                <Person user={issue.author} />
                <BotChip user={issue.author} />
              </span>
              {issue.state === "closed" && issue.closed_at && (
                <span>
                  · Closed <TimeAgo value={issue.closed_at} />
                  {issue.closed_by && (
                    <>
                      {" "}
                      by <UserLink user={issue.closed_by} size={16} />
                    </>
                  )}
                </span>
              )}
            </p>
            <div className="flex flex-wrap gap-2">
              {can.update && (
                <>
                  <Button
                    variant="outline"
                    data-shortcut="edit"
                    onClick={() => {
                      setTitle(issue.title);
                      setDescription(issue.description);
                      setEditing(true);
                    }}
                  >
                    <Pencil />
                    Edit
                  </Button>
                  <Button
                    variant="outline"
                    disabled={update.isPending}
                    onClick={toggleState}
                  >
                    {open ? "Close issue" : "Reopen issue"}
                  </Button>
                </>
              )}
            </div>
          </div>
          <h1 className="text-2xl font-semibold tracking-tight wrap-anywhere">
            {issue.title}
          </h1>
          <IssueAiActions project={project} issue={issue} />
          {issue.description_html ? (
            <RenderedMarkdown
              html={issue.description_html}
              className="rounded-xl border border-line bg-panel p-4 shadow-xs sm:p-5"
              onToggleTask={
                can.update
                  ? (index, checked) =>
                      toggleTask(
                        () =>
                          complete(
                            api.PUT(
                              "/api/v1/projects/{id}/issues/{iid}/tasks",
                              {
                                params: {
                                  path: {
                                    id: String(project.id),
                                    iid: issue.iid,
                                  },
                                },
                                body: {
                                  index,
                                  checked,
                                  expected: issue.description,
                                },
                              },
                            ),
                          ),
                        () =>
                          Promise.all([
                            client.invalidateQueries({
                              queryKey: keys.issue(project.id, issue.iid),
                            }),
                            client.invalidateQueries({
                              queryKey: [
                                "discussions",
                                "issue",
                                project.id,
                                issue.iid,
                              ],
                            }),
                          ]),
                      )
                  : undefined
              }
            />
          ) : (
            <p className="text-muted">No description provided.</p>
          )}
        </>
      )}
    </header>
  );
}
