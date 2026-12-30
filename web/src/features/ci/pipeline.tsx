"use client";
import { UserAvatar } from "@/features/shared/avatar";
import { useState } from "react";
import Link from "next/link";
import * as Dialog from "@radix-ui/react-dialog";
import {
  CalendarClock,
  CircleSlash,
  RotateCw,
  Timer,
  Trash2,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Alert, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { Breadcrumbs, NotFound, TimeAgo } from "@/features/issues/components";
import { isNotFound, projectLink, type Project } from "@/features/issues/model";
import { api, complete } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import {
  actionFailure,
  useLivePipelines,
  usePipeline,
  usePipelineAction,
  usePipelineJobs,
} from "./api";
import { JobActionButton, live } from "./components";
import { PipelineGraph } from "./graph-view";
import {
  ciPermissions,
  failureReason,
  formatDuration,
  jobDuration,
  jobLink,
  pipelineLink,
  sourceLabel,
  STATUSES,
  statusKind,
  type Job,
  type Pipeline,
} from "./model";
import { PipelineMeta } from "./pipelines";
import { StatusBadge, StatusIcon } from "./status";
import { TraceExcerpt } from "./job";
import { PipelineTests, usePipelineTestSummary } from "./tests";

export type PipelineTab = "pipeline" | "builds" | "failures" | "test_report";

function DeletePipeline({
  project,
  pipeline,
}: {
  project: Project;
  pipeline: Pipeline;
}) {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  return (
    <Dialog.Root open={open} onOpenChange={setOpen}>
      <Dialog.Trigger asChild>
        <Button variant="outline" className="text-red-700 dark:text-red-400">
          <Trash2 />
          Delete
        </Button>
      </Dialog.Trigger>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content className="fixed top-1/2 left-1/2 z-50 grid w-[min(94vw,30rem)] -translate-x-1/2 -translate-y-1/2 gap-4 rounded-xl border border-line bg-panel p-6 shadow-xl">
          <div className="flex items-start justify-between gap-3">
            <Dialog.Title className="text-lg font-semibold">
              Delete pipeline #{pipeline.id}?
            </Dialog.Title>
            <Dialog.Close aria-label="Close">
              <X size={18} />
            </Dialog.Close>
          </div>
          <Dialog.Description className="text-muted">
            Are you sure you want to delete this pipeline? Doing so will expire
            all pipeline caches and delete all related objects, such as job logs
            and artifacts. This action cannot be undone.
          </Dialog.Description>
          {error && <Alert>{error}</Alert>}
          <div className="flex justify-end gap-2">
            <Dialog.Close asChild>
              <Button variant="outline">Cancel</Button>
            </Dialog.Close>
            <Button
              className="bg-red-600 hover:bg-red-700"
              disabled={busy}
              onClick={() => {
                setBusy(true);
                setError("");
                void complete(
                  api.DELETE("/api/v1/projects/{id}/pipelines/{pipeline_id}", {
                    params: {
                      path: {
                        id: String(project.id),
                        pipeline_id: pipeline.id,
                      },
                    },
                  }),
                )
                  .then(() => {
                    toast.success(
                      "Pipeline #" + String(pipeline.id) + " deleted",
                    );
                    location.assign(projectLink(project, "pipelines"));
                  })
                  .catch((failure: unknown) => {
                    setBusy(false);
                    setError(actionFailure(failure, "delete"));
                  });
              }}
            >
              {busy ? "Deleting…" : "Delete pipeline"}
            </Button>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function Header({
  project,
  pipeline,
}: {
  project: Project;
  pipeline: Pipeline;
}) {
  const kind = statusKind(pipeline.status, { warnings: pipeline.warnings });
  const can = ciPermissions(project);
  const action = usePipelineAction(project);
  const canCancel = live(pipeline.status) && pipeline.status !== "manual";
  const canRetry =
    pipeline.status === "failed" || pipeline.status === "canceled";
  return (
    <header className="grid gap-3 border-b border-line pb-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="grid min-w-0 flex-1 basis-80 gap-2">
          <h1 className="text-xl font-semibold tracking-tight wrap-anywhere">
            {pipeline.name || "Pipeline #" + String(pipeline.id)}
          </h1>
          <div
            className="flex flex-wrap items-center gap-x-3 gap-y-1.5 text-sm"
            aria-live="polite"
          >
            <StatusBadge kind={kind} />
            <span className="text-muted">
              #{pipeline.id} · IID {pipeline.iid} ·{" "}
              {sourceLabel(pipeline.source)}
            </span>
            {pipeline.user && (
              <span className="flex items-center gap-1.5 text-muted">
                created by
                <UserAvatar user={pipeline.user} size={20} />
                <span className="font-medium text-zinc-950 dark:text-zinc-50">
                  {pipeline.user.name}
                </span>
              </span>
            )}
            <TimeAgo value={pipeline.created_at} />
          </div>
          <PipelineMeta project={project} pipeline={pipeline} wrap />
          <div className="flex flex-wrap gap-x-4 gap-y-1 text-sm text-muted">
            {pipeline.duration ? (
              <span className="flex items-center gap-1">
                <Timer size={14} aria-hidden />
                Duration {formatDuration(pipeline.duration)}
              </span>
            ) : null}
            {pipeline.finished_at && (
              <span className="flex items-center gap-1">
                <CalendarClock size={14} aria-hidden />
                Finished <TimeAgo value={pipeline.finished_at} />
              </span>
            )}
            {pipeline.merge_request_iid ? (
              <Link
                className="text-accent hover:underline"
                href={projectLink(
                  project,
                  "merge_requests",
                  String(pipeline.merge_request_iid),
                )}
              >
                !{pipeline.merge_request_iid}
              </Link>
            ) : null}
          </div>
        </div>
        <div className="flex flex-wrap gap-2">
          {can.run && canRetry && (
            <Button
              variant="outline"
              disabled={action.isPending}
              onClick={() => {
                action.mutate({ pipeline, action: "retry" });
              }}
            >
              <RotateCw />
              Retry
            </Button>
          )}
          {can.run && canCancel && (
            <Button
              variant="outline"
              disabled={action.isPending}
              onClick={() => {
                action.mutate({ pipeline, action: "cancel" });
              }}
            >
              <CircleSlash />
              Cancel pipeline
            </Button>
          )}
          {can.remove && (
            <DeletePipeline project={project} pipeline={pipeline} />
          )}
        </div>
      </div>
    </header>
  );
}

function Tabs({
  project,
  pipeline,
  tab,
  jobs,
}: {
  project: Project;
  pipeline: Pipeline;
  tab: PipelineTab;
  jobs?: Job[];
}) {
  const failed = jobs?.filter((job) => job.status === "failed").length;
  const tests = usePipelineTestSummary(project, pipeline.id);
  const tabs: {
    value: PipelineTab;
    label: string;
    count?: number;
    href: string;
  }[] = [
    {
      value: "pipeline",
      label: "Pipeline",
      href: pipelineLink(project, pipeline.id),
    },
    {
      value: "builds",
      label: "Jobs",
      count: jobs?.length,
      href: pipelineLink(project, pipeline.id, "builds"),
    },
    ...(failed
      ? [
          {
            value: "failures" as const,
            label: "Failed jobs",
            count: failed,
            href: pipelineLink(project, pipeline.id, "failures"),
          },
        ]
      : []),
    ...(tests.data?.total.count || tab === "test_report"
      ? [
          {
            value: "test_report" as const,
            label: "Tests",
            count: tests.data?.total.count,
            href: pipelineLink(project, pipeline.id, "test_report"),
          },
        ]
      : []),
  ];
  return (
    <nav
      aria-label="Pipeline tabs"
      className="flex min-w-0 gap-1 overflow-x-auto border-b border-line"
    >
      {tabs.map((item) => {
        const active = item.value === tab;
        return (
          <Link
            key={item.value}
            href={item.href}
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

/** The Jobs tab: GitLab's job table, retried attempts behind a toggle. */
export function JobsTable({
  project,
  pipeline,
}: {
  project: Project;
  pipeline: Pipeline;
}) {
  const [retried, setRetried] = useState(false);
  const jobs = usePipelineJobs(project, pipeline.id, { retried });
  if (jobs.isPending) return <Loading />;
  if (jobs.isError) return <Retry error={jobs.error} refetch={jobs.refetch} />;
  const hasRetried = retried && jobs.data.some((job) => job.retried);
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-3">
      <label className="flex items-center gap-2 justify-self-start text-sm">
        <input
          type="checkbox"
          className="size-4 accent-indigo-600"
          checked={retried}
          onChange={(event) => {
            setRetried(event.target.checked);
          }}
        />
        Show retried jobs
      </label>
      <Panel className="relative overflow-x-auto p-0 sm:p-0">
        <table className="w-full min-w-[44rem] text-sm">
          <caption className="sr-only">Jobs of pipeline #{pipeline.id}</caption>
          <thead className="border-b border-line text-left text-xs text-muted">
            <tr>
              <th className="p-3 font-semibold">Status</th>
              <th className="p-3 font-semibold">Job</th>
              <th className="p-3 font-semibold">Stage</th>
              <th className="p-3 font-semibold">Duration</th>
              <th className="p-3 font-semibold">Coverage</th>
              <th className="p-3">
                <span className="sr-only">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody className="divide-y divide-line">
            {jobs.data.map((job) => {
              const kind = statusKind(job.status, {
                allowFailure: job.allow_failure,
              });
              return (
                <tr key={job.id} className={cn(job.retried && "text-muted")}>
                  <td className="p-3">
                    <StatusBadge kind={kind} />
                  </td>
                  <td className="p-3">
                    <div className="grid gap-0.5">
                      <Link
                        href={jobLink(project, job.id)}
                        className="font-medium text-accent hover:underline"
                      >
                        {job.name}
                      </Link>
                      <span className="text-xs text-muted">
                        #{job.id}
                        {job.retried && " · retried"}
                        {job.allow_failure && " · allowed to fail"}
                        {job.when === "manual" && " · manual"}
                        {job.failure_reason &&
                          " · " + failureReason(job.failure_reason)}
                      </span>
                      {job.tag_list.length > 0 && (
                        <span className="flex flex-wrap gap-1">
                          {job.tag_list.map((tag) => (
                            <span
                              key={tag}
                              className="rounded-full border border-line px-1.5 text-xs"
                            >
                              {tag}
                            </span>
                          ))}
                        </span>
                      )}
                    </div>
                  </td>
                  <td className="p-3">{job.stage}</td>
                  <td className="p-3 font-mono text-xs">
                    {formatDuration(jobDuration(job))}
                  </td>
                  <td className="p-3">
                    {job.coverage != null ? String(job.coverage) + "%" : ""}
                  </td>
                  <td className="p-3 text-right">
                    <JobActionButton project={project} job={job} />
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </Panel>
      {retried && !hasRetried && (
        <p className="text-sm text-muted">
          No job of this pipeline was retried.
        </p>
      )}
    </div>
  );
}

function FailedJobs({ project, jobs }: { project: Project; jobs: Job[] }) {
  const failed = jobs.filter((job) => job.status === "failed");
  if (!failed.length) return <p className="text-muted">No jobs failed.</p>;
  return (
    <ul
      className="grid grid-cols-[minmax(0,1fr)] gap-4"
      aria-label="Failed jobs"
    >
      {failed.map((job) => (
        <li key={job.id}>
          <Panel className="grid grid-cols-[minmax(0,1fr)] gap-3 p-0 sm:p-0">
            <div className="flex flex-wrap items-center gap-3 border-b border-line p-4">
              <StatusIcon
                kind={statusKind(job.status, {
                  allowFailure: job.allow_failure,
                })}
                label={STATUSES.failed.label}
              />
              <Link
                href={jobLink(project, job.id)}
                className="font-semibold text-accent hover:underline"
              >
                {job.name}
              </Link>
              <span className="text-sm text-muted">
                {job.stage}
                {job.failure_reason &&
                  " · " + failureReason(job.failure_reason)}
                {job.allow_failure && " · allowed to fail"}
              </span>
              <span className="ml-auto">
                <JobActionButton project={project} job={job} size="default" />
              </span>
            </div>
            <TraceExcerpt project={project} job={job} />
          </Panel>
        </li>
      ))}
    </ul>
  );
}

/** `/-/pipelines/<id>[/builds|/failures]` */
export function PipelineDetail({
  project,
  id,
  tab,
}: {
  project: Project;
  id: number;
  tab: PipelineTab;
}) {
  const pipeline = usePipeline(project, id);
  const jobs = usePipelineJobs(project, id);
  useLivePipelines(project, [id]);
  const trail = [
    { label: "Pipelines", href: projectLink(project, "pipelines") },
    { label: "#" + String(id) },
  ];
  if (pipeline.isPending)
    return (
      <div className="grid gap-5">
        <Breadcrumbs
          path={project.full_path}
          trail={trail}
          title={["Pipeline #" + String(id), "Pipelines"]}
        />
        <Loading />
      </div>
    );
  if (pipeline.isError)
    return (
      <div className="grid gap-5">
        <Breadcrumbs
          path={project.full_path}
          trail={trail}
          title={["Pipeline #" + String(id), "Pipelines"]}
        />
        {isNotFound(pipeline.error) ? (
          <NotFound
            what="pipeline"
            back={{
              href: projectLink(project, "pipelines"),
              label: "Back to pipelines",
            }}
          />
        ) : (
          <Retry
            heading="Pipeline"
            error={pipeline.error}
            refetch={pipeline.refetch}
          />
        )}
      </div>
    );
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5">
      <Breadcrumbs
        path={project.full_path}
        trail={trail}
        title={["Pipeline #" + String(id), "Pipelines"]}
      />
      <Header project={project} pipeline={pipeline.data} />
      {pipeline.data.yaml_errors && (
        <section
          aria-label="Configuration errors"
          className="grid gap-2 rounded-xl border border-red-600/30 bg-red-50 p-4 text-red-800 dark:bg-red-400/10 dark:text-red-300"
        >
          <h2 className="font-semibold">
            This pipeline could not run: its configuration is invalid
          </h2>
          <pre className="font-mono text-xs whitespace-pre-wrap wrap-anywhere">
            {pipeline.data.yaml_errors}
          </pre>
          {ciPermissions(project).run && (
            <Link
              href={
                projectLink(project, "ci", "editor") +
                "?branch_name=" +
                encodeURIComponent(pipeline.data.ref)
              }
              className="justify-self-start font-medium underline"
            >
              Edit the configuration in the pipeline editor
            </Link>
          )}
        </section>
      )}
      <Tabs
        project={project}
        pipeline={pipeline.data}
        tab={tab}
        jobs={jobs.data}
      />
      {tab === "builds" ? (
        <JobsTable project={project} pipeline={pipeline.data} />
      ) : tab === "test_report" ? (
        <PipelineTests project={project} pipeline={pipeline.data} />
      ) : jobs.isPending ? (
        <Loading />
      ) : jobs.isError ? (
        <Retry error={jobs.error} refetch={jobs.refetch} />
      ) : tab === "failures" ? (
        <FailedJobs project={project} jobs={jobs.data} />
      ) : jobs.data.length ? (
        <PipelineGraph
          project={project}
          pipeline={pipeline.data}
          jobs={jobs.data}
        />
      ) : (
        <p className="text-muted">This pipeline has no jobs.</p>
      )}
    </div>
  );
}
