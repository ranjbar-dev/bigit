import type { Models } from "@/lib/api/client";
import { projectLink } from "@/features/issues/model";

export type Pipeline = Models["Pipeline"];
export type Job = Models["Job"];
export type Stage = Models["Stage"];
export type Runner = Models["Runner"];
export type CiVariable = Models["CiVariable"];
export type Schedule = Models["PipelineSchedule"];

/** GitLab access levels. */
export const REPORTER = 20;
export const DEVELOPER = 30;
export const MAINTAINER = 40;
export const OWNER = 50;

const ID = /^[1-9]\d{0,17}$/;
const id = (value: string | undefined) => value !== undefined && ID.test(value);
const safe = (parts: string[]) =>
  parts.every(
    (part) =>
      part.length > 0 &&
      part !== "." &&
      part !== ".." &&
      !/[\p{Cc}\\]/u.test(part),
  );

/**
 * CI/CD pages under `/-/` (GitLab's URLs):
 * `pipelines[/new|/<id>[/builds|/failures|/test_report]]`, `jobs/<id>[/raw]`,
 * `jobs/<id>/artifacts/browse[/<path>]`, `pipeline_schedules[/new|/<id>/edit]`,
 * `ci/editor`, `ci/lint`, `settings/ci_cd`. Groups have `settings/ci_cd` only.
 */
export function ciRoute(route: string[], group = false) {
  const [view, argument, action, ...rest] = route;
  if (view === "settings") return route.length === 2 && argument === "ci_cd";
  if (group) return false;
  switch (view) {
    case "pipelines":
      return (
        route.length === 1 ||
        (route.length === 2 && (argument === "new" || id(argument))) ||
        (route.length === 3 &&
          id(argument) &&
          (action === "builds" ||
            action === "failures" ||
            action === "test_report"))
      );
    case "jobs":
      if (!id(argument)) return false;
      if (route.length === 2) return true;
      if (route.length === 3) return action === "raw";
      return (
        action === "artifacts" && rest[0] === "browse" && safe(rest.slice(1))
      );
    case "pipeline_schedules":
      return (
        route.length === 1 ||
        (route.length === 2 && argument === "new") ||
        (route.length === 3 && id(argument) && action === "edit")
      );
    case "ci":
      return (
        route.length === 2 && (argument === "editor" || argument === "lint")
      );
    default:
      return false;
  }
}

export const pipelineLink = (
  project: { full_path: string },
  pipeline: number,
  tab?: "builds" | "failures" | "test_report",
) =>
  tab
    ? projectLink(project, "pipelines", String(pipeline), tab)
    : projectLink(project, "pipelines", String(pipeline));
export const jobLink = (project: { full_path: string }, job: number) =>
  projectLink(project, "jobs", String(job));
export const artifactsLink = (
  project: { full_path: string },
  job: number,
  path = "",
) =>
  projectLink(
    project,
    "jobs",
    String(job),
    "artifacts",
    "browse",
    ...path.split("/").filter(Boolean),
  );

// --- Statuses ------------------------------------------------------------------

export type StatusKind =
  | "success"
  | "warning"
  | "failed"
  | "running"
  | "pending"
  | "created"
  | "canceled"
  | "skipped"
  | "manual"
  | "scheduled";

/** Every status the server reports (CI_SPEC §4), plus GitLab's "passed with warnings". */
export const STATUSES: Record<StatusKind, { label: string; tone: string }> = {
  success: { label: "Passed", tone: "success" },
  warning: { label: "Warning", tone: "warning" },
  failed: { label: "Failed", tone: "failed" },
  running: { label: "Running", tone: "running" },
  pending: { label: "Pending", tone: "pending" },
  created: { label: "Created", tone: "neutral" },
  canceled: { label: "Canceled", tone: "neutral" },
  skipped: { label: "Skipped", tone: "neutral" },
  manual: { label: "Manual", tone: "neutral" },
  scheduled: { label: "Delayed", tone: "pending" },
};

/**
 * The status to show: a passed pipeline with allowed failures and a failed
 * job that is allowed to fail show as "warning" (GitLab's "passed with
 * warnings"). Unknown values (a newer server) show as "created".
 */
export function statusKind(
  status: string,
  options: { warnings?: boolean; allowFailure?: boolean } = {},
): StatusKind {
  if (status === "success" && options.warnings) return "warning";
  if (status === "failed" && options.allowFailure) return "warning";
  if (
    status === "waiting_for_resource" ||
    status === "preparing" ||
    status === "waiting_for_callback"
  )
    return "pending";
  return status in STATUSES ? (status as StatusKind) : "created";
}

export function isActive(status: string) {
  return [
    "created",
    "pending",
    "running",
    "scheduled",
    "preparing",
    "waiting_for_resource",
  ].includes(status);
}
export const isFinished = (status: string) =>
  ["success", "failed", "canceled", "skipped"].includes(status);

export const SOURCES: Record<string, string> = {
  push: "push",
  merge_request_event: "merge request",
  web: "web",
  schedule: "schedule",
  api: "API",
  trigger: "trigger",
  ai: "AI",
};
export const sourceLabel = (source: string) => SOURCES[source] ?? source;

export const FAILURE_REASONS: Record<string, string> = {
  script_failure: "script failure",
  stuck_or_timeout_failure: "stuck or timeout failure",
  runner_system_failure: "runner system failure",
  unknown_failure: "unknown failure",
  api_failure: "API failure",
  missing_dependency_failure: "missing dependency failure",
  job_execution_timeout: "job execution timeout",
};
export const failureReason = (reason: string) =>
  FAILURE_REASONS[reason] ?? reason.replaceAll("_", " ");

/** `01:02:03` or `02:03`, GitLab's duration format. */
export function formatDuration(seconds: number | null | undefined) {
  if (seconds === null || seconds === undefined || !Number.isFinite(seconds))
    return "";
  const total = Math.max(0, Math.round(seconds));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const two = (n: number) => String(n).padStart(2, "0");
  return h ? two(h) + ":" + two(m) + ":" + two(s) : two(m) + ":" + two(s);
}

/** The run time of a job: finished, or so far for a running job. */
export function jobDuration(
  job: Pick<Job, "duration" | "started_at" | "finished_at">,
  now = Date.now(),
) {
  if (job.duration !== null && job.duration !== undefined) return job.duration;
  if (!job.started_at) return undefined;
  const end = job.finished_at ? Date.parse(job.finished_at) : now;
  return (end - Date.parse(job.started_at)) / 1000;
}

export function formatBytes(size: number) {
  if (size < 1024) return String(size) + " B";
  const units = ["KiB", "MiB", "GiB"];
  let value = size / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return value.toFixed(value < 10 ? 1 : 0) + " " + units[unit];
}

// --- Permissions -----------------------------------------------------------------

/** Who may do what (docs/API.md, CI/CD). Protected refs are checked by the server. */
export function ciPermissions(
  project: Pick<Models["Project"], "access_level" | "archived">,
) {
  const level = project.access_level;
  const writable = !project.archived;
  return {
    read: level >= REPORTER,
    run: writable && level >= DEVELOPER,
    erase: writable && level >= MAINTAINER,
    settings: level >= MAINTAINER,
    remove: writable && level >= OWNER,
  };
}

// --- Pipeline list filters ----------------------------------------------------------

export type PipelineFilters = {
  status?: string;
  ref?: string;
  source?: string;
  username?: string;
};

export const FILTER_STATUSES = [
  "created",
  "pending",
  "running",
  "success",
  "failed",
  "canceled",
  "skipped",
  "manual",
  "scheduled",
] as const;

export function parsePipelineFilters(params: URLSearchParams): PipelineFilters {
  const status = params.get("status") ?? undefined;
  const source = params.get("source") ?? undefined;
  const ref = params.get("ref")?.trim() || undefined;
  const username =
    params.get("username")?.trim().replace(/^@/, "") || undefined;
  return {
    status:
      status && (FILTER_STATUSES as readonly string[]).includes(status)
        ? status
        : undefined,
    source: source && source in SOURCES ? source : undefined,
    ref,
    username,
  };
}

export function pipelineFilterSearch(filters: PipelineFilters) {
  const params = new URLSearchParams();
  for (const key of ["status", "ref", "source", "username"] as const) {
    const value = filters[key];
    if (value) params.set(key, value);
  }
  const text = params.toString();
  return text ? "?" + text : "";
}

// --- Variables -------------------------------------------------------------------------

/** `[A-Za-z0-9_]{1,255}` (docs/API.md, Variables). */
export const VARIABLE_KEY = /^[A-Za-z0-9_]{1,255}$/;

/**
 * The server's masked-value rule (`bigit_ci::vars::validate_masked_value`):
 * at least 8 characters, no whitespace and, unless the value is raw (not
 * expanded), only letters, digits and `_ + = / @ : . ~ -`.
 */
export function maskableProblem(value: string, raw: boolean) {
  if (Array.from(value).length < 8)
    return "Masked values must be at least 8 characters long.";
  if (/\s/u.test(value))
    return "Masked values must be a single line without spaces.";
  if (!raw && !/^[A-Za-z0-9_+=/@:.~-]+$/.test(value))
    return "Masked values can contain only letters, digits and @ : . ~ - _ + = / (or select “Expand variable reference” off).";
  return undefined;
}
