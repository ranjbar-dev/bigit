"use client";
import { UserAvatar } from "@/features/shared/avatar";
import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { CircleSlash, RotateCw, Settings, Sparkles } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Alert, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import {
  Breadcrumbs,
  CountTabs,
  NotFound,
  TimeAgo,
} from "@/features/issues/components";
import { isNotFound, type Project } from "@/features/issues/model";
import { useAccount } from "@/features/auth/account";
import { LogView } from "@/features/ci/log-view";
import {
  useAiSettings,
  useTask,
  useTaskAction,
  useTaskList,
  useTaskLog,
} from "./api";
import { AiChip, AiStatusBadge } from "./components";
import {
  AI_STATUSES,
  aiSettingsLink,
  aiStatus,
  backendLabel,
  canConfigureAi,
  formatCost,
  isActiveTask,
  kindLabel,
  parseResult,
  resultLinks,
  taskDuration,
  taskLink,
  taskPermissions,
  tasksLink,
  taskTarget,
  triggerLabel,
  type AiKind,
  type AiTask,
} from "./model";

function TargetLink({ project, task }: { project: Project; task: AiTask }) {
  const target = taskTarget(project, task);
  return target.href ? (
    <Link href={target.href} className="text-accent hover:underline">
      {target.label}
    </Link>
  ) : (
    <span>{target.label}</span>
  );
}

function Requester({ task }: { task: AiTask }) {
  return (
    <span
      className="inline-flex min-w-0 items-center gap-1.5 wrap-anywhere"
      title={task.requested_by.name || undefined}
    >
      <UserAvatar
        user={task.requested_by.username ? task.requested_by : null}
        size={20}
      />
      {task.requested_by.username
        ? "@" + task.requested_by.username
        : "Deleted user"}
    </span>
  );
}

/** Off or paused: say so, and where to change it. */
export function Availability({ project }: { project: Project }) {
  const settings = useAiSettings(project);
  if (!settings.data || settings.data.available) return null;
  return (
    <p
      role="status"
      className="flex flex-wrap items-center gap-2 rounded-lg border border-line bg-panel p-3 text-sm text-muted"
    >
      {settings.data.enabled
        ? "AI assist is turned off or paused on this instance. New tasks can’t be started."
        : "AI assist is turned off for this project."}
      {canConfigureAi(project) && !settings.data.enabled && (
        <Link
          href={aiSettingsLink(project)}
          className="font-medium text-accent hover:underline"
        >
          Change the AI settings
        </Link>
      )}
    </p>
  );
}

/** `/-/ai/tasks[?status=]` */
export function AiTaskList({ project }: { project: Project }) {
  const params = useSearchParams();
  const raw = params.get("status") ?? "";
  const status = (AI_STATUSES as readonly string[]).includes(raw)
    ? raw
    : undefined;
  const list = useTaskList(project, status);
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5">
      <Breadcrumbs path={project.full_path} trail={[{ label: "AI tasks" }]} />
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="grid gap-1">
          <h1 className="flex items-center gap-2 text-2xl font-semibold tracking-tight">
            AI tasks
          </h1>
          <p className="max-w-2xl text-muted">
            Reviews, answers, drafts and fixes that <code>@bigit-bot</code>{" "}
            worked on in this project. Each task runs as a job on an agent
            runner; its results are comments or draft merge requests that people
            review.
          </p>
        </div>
        {canConfigureAi(project) && (
          <Button asChild variant="outline">
            <Link href={aiSettingsLink(project)}>
              <Settings />
              AI settings
            </Link>
          </Button>
        )}
      </div>
      <Availability project={project} />
      <CountTabs
        label="Filter by status"
        current={status ?? "all"}
        tabs={[
          { value: "all", label: "All" },
          ...AI_STATUSES.map((value) => ({
            value,
            label: aiStatus(value).label,
          })),
        ]}
        href={(value) =>
          tasksLink(project, value === "all" ? undefined : value)
        }
      />
      {list.isPending ? (
        <Loading />
      ) : list.isError ? (
        <Retry error={list.error} refetch={list.refetch} />
      ) : list.items.length === 0 ? (
        <Panel className="grid justify-items-center gap-3 py-12 text-center">
          <Sparkles className="text-accent" size={32} aria-hidden />
          <h2 className="text-lg font-semibold">
            {status
              ? "No " + aiStatus(status).label.toLowerCase() + " tasks"
              : "No AI tasks yet"}
          </h2>
          <p className="max-w-lg text-muted">
            Start one with “AI review” on a merge request, “Implement with AI”
            on an issue, “Fix with AI” on a failed job, or by mentioning{" "}
            <code>@bigit-bot</code> in a comment.
          </p>
          {status ? (
            <Button asChild variant="outline">
              <Link href={tasksLink(project)}>Show all tasks</Link>
            </Button>
          ) : (
            <Button asChild variant="outline">
              <Link href={"/" + project.full_path + "/-/merge_requests"}>
                Go to merge requests
              </Link>
            </Button>
          )}
        </Panel>
      ) : (
        <>
          <Panel className="p-0 sm:p-0">
            <ul aria-label="AI tasks" className="divide-y divide-line">
              {list.items.map((task) => (
                <TaskRow key={task.id} project={project} task={task} />
              ))}
            </ul>
          </Panel>
          {list.hasNextPage && (
            <Button
              type="button"
              variant="outline"
              className="justify-self-start"
              pending={list.isFetchingNextPage}
              onClick={() => void list.fetchNextPage()}
            >
              Load more
            </Button>
          )}
        </>
      )}
    </div>
  );
}

function TaskRow({ project, task }: { project: Project; task: AiTask }) {
  const duration = taskDuration(task);
  const cost = formatCost(task.cost_usd);
  return (
    <li className="grid gap-2 p-4 lg:grid-cols-[7.5rem_minmax(0,1fr)_minmax(8rem,12rem)_9rem] lg:items-center lg:gap-4">
      <Link
        href={taskLink(project, task.id)}
        className="w-fit"
        aria-label={
          "Task #" + String(task.id) + ": " + aiStatus(task.status).label
        }
      >
        <AiStatusBadge status={task.status} />
      </Link>
      <div className="grid min-w-0 gap-1">
        <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
          <Link
            href={taskLink(project, task.id)}
            className="font-semibold text-accent hover:underline"
          >
            {kindLabel(task.kind)}
          </Link>
          <span className="text-xs text-muted">#{task.id}</span>
          <span className="text-sm">
            on <TargetLink project={project} task={task} />
          </span>
        </span>
        <span className="text-xs text-muted">
          by <Requester task={task} /> · via {triggerLabel(task.trigger)} ·{" "}
          {backendLabel(task.backend)}
        </span>
      </div>
      <div className="flex flex-wrap gap-x-3 text-xs text-muted lg:grid lg:gap-0.5">
        {duration && <span>Duration {duration}</span>}
        {cost && <span>Cost {cost}</span>}
        {!duration && !cost && isActiveTask(task) && (
          <span>
            {task.status === "running" ? "Running…" : "Waiting for a runner"}
          </span>
        )}
      </div>
      <span className="text-xs text-muted lg:justify-self-end">
        <TimeAgo value={task.created_at} prefix="created " />
      </span>
    </li>
  );
}

function Detail({
  label,
  children,
}: {
  label: string;
  children: React.ReactNode;
}) {
  return (
    <div className="grid grid-cols-[8rem_minmax(0,1fr)] gap-2">
      <dt className="font-semibold">{label}</dt>
      <dd className="min-w-0 wrap-anywhere">{children}</dd>
    </div>
  );
}

/** The validated result, as plain text (bot output is never rendered as HTML here). */
function ResultBody({ task }: { task: AiTask }) {
  const kind = task.kind as AiKind;
  const text = (value: string | undefined, label: string) =>
    value ? (
      <div className="grid gap-1">
        <h3 className="text-sm font-semibold">{label}</h3>
        <p className="text-sm whitespace-pre-wrap wrap-anywhere">{value}</p>
      </div>
    ) : null;
  switch (kind) {
    case "mr_review": {
      const r = parseResult(kind, task.result);
      if (!r) return null;
      return (
        <>
          {text(r.summary, "Summary")}
          {r.dropped_comments && (
            <p className="text-sm text-muted">
              Some comments were left out because they did not point at a line
              of the latest changes.
            </p>
          )}
        </>
      );
    }
    case "mention_answer":
      return text(parseResult(kind, task.result)?.answer, "Answer");
    case "mr_description": {
      const r = parseResult(kind, task.result);
      if (!r) return null;
      return (
        <>
          {text(r.title, "Title")}
          {text(r.description, "Description")}
          <p className="text-sm text-muted">
            {r.applied
              ? "Applied to the merge request."
              : "Returned to the form that asked for it; not applied."}
          </p>
        </>
      );
    }
    case "chat":
      return text(parseResult(kind, task.result)?.reply, "Reply");
    case "release_notes":
      return text(parseResult(kind, task.result)?.notes, "Release notes");
    case "triage": {
      const r = parseResult(kind, task.result);
      if (!r) return null;
      return (
        <>
          {text(r.summary, "Summary")}
          <p className="text-sm">
            <span className="font-semibold">Suggested labels: </span>
            {r.labels.length ? r.labels.join(", ") : "none"}
          </p>
          <p className="text-sm">
            <span className="font-semibold">Possible duplicates: </span>
            {r.duplicates.length
              ? r.duplicates.map((d) => "#" + String(d.iid)).join(", ")
              : "none"}
          </p>
        </>
      );
    }
    case "ci_convert": {
      const r = parseResult(kind, task.result);
      if (!r) return null;
      return (
        <>
          {r.lint && (
            <p className="text-sm">
              {r.lint.valid
                ? "The proposal is a valid configuration."
                : "The proposal has " +
                  String(r.lint.errors.length) +
                  " lint error(s)."}
            </p>
          )}
          <pre
            tabIndex={0}
            aria-label="Proposed configuration"
            className="max-h-80 overflow-auto rounded-lg border border-line bg-zinc-50 p-3 font-mono text-xs leading-5 dark:bg-zinc-900"
          >
            {r.yaml}
          </pre>
          {text(r.notes, "Notes")}
        </>
      );
    }
    case "implement_issue":
    case "fix_pipeline":
    case "cve_fix": {
      const r = parseResult(kind, task.result);
      if (!r) return null;
      return (
        <>
          {text(r.title, "Merge request title")}
          {r.sha && (
            <p className="text-sm">
              <span className="font-semibold">Commit </span>
              <code className="font-mono">{r.sha.slice(0, 8)}</code>
            </p>
          )}
        </>
      );
    }
    default:
      return null;
  }
}

/** `/-/ai/tasks/<id>` */
export function AiTaskDetail({
  project,
  id,
}: {
  project: Project;
  id: number;
}) {
  const account = useAccount();
  const task = useTask(project, id);
  const log = useTaskLog(project, task.data);
  const action = useTaskAction(project);
  const router = useRouter();
  const trail = [
    { label: "AI tasks", href: tasksLink(project) },
    { label: "#" + String(id) },
  ];
  const title = ["AI task #" + String(id), "AI tasks"];
  if (task.isPending)
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={trail} title={title} />
        <Loading />
      </div>
    );
  if (task.isError)
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={trail} title={title} />
        {isNotFound(task.error) ? (
          <NotFound
            what="AI task"
            back={{ href: tasksLink(project), label: "Back to AI tasks" }}
          />
        ) : (
          <Retry error={task.error} refetch={task.refetch} />
        )}
      </div>
    );
  const data = task.data;
  const can = taskPermissions(project, account.data?.id, data);
  const active = isActiveTask(data);
  const { links, comments } = resultLinks(project, data);
  const duration = taskDuration(data);
  const cost = formatCost(data.cost_usd);
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5">
      <Breadcrumbs path={project.full_path} trail={trail} title={title} />
      <header className="flex flex-wrap items-start justify-between gap-3 border-b border-line pb-4">
        <div className="grid min-w-0 gap-2">
          <h1 className="flex flex-wrap items-center gap-2 text-xl font-semibold tracking-tight">
            {kindLabel(data.kind)} <AiChip />
          </h1>
          <div
            className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-muted"
            aria-live="polite"
          >
            <AiStatusBadge status={data.status} />
            <span>
              Task #{data.id} on <TargetLink project={project} task={data} />,
              requested by <Requester task={data} />{" "}
              <TimeAgo value={data.created_at} />
            </span>
          </div>
        </div>
        <div className="flex flex-wrap gap-2">
          {can.cancel && (
            <Button
              variant="outline"
              disabled={action.isPending}
              onClick={() => {
                action.mutate({ task: data, action: "cancel" });
              }}
            >
              <CircleSlash />
              Cancel
            </Button>
          )}
          {can.retry && (
            <Button
              variant="outline"
              disabled={action.isPending}
              onClick={() => {
                action.mutate(
                  { task: data, action: "retry" },
                  {
                    onSuccess: (next) => {
                      router.push(taskLink(project, next.id));
                    },
                  },
                );
              }}
            >
              <RotateCw />
              Retry
            </Button>
          )}
        </div>
      </header>
      {data.status === "failed" && (
        <Alert>
          {data.error ?? "The task failed."} The task’s log may show more.
        </Alert>
      )}
      {data.status === "canceled" && (
        <p
          role="status"
          className="rounded-lg border border-line bg-panel p-3 text-sm text-muted"
        >
          This task was canceled. Nothing was posted.
        </p>
      )}
      <div className="grid min-w-0 gap-5 xl:grid-cols-[minmax(0,1fr)_22rem]">
        <div className="grid min-w-0 content-start gap-5">
          {data.status === "succeeded" && (
            <Panel className="grid gap-3">
              <h2 className="font-semibold">Result</h2>
              {links.length > 0 && (
                <ul className="grid gap-1 text-sm">
                  {links.map((item) => (
                    <li key={item.href}>
                      <Link
                        href={item.href}
                        className="font-medium text-accent hover:underline"
                      >
                        {item.label}
                      </Link>
                    </li>
                  ))}
                </ul>
              )}
              {comments > 1 && (
                <p className="text-sm text-muted">
                  {comments} comments were posted.
                </p>
              )}
              {data.merge_request_iid && data.kind !== "mr_description" && (
                <p className="text-sm text-muted">
                  The merge request is a draft by <code>@bigit-bot</code>. A
                  project member must review it and mark it as ready.
                </p>
              )}
              <ResultBody task={data} />
            </Panel>
          )}
          <section aria-labelledby="ai-log" className="grid min-w-0 gap-2">
            <h2 id="ai-log" className="font-semibold">
              Log
            </h2>
            {log.error !== undefined ? (
              <Alert>
                The log couldn’t be loaded.{" "}
                <button
                  type="button"
                  className="cursor-pointer underline"
                  onClick={() => void log.refresh()}
                >
                  Try again
                </button>
              </Alert>
            ) : !log.loaded ? (
              <Loading />
            ) : log.bytes === 0 && !active ? (
              <p className="text-sm text-muted">This task has no log.</p>
            ) : log.bytes === 0 ? (
              <p className="text-sm text-muted" aria-live="polite">
                {data.status === "queued"
                  ? "Waiting for an agent runner to pick up the task…"
                  : "Waiting for output…"}
              </p>
            ) : (
              <LogView
                model={log.model}
                version={log.version}
                running={active}
                height="min(60dvh, 36rem)"
              />
            )}
            <p className="text-xs text-muted">
              The log shows the runner’s steps and the agent’s last messages,
              never its token or prompt. Only the last 4 MiB are kept here.
            </p>
          </section>
        </div>
        <aside
          aria-label="Task details"
          className="grid content-start gap-4 text-sm"
        >
          <Panel className="p-4 sm:p-4">
            <dl className="grid gap-1.5">
              <Detail label="Kind">{kindLabel(data.kind)}</Detail>
              <Detail label="Status">{aiStatus(data.status).label}</Detail>
              <Detail label="Target">
                <TargetLink project={project} task={data} />
              </Detail>
              <Detail label="Started by">
                <Requester task={data} /> via {triggerLabel(data.trigger)}
              </Detail>
              <Detail label="Backend">{backendLabel(data.backend)}</Detail>
              {data.branch && (
                <Detail label="Branch">
                  <code className="font-mono text-xs">{data.branch}</code>
                </Detail>
              )}
              {data.started_at && (
                <Detail label="Started">
                  <TimeAgo value={data.started_at} />
                </Detail>
              )}
              {data.finished_at && (
                <Detail label="Finished">
                  <TimeAgo value={data.finished_at} />
                </Detail>
              )}
              {duration && <Detail label="Duration">{duration}</Detail>}
              {cost && <Detail label="Cost">{cost}</Detail>}
              {(data.tokens_in != null || data.tokens_out != null) && (
                <Detail label="Tokens">
                  {String(data.tokens_in ?? 0)} in ·{" "}
                  {String(data.tokens_out ?? 0)} out
                </Detail>
              )}
              {data.retried_from_id && (
                <Detail label="Retry of">
                  <Link
                    href={taskLink(project, data.retried_from_id)}
                    className="text-accent hover:underline"
                  >
                    #{data.retried_from_id}
                  </Link>
                </Detail>
              )}
            </dl>
          </Panel>
          {data.instructions && (
            <Panel className="grid gap-2 p-4 sm:p-4">
              <h2 className="font-semibold">Request</h2>
              <p className="whitespace-pre-wrap wrap-anywhere">
                {data.instructions}
              </p>
            </Panel>
          )}
        </aside>
      </div>
    </div>
  );
}
