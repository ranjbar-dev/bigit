"use client";
import { useState } from "react";
import Link from "next/link";
import { useQuery } from "@tanstack/react-query";
import { ChevronDown, ChevronRight, FlaskConical } from "lucide-react";
import { Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import type { Project } from "@/features/issues/model";
import { api, ApiFailure, read, type Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import { ciKeys } from "./api";
import { jobLink, type Pipeline } from "./model";
import { StatusIcon } from "./status";

type TestCase = Models["TestCase"];

/** `null` when there are no test reports (404). */
async function optional<T>(request: Promise<T>): Promise<T | null> {
  try {
    return await request;
  } catch (error) {
    if (error instanceof ApiFailure && error.status === 404) return null;
    throw error;
  }
}

/** Seconds as GitLab shows test durations: `850ms`, `12.34s`, `3m 05s`. */
export function testDuration(seconds: number) {
  if (seconds < 1) return String(Math.round(seconds * 1000)) + "ms";
  if (seconds < 60) return seconds.toFixed(2).replace(/\.?0+$/, "") + "s";
  const minutes = Math.floor(seconds / 60);
  return (
    String(minutes) +
    "m " +
    String(Math.round(seconds % 60)).padStart(2, "0") +
    "s"
  );
}

/** "97.5%" (GitLab: success rate over all cases, skipped included). */
export function successRate(success: number, total: number) {
  if (!total) return "0%";
  const rate = Math.floor((success / total) * 1000) / 10;
  return String(rate) + "%";
}

export function usePipelineTestSummary(
  project: Project,
  pipeline: number,
  enabled = true,
) {
  return useQuery({
    queryKey: [...ciKeys.pipeline(project.id, pipeline), "tests", "summary"],
    enabled,
    queryFn: () =>
      optional(
        read(
          api.GET(
            "/api/v1/projects/{id}/pipelines/{pipeline_id}/test_report_summary",
            {
              params: {
                path: { id: String(project.id), pipeline_id: pipeline },
              },
            },
          ),
        ),
      ),
  });
}

function Totals({
  count,
  failed,
  error,
  skipped,
  success,
  time,
}: {
  count: number;
  failed: number;
  error: number;
  skipped: number;
  success: number;
  time: number;
}) {
  const items = [
    ["Tests", String(count)],
    ["Failures", String(failed)],
    ["Errors", String(error)],
    ["Skipped", String(skipped)],
    ["Success rate", successRate(success, count)],
    ["Duration", testDuration(time)],
  ];
  return (
    <dl className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-6">
      {items.map(([label, value]) => (
        <Panel key={label} className="grid gap-0.5 p-3 sm:p-3">
          <dt className="text-xs text-muted">{label}</dt>
          <dd className="text-lg font-semibold tabular-nums">{value}</dd>
        </Panel>
      ))}
    </dl>
  );
}

/** One failed or errored case; its output is text, expandable. */
function FailedCase({ project, item }: { project: Project; item: TestCase }) {
  const [open, setOpen] = useState(false);
  const output = item.system_output || item.message;
  return (
    <li className="grid gap-2 p-3">
      <div className="flex items-start gap-2">
        <StatusIcon
          kind="failed"
          label={item.status === "error" ? "Error" : "Failed"}
          className="mt-0.5"
        />
        <div className="grid min-w-0 flex-1 gap-0.5">
          <span className="font-medium wrap-anywhere">{item.name}</span>
          <span className="text-xs text-muted wrap-anywhere">
            {item.classname}
            {item.file ? " · " + item.file : ""} ·{" "}
            {testDuration(item.execution_time)} ·{" "}
            <Link
              href={jobLink(project, item.job_id)}
              className="text-accent hover:underline"
            >
              job #{item.job_id}
            </Link>
          </span>
        </div>
        {output && (
          <button
            type="button"
            aria-expanded={open}
            onClick={() => {
              setOpen(!open);
            }}
            className="flex shrink-0 items-center gap-1 text-sm text-accent hover:underline"
          >
            {open ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
            {open ? "Hide output" : "View output"}
          </button>
        )}
      </div>
      {open && output && (
        <pre className="max-h-96 overflow-auto rounded-lg bg-zinc-900 p-3 font-mono text-xs leading-5 whitespace-pre-wrap text-zinc-100 wrap-anywhere">
          {output}
        </pre>
      )}
    </li>
  );
}

/** `/-/pipelines/<id>/test_report` (GitLab: the pipeline's Tests tab). */
export function PipelineTests({
  project,
  pipeline,
}: {
  project: Project;
  pipeline: Pipeline;
}) {
  const report = useQuery({
    queryKey: [...ciKeys.pipeline(project.id, pipeline.id), "tests", "report"],
    queryFn: () =>
      optional(
        read(
          api.GET("/api/v1/projects/{id}/pipelines/{pipeline_id}/test_report", {
            params: {
              path: { id: String(project.id), pipeline_id: pipeline.id },
            },
          }),
        ),
      ),
  });
  if (report.isPending) return <Loading />;
  if (report.isError)
    return <Retry error={report.error} refetch={report.refetch} />;
  if (!report.data || !report.data.total_count)
    return (
      <Panel className="grid justify-items-center gap-2 py-10 text-center">
        <FlaskConical className="text-accent" size={32} aria-hidden />
        <h2 className="text-lg font-semibold">
          There are no test reports for this pipeline
        </h2>
        <p className="max-w-md text-muted">
          Jobs report test results with{" "}
          <code className="font-mono">artifacts:reports:junit</code>.
        </p>
      </Panel>
    );
  const data = report.data;
  const failures = data.test_suites.flatMap((suite) => suite.test_cases);
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-4">
      <Totals
        count={data.total_count}
        failed={data.failed_count}
        error={data.error_count}
        skipped={data.skipped_count}
        success={data.success_count}
        time={data.total_time}
      />
      <Panel className="relative overflow-x-auto p-0 sm:p-0">
        <table className="w-full min-w-[40rem] text-sm">
          <caption className="sr-only">Test suites</caption>
          <thead className="border-b border-line text-left text-xs text-muted">
            <tr>
              <th className="p-3 font-semibold">Job</th>
              <th className="p-3 font-semibold">Duration</th>
              <th className="p-3 font-semibold">Failed</th>
              <th className="p-3 font-semibold">Errors</th>
              <th className="p-3 font-semibold">Skipped</th>
              <th className="p-3 font-semibold">Passed</th>
              <th className="p-3 font-semibold">Total</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-line tabular-nums">
            {data.test_suites.map((suite) => (
              <tr key={suite.name}>
                <td className="p-3">
                  <span className="font-medium">{suite.name}</span>
                  {suite.suite_error && (
                    <span className="block text-xs text-red-700 dark:text-red-400">
                      {suite.suite_error}
                    </span>
                  )}
                </td>
                <td className="p-3">{testDuration(suite.total_time)}</td>
                <td
                  className={cn(
                    "p-3",
                    suite.failed_count > 0 &&
                      "font-semibold text-red-700 dark:text-red-400",
                  )}
                >
                  {suite.failed_count}
                </td>
                <td className="p-3">{suite.error_count}</td>
                <td className="p-3">{suite.skipped_count}</td>
                <td className="p-3">{suite.success_count}</td>
                <td className="p-3">{suite.total_count}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </Panel>
      {failures.length > 0 && (
        <Panel className="p-0 sm:p-0">
          <h2 className="border-b border-line p-3 font-semibold">
            Failed tests
          </h2>
          <ul className="divide-y divide-line" aria-label="Failed tests">
            {failures.map((item, index) => (
              <FailedCase key={index} project={project} item={item} />
            ))}
          </ul>
          {data.test_suites.some((suite) => suite.truncated) && (
            <p className="border-t border-line p-3 text-sm text-muted">
              Only the first failures of each suite are kept.
            </p>
          )}
        </Panel>
      )}
    </div>
  );
}

/** "Test summary: 2 failed, 40 total tests" with the new failures (merge widget). */
export function MrTestSummary({
  project,
  mr,
}: {
  project: Project;
  mr: Pick<Models["MergeRequest"], "iid" | "sha">;
}) {
  const [open, setOpen] = useState(false);
  const report = useQuery({
    queryKey: ["ci", project.id, "merge_request", mr.iid, "tests", mr.sha],
    queryFn: () =>
      optional(
        read(
          api.GET(
            "/api/v1/projects/{id}/merge_requests/{iid}/test_report_summary",
            { params: { path: { id: String(project.id), iid: mr.iid } } },
          ),
        ),
      ),
  });
  const data = report.data;
  if (!data || data.status !== "parsed" || !data.total.count) return null;
  const failed = data.total.failed + data.total.error;
  const parts = [
    data.new_failures_count
      ? String(data.new_failures_count) + " new failed"
      : "",
    data.existing_failures_count
      ? String(data.existing_failures_count) + " existing failed"
      : "",
    data.resolved_failures_count
      ? String(data.resolved_failures_count) + " fixed"
      : "",
  ].filter(Boolean);
  return (
    <div
      role="group"
      aria-label="Test summary"
      className="grid gap-2 border-t border-line p-4"
    >
      <div className="flex flex-wrap items-center gap-3">
        <StatusIcon
          kind={failed ? "failed" : "success"}
          label={failed ? "Failed" : "Passed"}
          size={20}
        />
        <p className="min-w-0 flex-1">
          <span className="font-medium">Test summary:</span>{" "}
          {failed
            ? (parts.length ? parts.join(", ") : String(failed) + " failed") +
              ", "
            : "no failed tests, "}
          {String(data.total.count)} total tests
        </p>
        {data.new_failures.length > 0 && (
          <button
            type="button"
            aria-expanded={open}
            onClick={() => {
              setOpen(!open);
            }}
            className="flex items-center gap-1 text-sm text-accent hover:underline"
          >
            {open ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
            {open ? "Hide new failures" : "Show new failures"}
          </button>
        )}
      </div>
      {open && (
        <ul
          className="divide-y divide-line rounded-lg border border-line"
          aria-label="New failures"
        >
          {data.new_failures.map((item, index) => (
            <FailedCase key={index} project={project} item={item} />
          ))}
        </ul>
      )}
    </div>
  );
}
