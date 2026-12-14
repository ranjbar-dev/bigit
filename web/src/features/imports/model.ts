import { z } from "zod";
import type { Models } from "@/lib/api/client";
import { remoteUrlProblem } from "@/features/mirrors/model";

export type ImportStatus = Models["ImportStatus"];

export const isSettled = (status: Pick<ImportStatus, "import_status">) =>
  status.import_status === "finished" || status.import_status === "failed";

/** How often the status panel asks again (ms), or false once it settled. */
export const pollInterval = (status?: Pick<ImportStatus, "import_status">) =>
  !status || !isSettled(status) ? 3000 : false;

export const STAGES: Record<string, string> = {
  repository: "Repository",
  labels: "Labels",
  milestones: "Milestones",
  issues: "Issues",
  merge_requests: "Merge requests",
  done: "Done",
};

export const STATUS_TEXT: Record<string, string> = {
  scheduled: "Scheduled",
  started: "Importing",
  finished: "Finished",
  failed: "Failed",
};

/** The stats object as label/number pairs (`skipped_*` kept apart). */
export function statRows(stats: object) {
  const rows: { key: string; label: string; count: number; skipped: number }[] =
    [];
  const values = stats as Record<string, unknown>;
  for (const [key, value] of Object.entries(values)) {
    if (key.startsWith("skipped_") || typeof value !== "number") continue;
    const skipped = values["skipped_" + key];
    rows.push({
      key,
      label: STAGES[key] ?? key.replace(/_/g, " "),
      count: value,
      skipped: typeof skipped === "number" ? skipped : 0,
    });
  }
  return rows;
}

const path = z
  .string()
  .trim()
  .regex(
    /^[a-z0-9][a-z0-9_-]{0,62}$/,
    "Use a lowercase path starting with a letter or number, followed by lowercase letters, numbers, underscores or hyphens.",
  );

const remote = z.string().superRefine((value, context) => {
  const problem = remoteUrlProblem(value);
  if (problem) context.addIssue({ code: "custom", message: problem });
});

/** The import form: repository by URL, or a project from a GitLab instance. */
export const importSchema = z.discriminatedUnion("source", [
  z.object({
    source: z.literal("url"),
    url: remote,
    username: z.string().trim().max(255).default(""),
    password: z.string().max(1024).default(""),
    name: z.string().trim().min(1, "Enter the project name.").max(128),
    namespace_id: z.coerce.number().int().positive("Choose a group."),
    path,
    visibility: z.enum(["private", "internal"]),
  }),
  z.object({
    source: z.literal("gitlab"),
    url: remote,
    password: z.string().min(1, "Enter a personal access token."),
    source_project: z
      .string()
      .trim()
      .min(1, "Enter the GitLab project path or ID.")
      .max(512),
    name: z.string().trim().min(1, "Enter the project name.").max(128),
    namespace_id: z.coerce.number().int().positive("Choose a group."),
    path,
    visibility: z.enum(["private", "internal"]),
  }),
]);

/** The request body; credentials go only when typed (they're write-only). */
export function importBody(
  fields: Record<string, unknown>,
): { body: Models["ImportProject"] } | { problem: string } {
  const parsed = importSchema.safeParse(fields);
  if (!parsed.success)
    return {
      problem: parsed.error.issues[0]?.message ?? "Check your entries.",
    };
  const form = parsed.data;
  const base = {
    source: form.source,
    url: form.url.trim(),
    name: form.name,
    namespace_id: form.namespace_id,
    path: form.path,
    visibility: form.visibility,
  };
  if (form.source === "gitlab")
    return {
      body: {
        ...base,
        source_project: form.source_project,
        password: form.password,
      },
    };
  return {
    body: {
      ...base,
      username: form.username || undefined,
      password: form.password || undefined,
    },
  };
}
