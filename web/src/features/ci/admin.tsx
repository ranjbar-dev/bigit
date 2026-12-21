"use client";

import Link from "next/link";
import { useState } from "react";
import { GitCommitHorizontal, Timer } from "lucide-react";
import { Select } from "@/components/ui/input";
import { Loading } from "@/components/ui/spinner";
import { TimeAgo } from "@/features/issues/components";
import { Panel, Retry } from "@/features/shared/form";
import { LoadMore, usePages } from "@/features/shared/pages";
import { api, type Models } from "@/lib/api/client";
import {
  FILTER_STATUSES,
  formatDuration,
  jobLink,
  pipelineLink,
  sourceLabel,
  STATUSES,
  statusKind,
} from "./model";
import { StatusBadge } from "./status";

type Run = Models["AdminCiPipeline"] | Models["AdminCiJob"];
const columns =
  "gap-3 px-4 lg:grid-cols-[7rem_minmax(0,1.4fr)_minmax(0,1fr)_minmax(0,1fr)_9rem] lg:items-center";

function RunRow({ run }: { run: Run }) {
  const project = { full_path: run.project_path };
  const job = "pipeline_id" in run ? run : undefined;
  const pipelineId = job?.pipeline_id ?? run.id;
  const kind = statusKind(run.status, {
    warnings: "warnings" in run && run.warnings,
    allowFailure: job?.allow_failure,
  });
  const pipeline = run.can_read ? (
    <Link
      className="text-accent hover:underline"
      href={pipelineLink(project, pipelineId)}
    >
      #{pipelineId}
    </Link>
  ) : (
    <>#{pipelineId}</>
  );
  return (
    <li className={columns + " grid py-4 wrap-anywhere"}>
      <StatusBadge kind={kind} className="w-fit" />
      <div className="grid min-w-0 gap-1">
        <strong>{run.project_path}</strong>
        <div className="flex flex-wrap items-center gap-x-2 text-xs text-muted">
          <span className="font-mono">{run.ref}</span>
          <span className="inline-flex items-center gap-1 font-mono">
            <GitCommitHorizontal size={14} aria-label="Commit" />
            {run.sha.slice(0, 8)}
          </span>
        </div>
      </div>
      {job ? (
        <>
          <div className="grid gap-1">
            <strong>
              {job.can_read ? (
                <Link
                  href={jobLink(project, job.id)}
                  className="text-accent hover:underline"
                >
                  {job.name} #{job.id}
                </Link>
              ) : (
                <>
                  {job.name} #{job.id}
                </>
              )}
            </strong>
            <span className="text-xs text-muted">
              {job.stage} · Pipeline {pipeline}
            </span>
          </div>
          <div>
            <span className="text-muted lg:hidden">Runner </span>
            {job.runner_id ? (
              <>
                #{job.runner_id} {job.runner_description}
              </>
            ) : (
              "Unassigned"
            )}
          </div>
        </>
      ) : (
        <>
          <strong>
            <span className="lg:hidden">Pipeline </span>
            {pipeline}
          </strong>
          <span>
            <span className="text-muted lg:hidden">Source </span>
            {"source" in run && sourceLabel(run.source)}
          </span>
        </>
      )}
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted lg:grid">
        <span>
          <span className="lg:hidden">Created </span>
          <TimeAgo value={run.created_at} />
        </span>
        {run.duration != null && (
          <span className="inline-flex items-center gap-1 tabular-nums">
            <Timer size={13} aria-label="Duration" />
            {formatDuration(run.duration)}
          </span>
        )}
      </div>
    </li>
  );
}

export function AdminCiList({ kind }: { kind: "pipelines" | "jobs" }) {
  const [status, setStatus] = useState("");
  const jobs = kind === "jobs";
  const list = usePages<Run>(
    ["admin", "ci", kind, status],
    (page) => {
      const params = { query: { ...page, status: status || undefined } };
      return jobs
        ? api.GET("/api/v1/admin/ci/jobs", { params })
        : api.GET("/api/v1/admin/ci/pipelines", { params });
    },
    { scope: 3, refetchInterval: 10_000 },
  );
  return (
    <div className="grid min-w-0 gap-4 justify-items-start">
      <div className="flex w-full flex-wrap items-center justify-between gap-3">
        <span className="text-sm text-muted">All projects · Newest first</span>
        <Select
          aria-label="Filter by status"
          className="w-auto"
          value={status}
          onChange={(event) => {
            setStatus(event.target.value);
          }}
        >
          <option value="">All statuses</option>
          {FILTER_STATUSES.map((value) => (
            <option key={value} value={value}>
              {STATUSES[value].label}
            </option>
          ))}
        </Select>
      </div>
      {list.isError ? (
        <Retry error={list.error} refetch={list.refetch} />
      ) : list.isPending ? (
        <Loading variant="page" />
      ) : list.items.length ? (
        <Panel className="w-full p-0 sm:p-0">
          <div
            aria-hidden
            className={
              columns +
              " hidden border-b border-line py-2 text-xs font-semibold text-muted lg:grid"
            }
          >
            <span>Status</span>
            <span>Project / Ref</span>
            <span>{jobs ? "Job / Pipeline" : "Pipeline"}</span>
            <span>{jobs ? "Runner" : "Source"}</span>
            <span>Created / Duration</span>
          </div>
          <ul
            aria-label={jobs ? "Jobs" : "Pipelines"}
            aria-busy={list.isPlaceholderData}
            className="divide-y divide-line text-sm"
          >
            {list.items.map((run) => (
              <RunRow key={run.id} run={run} />
            ))}
          </ul>
        </Panel>
      ) : (
        <Panel className="w-full text-center text-muted">
          No {kind} {status ? "match this status." : "yet."}
        </Panel>
      )}
      <LoadMore list={list} />
    </div>
  );
}
