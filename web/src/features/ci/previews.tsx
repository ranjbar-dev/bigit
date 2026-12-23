"use client";
import { useEffect, useRef } from "react";
import Link from "next/link";
import { Loading } from "@/components/ui/spinner";
import { useLiveFallback, useLiveUpdates } from "@/features/shared/events";
import { useLivePipelines, usePipeline, usePipelineJobs } from "./api";
import { stageColumns } from "./graph";
import { LogSegments } from "./log-view";
import {
  formatDuration,
  isActive,
  jobLink,
  pipelineLink,
  STATUSES,
  statusKind,
  type Job,
} from "./model";
import { StatusBadge, StatusIcon } from "./status";
import { useTrace } from "./trace";

type ProjectRef = { id: number; full_path: string };

/** The end of a log that the preview reads, in bytes, and the lines it shows. */
const TAIL = 16 * 1024;
const LINES = 200;
const LINE_LENGTH = 500;
const POLL_MS = 2000;

/** Why a job without output has none. */
function noLog(job: Job) {
  if (job.erased) return "The log was erased.";
  switch (job.status) {
    case "created":
      return "Waiting for earlier stages.";
    case "pending":
    case "preparing":
    case "waiting_for_resource":
      return "Waiting for a runner.";
    case "manual":
      return "Starts when somebody runs it.";
    case "scheduled":
      return "Starts by itself after a delay.";
    case "skipped":
      return "This job was skipped.";
    case "running":
      return "Waiting for output…";
    default:
      return "This job has no log.";
  }
}

const started = (job: Job) =>
  job.status === "running" ||
  ["success", "failed", "canceled"].includes(job.status);

/** The end of a job's log, following it while the job runs. */
export function JobPreview({
  project,
  job,
}: {
  project: ProjectRef;
  job: Job;
}) {
  const kind = statusKind(job.status, { allowFailure: job.allow_failure });
  return (
    <>
      <div className="flex min-w-0 shrink-0 items-center gap-2 border-b border-line px-3 py-2">
        <StatusBadge kind={kind} />
        <span className="min-w-0 truncate font-medium">{job.name}</span>
        {!!job.duration && (
          <span className="shrink-0 text-muted tabular-nums">
            {formatDuration(job.duration)}
          </span>
        )}
        <Link
          href={jobLink(project, job.id)}
          className="ml-auto shrink-0 font-medium text-accent hover:underline"
        >
          Full log
        </Link>
      </div>
      {started(job) && !job.erased ? (
        <Tail project={project} job={job} />
      ) : (
        <p className="p-3 text-muted">{noLog(job)}</p>
      )}
    </>
  );
}

function Tail({ project, job }: { project: ProjectRef; job: Job }) {
  const trace = useTrace(project, job.id, Math.max(0, job.trace_size - TAIL));
  const running = isActive(job.status);
  const topics = running ? ["job:" + String(job.id)] : [];
  const { more } = trace;
  useLiveUpdates(topics, () => void more(), { catchUp: true });
  const poll = useLiveFallback(topics, running, POLL_MS);
  useEffect(() => {
    if (!poll) return;
    const timer = setInterval(() => void more(), poll);
    return () => {
      clearInterval(timer);
    };
  }, [poll, more]);
  const lines = trace.model.all.filter((line) => !line.empty).slice(-LINES);
  const view = useRef<HTMLDivElement>(null);
  const follow = useRef(true);
  useEffect(() => {
    if (follow.current && view.current)
      view.current.scrollTop = view.current.scrollHeight;
  }, [trace.version]);
  if (trace.error !== undefined)
    return <p className="p-3 text-muted">The log couldn’t be loaded.</p>;
  if (lines.length === 0)
    return trace.version === 0 && !trace.complete ? (
      <Loading variant="inline" label="Loading the log" className="p-3" />
    ) : (
      <p className="p-3 text-muted">{noLog(job)}</p>
    );
  return (
    <div
      ref={view}
      role="log"
      // Announcing every line of a preview would be noise.
      aria-live="off"
      aria-label={"End of the log of " + job.name}
      onScroll={(event) => {
        const box = event.currentTarget;
        follow.current =
          box.scrollHeight - box.scrollTop - box.clientHeight < 24;
      }}
      className="min-h-0 overflow-y-auto overscroll-contain bg-zinc-900 px-3 py-2 font-mono text-xs leading-5 text-zinc-100"
    >
      {lines.map((line) => (
        <div
          key={line.number}
          className="min-h-5 whitespace-pre-wrap wrap-anywhere"
        >
          <LogSegments segments={line.segments} term="" limit={LINE_LENGTH} />
        </div>
      ))}
    </div>
  );
}

/** The jobs of a pipeline by stage, with their status, live. */
export function PipelinePreview({
  project,
  id,
}: {
  project: ProjectRef;
  id: number;
}) {
  const pipeline = usePipeline(project, id);
  const jobs = usePipelineJobs(project, id);
  useLivePipelines(project, [id]);
  const kind =
    pipeline.data &&
    statusKind(pipeline.data.status, { warnings: pipeline.data.warnings });
  const columns = stageColumns(
    (jobs.data ?? []).filter((job) => !job.retried),
    pipeline.data?.stages,
  );
  return (
    <>
      <div className="flex min-w-0 shrink-0 items-center gap-2 border-b border-line px-3 py-2">
        {kind && <StatusBadge kind={kind} />}
        <Link
          href={pipelineLink(project, id)}
          className="truncate font-medium text-accent hover:underline"
        >
          Pipeline #{id}
        </Link>
        {!!pipeline.data?.duration && (
          <span className="ml-auto shrink-0 text-muted tabular-nums">
            {formatDuration(pipeline.data.duration)}
          </span>
        )}
      </div>
      {jobs.isPending ? (
        <Loading variant="inline" label="Loading jobs" className="p-3" />
      ) : jobs.isError ? (
        <p className="p-3 text-muted">The jobs couldn’t be loaded.</p>
      ) : jobs.data.length === 0 ? (
        <p className="p-3 text-muted">
          {pipeline.data?.yaml_errors
            ? "The pipeline configuration has errors."
            : "This pipeline has no jobs."}
        </p>
      ) : (
        <div className="grid min-h-0 gap-2 overflow-y-auto overscroll-contain p-2">
          {columns.map((column) => (
            <section key={column.name} aria-label={"Stage " + column.name}>
              <h3 className="px-2 pb-0.5 text-xs font-medium text-muted capitalize">
                {column.name}
              </h3>
              <ul>
                {column.jobs.map((job) => {
                  const status = statusKind(job.status, {
                    allowFailure: job.allow_failure,
                  });
                  return (
                    <li key={job.id}>
                      <Link
                        href={jobLink(project, job.id)}
                        className="flex min-h-8 min-w-0 items-center gap-2 rounded-lg px-2 hover:bg-zinc-100 dark:hover:bg-zinc-800"
                      >
                        <StatusIcon kind={status} />
                        <span className="truncate">{job.name}</span>
                        <span className="ml-auto shrink-0 text-xs text-muted">
                          {STATUSES[status].label}
                          {!!job.duration && (
                            <span className="tabular-nums">
                              {" · " + formatDuration(job.duration)}
                            </span>
                          )}
                        </span>
                      </Link>
                    </li>
                  );
                })}
              </ul>
            </section>
          ))}
        </div>
      )}
    </>
  );
}
