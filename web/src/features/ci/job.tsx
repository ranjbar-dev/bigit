"use client";
import { useEffect, useMemo, useState } from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import * as Dialog from "@radix-ui/react-dialog";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import {
  CircleSlash,
  Download,
  FolderOpen,
  Pin,
  Play,
  RotateCw,
  Trash2,
  X,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Alert, describeFailure, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useLiveUpdates } from "@/features/shared/events";
import { Breadcrumbs, NotFound, TimeAgo } from "@/features/issues/components";
import { isNotFound, projectLink, type Project } from "@/features/issues/model";
import { link } from "@/features/repository/model";
import { api, complete, failure, read } from "@/lib/api/client";
import {
  ciKeys,
  useJob,
  useJobAction,
  useLivePipelines,
  usePipelineJobs,
} from "./api";
import { plainText, styleClass } from "./ansi";
import { jobActionFor, JobRow } from "./components";
import { LogModel } from "./log";
import { LogView } from "./log-view";
import {
  artifactsLink,
  ciPermissions,
  failureReason,
  formatBytes,
  formatDuration,
  isActive,
  jobDuration,
  jobLink,
  pipelineLink,
  statusKind,
  type Job,
} from "./model";
import { StatusBadge } from "./status";
import { readWholeTrace, useTrace } from "./trace";

import { FixWithAi } from "@/features/ai/ci";
export const artifactsDownload = (project: { id: number }, job: number) =>
  "/api/v1/projects/" +
  String(project.id) +
  "/jobs/" +
  String(job) +
  "/artifacts";

function EraseJob({ project, job }: { project: Project; job: Job }) {
  const action = useJobAction(project);
  const [open, setOpen] = useState(false);
  return (
    <Dialog.Root open={open} onOpenChange={setOpen}>
      <Dialog.Trigger asChild>
        <Button
          variant="outline"
          aria-label="Erase job log and artifacts"
          title="Erase job log and artifacts"
        >
          <Trash2 />
          Erase
        </Button>
      </Dialog.Trigger>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content className="fixed top-1/2 left-1/2 z-50 grid w-[min(94vw,30rem)] -translate-x-1/2 -translate-y-1/2 gap-4 rounded-xl border border-line bg-panel p-6 shadow-xl">
          <div className="flex items-start justify-between gap-3">
            <Dialog.Title className="text-lg font-semibold">
              Erase job log and artifacts?
            </Dialog.Title>
            <Dialog.Close aria-label="Close">
              <X size={18} />
            </Dialog.Close>
          </div>
          <Dialog.Description className="text-muted">
            The log and artifacts of {job.name} will be deleted. This action
            cannot be undone.
          </Dialog.Description>
          <div className="flex justify-end gap-2">
            <Dialog.Close asChild>
              <Button variant="outline">Cancel</Button>
            </Dialog.Close>
            <Button
              className="bg-red-600 hover:bg-red-700"
              disabled={action.isPending}
              onClick={() => {
                action.mutate(
                  { job, action: "erase" },
                  {
                    onSuccess: () => {
                      setOpen(false);
                      location.reload();
                    },
                  },
                );
              }}
            >
              Erase job log and artifacts
            </Button>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

const ACTION = {
  retry: { label: "Retry", icon: RotateCw },
  cancel: { label: "Cancel", icon: CircleSlash },
  play: { label: "Run job", icon: Play },
};

function Actions({ project, job }: { project: Project; job: Job }) {
  const can = ciPermissions(project);
  const mutation = useJobAction(project);
  const router = useRouter();
  const action = jobActionFor(job);
  if (!can.run) return null;
  return (
    <div className="flex flex-wrap gap-2">
      {action && action !== "erase" && (
        <Button
          variant={action === "cancel" ? "outline" : "default"}
          disabled={mutation.isPending}
          onClick={() => {
            mutation.mutate(
              { job, action },
              {
                onSuccess: (next) => {
                  if (next.id !== job.id)
                    router.push(jobLink(project, next.id));
                },
              },
            );
          }}
        >
          {(() => {
            const Icon = ACTION[action].icon;
            return <Icon />;
          })()}
          {ACTION[action].label}
        </Button>
      )}
      {can.erase &&
        !isActive(job.status) &&
        !job.erased &&
        (job.trace_size > 0 || job.artifacts_file) && (
          <EraseJob project={project} job={job} />
        )}
    </div>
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
    <div className="flex gap-2">
      <dt className="shrink-0 font-semibold">{label}:</dt>
      <dd className="min-w-0 wrap-anywhere">{children}</dd>
    </div>
  );
}

/** "Keep" (Developer, while an expiry is set) and "Delete" (Maintainer) for a job's artifacts. */
function ArtifactActions({ project, job }: { project: Project; job: Job }) {
  const client = useQueryClient();
  const can = ciPermissions(project);
  const [confirm, setConfirm] = useState(false);
  const path = { id: String(project.id), job_id: job.id };
  const refresh = () =>
    client.invalidateQueries({ queryKey: ciKeys.job(project.id, job.id) });
  const keep = useMutation({
    mutationFn: () =>
      read(
        api.POST("/api/v1/projects/{id}/jobs/{job_id}/artifacts/keep", {
          params: { path },
        }),
      ),
    onSuccess: (updated) => {
      client.setQueryData(ciKeys.job(project.id, job.id), updated);
      toast.success("The artifacts are kept until deleted.");
    },
    onError: (error) => toast.error(describeFailure(error)),
  });
  const remove = useMutation({
    mutationFn: () =>
      complete(
        api.DELETE("/api/v1/projects/{id}/jobs/{job_id}/artifacts", {
          params: { path },
        }),
      ),
    onSuccess: () => {
      toast.success("Artifacts deleted.");
    },
    onError: (error) => toast.error(describeFailure(error)),
    onSettled: () => {
      setConfirm(false);
      void refresh();
    },
  });
  return (
    <>
      {can.run && job.artifacts_file?.expire_at && (
        <Button
          variant="outline"
          disabled={keep.isPending}
          onClick={() => {
            keep.mutate();
          }}
        >
          <Pin />
          Keep
        </Button>
      )}
      {can.settings &&
        (confirm ? (
          <span className="flex flex-wrap items-center gap-2">
            <Button
              className="bg-red-600 hover:bg-red-700"
              disabled={remove.isPending}
              onClick={() => {
                remove.mutate();
              }}
            >
              {remove.isPending ? "Deleting…" : "Delete artifacts"}
            </Button>
            <Button
              variant="outline"
              onClick={() => {
                setConfirm(false);
              }}
            >
              Cancel
            </Button>
          </span>
        ) : (
          <Button
            variant="outline"
            className="text-red-700 dark:text-red-400"
            onClick={() => {
              setConfirm(true);
            }}
          >
            <Trash2 />
            Delete
          </Button>
        ))}
    </>
  );
}

function Sidebar({ project, job }: { project: Project; job: Job }) {
  // Earlier attempts too, under the current one (GitLab's job sidebar).
  const jobs = usePipelineJobs(project, job.pipeline.id, { retried: true });
  // The pipeline's other jobs change while this one runs.
  useLivePipelines(project, [job.pipeline.id]);
  const stages = useMemo(() => {
    const names = new Map<string, number>();
    for (const item of jobs.data ?? [])
      names.set(item.stage, item.stage_position);
    return [...names].sort((a, b) => a[1] - b[1]).map(([name]) => name);
  }, [jobs.data]);
  const duration = jobDuration(job);
  const artifacts = job.artifacts_file;
  return (
    <aside
      aria-label="Job details"
      className="grid content-start gap-4 text-sm"
    >
      <Panel className="grid gap-3 p-4 sm:p-4">
        <dl className="grid gap-1.5">
          {duration !== undefined && (
            <Detail label="Duration">{formatDuration(duration)}</Detail>
          )}
          {job.finished_at && (
            <Detail label="Finished">
              <TimeAgo value={job.finished_at} />
            </Detail>
          )}
          {job.queued_at && !job.started_at && (
            <Detail label="Queued">
              <TimeAgo value={job.queued_at} />
            </Detail>
          )}
          {job.timeout ? (
            <Detail label="Timeout">{formatDuration(job.timeout)}</Detail>
          ) : null}
          {job.runner && (
            <Detail label="Runner">
              #{job.runner.id} ({job.runner.description || "no description"})
            </Detail>
          )}
          {job.coverage != null && (
            <Detail label="Coverage">{String(job.coverage)}%</Detail>
          )}
          {job.failure_reason && (
            <Detail label="Failure reason">
              {failureReason(job.failure_reason)}
            </Detail>
          )}
          {job.exit_code != null && (
            <Detail label="Exit code">{String(job.exit_code)}</Detail>
          )}
          {job.scheduled_at && job.status === "scheduled" && (
            <Detail label="Starts">
              <TimeAgo value={job.scheduled_at} />
            </Detail>
          )}
          {job.tag_list.length > 0 && (
            <Detail label="Tags">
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
            </Detail>
          )}
        </dl>
      </Panel>
      {artifacts && !job.erased && (
        <Panel className="grid gap-2 p-4 sm:p-4">
          <h2 className="font-semibold">Job artifacts</h2>
          <p className="text-muted">
            {formatBytes(artifacts.size)}
            {artifacts.expire_at ? (
              <>
                {" · "}
                {Date.parse(artifacts.expire_at) > Date.now()
                  ? "removed "
                  : "expired "}
                <TimeAgo value={artifacts.expire_at} />
              </>
            ) : (
              " · kept until deleted"
            )}
          </p>
          <div className="flex flex-wrap gap-2">
            <Button asChild variant="outline">
              <a href={artifactsDownload(project, job.id)} download>
                <Download />
                Download
              </a>
            </Button>
            <Button asChild variant="outline">
              <Link href={artifactsLink(project, job.id)}>
                <FolderOpen />
                Browse
              </Link>
            </Button>
            <ArtifactActions project={project} job={job} />
          </div>
        </Panel>
      )}
      <Panel className="grid gap-2 p-4 sm:p-4">
        <p>
          <span className="font-semibold">Commit </span>
          <Link
            href={link(project, "commit", job.pipeline.sha)}
            className="font-mono text-accent underline underline-offset-2"
          >
            {job.pipeline.sha.slice(0, 8)}
          </Link>
        </p>
        <p>
          <span className="font-semibold">Pipeline </span>
          <Link
            href={pipelineLink(project, job.pipeline.id)}
            className="text-accent underline underline-offset-2"
          >
            #{job.pipeline.id}
          </Link>{" "}
          for{" "}
          <Link
            href={link(project, "commits", job.pipeline.ref)}
            className="font-mono text-xs text-accent underline underline-offset-2"
          >
            {job.pipeline.ref}
          </Link>
        </p>
      </Panel>
      <Panel className="grid gap-3 p-4 sm:p-4">
        <h2 className="font-semibold">Pipeline jobs</h2>
        {jobs.isError ? (
          <p className="text-muted">The pipeline’s jobs couldn’t be loaded.</p>
        ) : (
          (stages.length ? stages : [job.stage]).map((stage) => (
            <section key={stage} className="grid gap-1">
              <h3 className="text-xs font-semibold text-muted">{stage}</h3>
              <ul aria-label={"Jobs in stage " + stage} className="grid">
                {(jobs.data ?? [])
                  .filter((item) => item.stage === stage)
                  .sort(
                    (a, b) =>
                      a.name.localeCompare(b.name, undefined, {
                        numeric: true,
                      }) ||
                      Number(a.retried) - Number(b.retried) ||
                      b.id - a.id,
                  )
                  .map((item) => (
                    <JobRow
                      key={item.id}
                      project={project}
                      job={item}
                      current={item.id === job.id}
                    />
                  ))}
              </ul>
            </section>
          ))
        )}
      </Panel>
    </aside>
  );
}

/** Refetches the job and tails the log from the event stream (`job:<id>`). */
function useLiveJob(project: Project, job: number, more: () => Promise<void>) {
  const client = useQueryClient();
  useLiveUpdates(["job:" + String(job)], ({ change }) => {
    if (change === "trace" || change === "resync") void more();
    if (change !== "trace") {
      void client.invalidateQueries({ queryKey: ciKeys.job(project.id, job) });
      void more();
    }
  });
}

function Empty({ job, project }: { job: Job; project: Project }) {
  const can = ciPermissions(project);
  if (job.status === "manual")
    return (
      <Panel className="grid justify-items-center gap-2 py-10 text-center">
        <h2 className="text-lg font-semibold">
          This job requires a manual action
        </h2>
        <p className="max-w-md text-muted">
          This job runs only when someone starts it.{" "}
          {can.run ? "Use “Run job” to start it." : ""}
        </p>
      </Panel>
    );
  if (job.status === "scheduled" && job.scheduled_at)
    return (
      <Panel className="grid justify-items-center gap-2 py-10 text-center">
        <h2 className="text-lg font-semibold">This is a delayed job</h2>
        <p className="text-muted">
          It starts automatically <TimeAgo value={job.scheduled_at} />.
        </p>
      </Panel>
    );
  if (job.status === "pending" || job.status === "created")
    return (
      <Panel className="grid justify-items-center gap-2 py-10 text-center">
        <h2 className="text-lg font-semibold">
          {job.status === "pending"
            ? "This job has not started yet"
            : "This job is waiting for earlier jobs"}
        </h2>
        <p className="max-w-md text-muted">
          {job.status === "pending"
            ? "It is waiting for a runner that matches its tags to pick it up."
            : "It starts when the jobs it depends on have finished."}
        </p>
        {job.status === "pending" && can.settings && (
          <Link
            href={projectLink(project, "settings", "ci_cd") + "#runners"}
            className="font-medium text-accent hover:underline"
          >
            Check the project’s runners
          </Link>
        )}
      </Panel>
    );
  return null;
}

/** `/-/jobs/<id>` */
export function JobPage({ project, id }: { project: Project; id: number }) {
  const job = useJob(project, id);
  const trace = useTrace(project, id);
  useLiveJob(project, id, trace.more);
  const trail = [{ label: "Jobs" }, { label: "#" + String(id) }];
  const status = job.data?.status;
  const more = trace.more;
  // A finished job's last bytes may arrive with the final state change.
  useEffect(() => {
    if (status && !isActive(status)) void more();
  }, [status, more]);
  if (job.isPending)
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={trail} />
        <Loading />
      </div>
    );
  if (job.isError)
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={trail} />
        {isNotFound(job.error) ? (
          <NotFound
            what="job"
            back={{
              href: projectLink(project, "pipelines"),
              label: "Back to pipelines",
            }}
          />
        ) : (
          <Retry error={job.error} refetch={job.refetch} />
        )}
      </div>
    );
  const data = job.data;
  const kind = statusKind(data.status, { allowFailure: data.allow_failure });
  const running = isActive(data.status);
  const hasLog = trace.model.length > 0 || data.trace_size > 0;
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5">
      <Breadcrumbs
        path={project.full_path}
        trail={[
          { label: "Pipelines", href: projectLink(project, "pipelines") },
          {
            label: "#" + String(data.pipeline.id),
            href: pipelineLink(project, data.pipeline.id),
          },
          { label: data.name },
        ]}
        title={[data.name + " (#" + String(id) + ")", "Jobs"]}
      />
      <header className="flex flex-wrap items-start justify-between gap-3 border-b border-line pb-4">
        <div className="grid min-w-0 gap-2">
          <h1 className="text-xl font-semibold tracking-tight wrap-anywhere">
            {data.name}
          </h1>
          <div
            className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-muted"
            aria-live="polite"
          >
            <StatusBadge kind={kind} />
            <span>
              Job #{data.id} {data.started_at ? "started" : "created"}{" "}
              <TimeAgo value={data.started_at ?? data.created_at} />
            </span>
            {data.allow_failure && <span>· allowed to fail</span>}
            {data.retried && <span>· retried (a newer attempt exists)</span>}
          </div>
        </div>
        <div className="flex flex-wrap items-start gap-2">
          <FixWithAi project={project} job={data} />
          <Actions project={project} job={data} />
        </div>
      </header>
      <div className="grid min-w-0 gap-5 xl:grid-cols-[minmax(0,1fr)_20rem]">
        <div className="grid min-w-0 content-start gap-3">
          {data.erased ? (
            <Panel className="py-8 text-center text-muted">
              The job log and artifacts were erased.
            </Panel>
          ) : !hasLog ? (
            <Empty job={data} project={project} />
          ) : null}
          {trace.truncated && (
            <p
              role="status"
              className="rounded-lg border border-amber-600/30 bg-amber-50 p-3 text-sm text-amber-900 dark:bg-amber-400/10 dark:text-amber-200"
            >
              The job log exceeded the 16 MiB limit. Only the first 16 MiB were
              stored.
            </p>
          )}
          {trace.error !== undefined && (
            <Alert>
              The job log couldn’t be loaded.{" "}
              <button
                type="button"
                className="underline"
                onClick={() => void trace.more()}
              >
                Try again
              </button>
            </Alert>
          )}
          {!data.erased && (hasLog || running) && (
            <>
              <div className="flex flex-wrap items-center justify-between gap-2 text-sm">
                <span className="text-muted" aria-live="polite">
                  {trace.size ? formatBytes(trace.size) : ""}
                  {trace.loaded < Math.min(trace.size, 16 * 1024 * 1024) &&
                  !running
                    ? " · loading " +
                      String(
                        Math.round(
                          (trace.loaded / Math.max(1, trace.size)) * 100,
                        ),
                      ) +
                      "%"
                    : ""}
                </span>
                <Link
                  href={jobLink(project, id) + "/raw"}
                  className="font-medium text-accent hover:underline"
                >
                  Show complete raw
                </Link>
              </div>
              <LogView
                model={trace.model}
                version={trace.version}
                running={running}
              />
            </>
          )}
        </div>
        <Sidebar project={project} job={data} />
      </div>
    </div>
  );
}

/** The last lines of a job log (Failed jobs tab). */
export function TraceExcerpt({ project, job }: { project: Project; job: Job }) {
  const tail = useQuery({
    queryKey: [...ciKeys.job(project.id, job.id), "excerpt", job.trace_size],
    enabled: job.trace_size > 0,
    queryFn: async () => {
      const offset = Math.max(
        0,
        Math.min(job.trace_size, 16 * 1024 * 1024) - 16384,
      );
      const { response, data, error } = await api.GET(
        "/api/v1/projects/{id}/jobs/{job_id}/trace",
        {
          params: {
            path: { id: String(project.id), job_id: job.id },
            query: { offset, limit: 16384 },
          },
        },
      );
      if (!response.ok || !data) throw failure(response, error);
      const model = new LogModel();
      // Drop the first, possibly partial line of a slice from the middle.
      model.append(
        offset > 0
          ? data.content.slice(data.content.indexOf("\n") + 1)
          : data.content,
      );
      model.finish();
      return model;
    },
  });
  if (job.trace_size === 0)
    return <p className="px-4 pb-4 text-sm text-muted">This job has no log.</p>;
  if (tail.isPending)
    return (
      <div className="px-4 pb-4">
        <Loading />
      </div>
    );
  if (tail.isError)
    return (
      <p className="px-4 pb-4 text-sm text-muted">
        The log couldn’t be loaded.
      </p>
    );
  const lines = tail.data.lines.filter((line) => !line.empty).slice(-20);
  return (
    <div className="mx-4 mb-4 overflow-x-auto rounded-lg bg-zinc-900 p-3 font-mono text-[13px] leading-5 text-zinc-100">
      {lines.map((line) => (
        <div key={line.number} className="whitespace-pre">
          {line.segments.map((segment, index) => (
            <span
              key={index}
              className={styleClass(segment.style) || undefined}
            >
              {segment.text.slice(0, 2000)}
            </span>
          ))}
        </div>
      ))}
    </div>
  );
}

/** `/-/jobs/<id>/raw`: the whole log as plain text. */
export function RawTrace({ project, id }: { project: Project; id: number }) {
  const raw = useQuery({
    queryKey: [...ciKeys.job(project.id, id), "raw"],
    queryFn: () => readWholeTrace(project, id),
    staleTime: 0,
  });
  const text = useMemo(
    () => (raw.data ? plainText(raw.data.text) : ""),
    [raw.data],
  );
  if (raw.isPending) return <Loading variant="page" />;
  if (raw.isError)
    return isNotFound(raw.error) ? (
      <NotFound what="job" />
    ) : (
      <Retry error={raw.error} refetch={raw.refetch} />
    );
  return (
    <div className="grid min-w-0 gap-3">
      <div className="flex flex-wrap items-center gap-3">
        <Link
          href={jobLink(project, id)}
          className="font-medium text-accent hover:underline"
        >
          Back to job #{id}
        </Link>
        <Button
          variant="outline"
          onClick={() => {
            const blob = new Blob([raw.data.text], {
              type: "text/plain;charset=utf-8",
            });
            const url = URL.createObjectURL(blob);
            const anchor = document.createElement("a");
            anchor.href = url;
            anchor.download = "job-" + String(id) + ".log";
            anchor.click();
            URL.revokeObjectURL(url);
          }}
        >
          <Download />
          Download raw log
        </Button>
        {raw.data.truncated && (
          <span className="text-sm text-muted">The log was cut at 16 MiB.</span>
        )}
      </div>
      <pre
        tabIndex={0}
        aria-label="Raw job log"
        className="overflow-x-auto rounded-lg border border-line bg-panel p-4 font-mono text-xs leading-5 whitespace-pre-wrap wrap-anywhere"
      >
        {text}
      </pre>
    </div>
  );
}
