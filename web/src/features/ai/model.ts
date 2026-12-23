import { z } from "zod";
import type { Models } from "@/lib/api/client";
import { projectLink } from "@/features/issues/model";
import { formatDuration, type StatusKind } from "@/features/ci/model";

export type AiTask = Models["AiTask"];
export type AiSettings = Models["AiSettings"];
export type ProjectAiSettings = Models["ProjectAiSettings"];
export type CreateAiTask = Models["CreateAiTask"];

/** The bot's username. It is reserved and cannot be renamed (docs/AI_AGENTS.md §4.1). */
export const BOT_USERNAME = "bigit-bot";
export const isBot = (user: { username: string } | null | undefined) =>
  user?.username === BOT_USERNAME;

/** Task kinds (docs/AI_AGENTS.md §1), in the order the settings list them. */
export const AI_KINDS = [
  "mr_review",
  "mention_answer",
  "implement_issue",
  "fix_pipeline",
  "mr_description",
  "release_notes",
  "triage",
  "ci_convert",
  "cve_fix",
  "chat",
] as const;
export type AiKind = (typeof AI_KINDS)[number];

export const KIND_LABELS: Record<AiKind, string> = {
  mr_review: "Merge request review",
  mention_answer: "Answer to a mention",
  implement_issue: "Implement issue",
  fix_pipeline: "Fix failed job",
  mr_description: "Merge request description",
  release_notes: "Release notes",
  triage: "Issue triage",
  ci_convert: "CI configuration conversion",
  cve_fix: "Vulnerability fix",
  chat: "AI chat (commits to the default branch)",
};
export const kindLabel = (kind: string) =>
  (KIND_LABELS as Record<string, string>)[kind] ?? kind.replaceAll("_", " ");

export const TRIGGER_LABELS: Record<string, string> = {
  api: "button",
  mention: "@bigit-bot mention",
  auto: "automatic review",
};
export const triggerLabel = (trigger: string) =>
  TRIGGER_LABELS[trigger] ?? trigger;

export const BACKEND_LABELS: Record<string, string> = {
  claude: "Claude Code",
  codex: "Codex",
};
export const backendLabel = (backend: string) =>
  BACKEND_LABELS[backend] ?? backend;

// --- Statuses ------------------------------------------------------------------

export const AI_STATUSES = [
  "queued",
  "running",
  "succeeded",
  "failed",
  "canceled",
] as const;
export type AiStatus = (typeof AI_STATUSES)[number];

/**
 * How a task status is shown: the CI status icon and tone it reuses, and its
 * own label (always shown as text next to the icon, never colour alone).
 */
export const STATUS_INFO: Record<
  AiStatus,
  { label: string; kind: StatusKind }
> = {
  queued: { label: "Queued", kind: "pending" },
  running: { label: "Running", kind: "running" },
  succeeded: { label: "Succeeded", kind: "success" },
  failed: { label: "Failed", kind: "failed" },
  canceled: { label: "Canceled", kind: "canceled" },
};
/** Unknown values (a newer server) show as queued. */
export function aiStatus(status: string) {
  return (AI_STATUSES as readonly string[]).includes(status)
    ? STATUS_INFO[status as AiStatus]
    : { label: status || "Unknown", kind: "created" as StatusKind };
}
export const isActiveTask = (task: Pick<AiTask, "status">) =>
  task.status === "queued" || task.status === "running";

// --- Permissions -------------------------------------------------------------------

/** GitLab access levels used by the AI API (docs/API.md, AI assist). */
const REPORTER = 20;
const DEVELOPER = 30;
const MAINTAINER = 40;

type ProjectAccess = { access_level: number; archived: boolean };

/**
 * Whether the viewer can start a task of `kind` here: AI is available (instance
 * and project switched on, not paused), the kind is allowed in the project, the
 * viewer is a Developer or above and the project is not archived.
 */
export function canStart(
  settings: Pick<ProjectAiSettings, "available" | "kinds"> | undefined,
  project: ProjectAccess,
  kind: AiKind,
) {
  return (
    !!settings &&
    settings.available &&
    settings.kinds.includes(kind) &&
    project.access_level >= DEVELOPER &&
    !project.archived
  );
}

export function taskPermissions(
  project: ProjectAccess,
  me: number | undefined,
  task: Pick<AiTask, "status" | "requested_by">,
) {
  const active = isActiveTask(task);
  return {
    cancel:
      active &&
      (project.access_level >= DEVELOPER || task.requested_by.id === me),
    retry: !active && project.access_level >= DEVELOPER && !project.archived,
  };
}

export const canReadAi = (project: ProjectAccess) =>
  project.access_level >= REPORTER;
export const canConfigureAi = (project: ProjectAccess) =>
  project.access_level >= MAINTAINER && !project.archived;

// --- Routes and links ----------------------------------------------------------------

const ID = /^[1-9]\d{0,17}$/;

/** AI pages under `/-/`: `ai/chat[/<id>]`, `ai/tasks[/<id>]` and `settings/ai`. */
export function aiRoute(route: string[]) {
  const [view, argument, id] = route;
  if (view === "settings") return route.length === 2 && argument === "ai";
  if (view !== "ai" || (argument !== "tasks" && argument !== "chat"))
    return false;
  return route.length === 2 || (route.length === 3 && ID.test(id));
}

export const tasksLink = (project: { full_path: string }, status?: string) =>
  projectLink(project, "ai", "tasks") +
  (status ? "?status=" + encodeURIComponent(status) : "");
export const taskLink = (project: { full_path: string }, id: number) =>
  projectLink(project, "ai", "tasks", String(id));
export const aiSettingsLink = (project: { full_path: string }) =>
  projectLink(project, "settings", "ai");

/** What a task works on: a label and, where BGit has a page for it, a link. */
export function taskTarget(
  project: { full_path: string },
  task: Pick<AiTask, "target_type" | "target_id">,
): { label: string; href?: string } {
  const id = task.target_id;
  switch (task.target_type) {
    case "merge_request":
      return id
        ? {
            label: "!" + String(id),
            href: projectLink(project, "merge_requests", String(id)),
          }
        : { label: "Merge request" };
    case "issue":
      return id
        ? {
            label: "#" + String(id),
            href: projectLink(project, "issues", String(id)),
          }
        : { label: "Issue" };
    case "ci_job":
      return id
        ? {
            label: "Job #" + String(id),
            href: projectLink(project, "jobs", String(id)),
          }
        : { label: "Job" };
    case "image_scan":
      return { label: id ? "Image scan #" + String(id) : "Image scan" };
    case "project":
      return { label: "Project" };
    default:
      return { label: task.target_type };
  }
}

/** A result link (a comment, the draft merge request or the pushed branch). */
export function resultLink(
  project: { full_path: string },
  task: Pick<AiTask, "target_type" | "target_id">,
  link: Models["AiTaskLink"],
): { label: string; href: string } | undefined {
  switch (link.type) {
    case "note": {
      const target = taskTarget(project, task);
      if (!target.href || !link.id) return undefined;
      return {
        label: "Comment on " + target.label,
        href: target.href + "#note_" + String(link.id),
      };
    }
    case "merge_request":
      return link.iid
        ? {
            label: "Merge request !" + String(link.iid),
            href: projectLink(project, "merge_requests", String(link.iid)),
          }
        : undefined;
    case "issue":
      return link.iid
        ? {
            label: "Issue #" + String(link.iid),
            href: projectLink(project, "issues", String(link.iid)),
          }
        : undefined;
    case "branch":
      return link.name
        ? {
            label: "Branch " + link.name,
            href: projectLink(project, "tree", ...link.name.split("/")),
          }
        : undefined;
    default:
      return undefined;
  }
}

/** Links shown for a task, without duplicates (a review posts one link per comment). */
export function resultLinks(
  project: { full_path: string },
  task: Pick<AiTask, "target_type" | "target_id" | "links">,
) {
  const seen = new Set<string>();
  const out: { label: string; href: string }[] = [];
  let comments = 0;
  for (const item of task.links) {
    if (item.type === "note") comments += 1;
    const found = resultLink(project, task, item);
    if (!found || seen.has(found.href)) continue;
    seen.add(found.href);
    out.push(found);
  }
  // Several comments on one target: number them so the links differ.
  const count = new Map<string, number>();
  for (const { label } of out) count.set(label, (count.get(label) ?? 0) + 1);
  const index = new Map<string, number>();
  const labelled = out.map((link) => {
    if ((count.get(link.label) ?? 0) < 2) return link;
    const n = (index.get(link.label) ?? 0) + 1;
    index.set(link.label, n);
    return { ...link, label: link.label + " (" + String(n) + ")" };
  });
  return { links: labelled, comments };
}

// --- Usage ---------------------------------------------------------------------------

export function taskDuration(
  task: Pick<AiTask, "duration_ms" | "started_at" | "finished_at">,
) {
  if (task.duration_ms != null) return formatDuration(task.duration_ms / 1000);
  if (task.started_at && task.finished_at)
    return formatDuration(
      (Date.parse(task.finished_at) - Date.parse(task.started_at)) / 1000,
    );
  return "";
}

/** `$0.0123`: small amounts keep four decimals. */
export function formatCost(cost: number | null | undefined) {
  if (cost == null || !Number.isFinite(cost)) return "";
  return new Intl.NumberFormat("en-US", {
    style: "currency",
    currency: "USD",
    minimumFractionDigits: cost < 1 ? 4 : 2,
    maximumFractionDigits: cost < 1 ? 4 : 2,
  }).format(cost);
}

// --- Results (validated output per kind, docs/AI_AGENTS.md §2.1) -----------------------

const text = z.string().max(300_000);
export const RESULTS = {
  mr_review: z.object({
    summary: text,
    // Whether comments were left out (not on a line of the latest diff).
    dropped_comments: z.boolean().optional(),
  }),
  mention_answer: z.object({ answer: text }),
  implement_issue: z.object({
    title: text,
    commit_message: text.optional(),
    branch: z.string().optional(),
    sha: z.string().optional(),
  }),
  fix_pipeline: z.object({
    title: text,
    commit_message: text.optional(),
    branch: z.string().optional(),
    sha: z.string().optional(),
  }),
  cve_fix: z.object({
    title: text,
    commit_message: text.optional(),
    branch: z.string().optional(),
    sha: z.string().optional(),
  }),
  chat: z.object({
    reply: text,
    commit_title: text.optional(),
    sha: z.string().optional(),
  }),
  mr_description: z.object({
    title: text,
    description: text,
    applied: z.boolean().optional(),
  }),
  release_notes: z.object({ notes: text }),
  triage: z.object({
    labels: z.array(z.string()),
    duplicates: z.array(
      z.object({ iid: z.number().int().positive(), reason: text }),
    ),
    summary: text,
  }),
  ci_convert: z.object({
    yaml: text,
    notes: text,
    lint: z
      .object({ valid: z.boolean(), errors: z.array(z.string()) })
      .optional(),
  }),
} satisfies Record<AiKind, z.ZodType>;
export type AiResult<K extends AiKind> = z.infer<(typeof RESULTS)[K]>;

/** The task's result for `kind`, or `undefined` when missing or malformed. */
export function parseResult<K extends AiKind>(
  kind: K,
  result: unknown,
): AiResult<K> | undefined {
  const parsed = RESULTS[kind].safeParse(result);
  return parsed.success ? (parsed.data as AiResult<K>) : undefined;
}

/** Kinds whose result comes back to a form instead of being posted. */
export type GenerateKind =
  "mr_description" | "release_notes" | "ci_convert" | "triage";

/**
 * What to do with a generated title and description for a form: apply it
 * straight away when the user has not typed anything, otherwise ask first.
 */
export function applyDecision(current: {
  title?: string;
  description?: string;
  pristine: { title?: string; description?: string };
}): "apply" | "confirm" {
  const changed = (value: string | undefined, original: string | undefined) =>
    (value ?? "").trim() !== "" && (value ?? "") !== (original ?? "");
  return changed(current.title, current.pristine.title) ||
    changed(current.description, current.pristine.description)
    ? "confirm"
    : "apply";
}

const DRAFT_PREFIX = /^\s*(\[draft\]|\(draft\)|draft:)/i;

/**
 * A generated merge request title keeps the draft state of the merge request
 * (the server reads `Draft:`, `[Draft]` and `(Draft)` prefixes), so applying a
 * suggestion never marks a draft as ready by accident.
 */
export function keepDraft(title: string, draft: boolean) {
  const bare = title.replace(DRAFT_PREFIX, "").trimStart();
  return draft ? "Draft: " + bare : bare;
}
