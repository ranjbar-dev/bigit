import type { Models } from "@/lib/api/client";
import { projectLink } from "@/features/issues/model";
import type { LogLine } from "@/features/ci/log";
import { isActive } from "@/features/ci/model";
import { isActiveTask } from "./model";

export type Chat = Models["AiChat"];
export type ChatDetail = Models["AiChatDetail"];
export type ChatTurn = Models["AiChatTurn"];
export type ChatJob = Models["AiChatJob"];
export type ChatPipeline = Models["AiChatPipeline"];
export type ChatOptions = Models["AiChatOptions"];
export type PlanWindow = Models["AiPlanWindow"];
export type OutgoingMessage = Models["SendAiChatMessage"] & {
  attachments: string[];
};

/** The server's limit for one message, in UTF-8 bytes. */
export const MAX_MESSAGE = 16_000;
/** Files on one message, and the size of each (the upload limit). */
export const MAX_FILES = 10;
/** Pasted text longer than this becomes an attached file. */
export const LONG_PASTE = 6_000;
/** Automatic repairs in a row (docs/AI_AGENTS.md §6). */
export const MAX_FIXES = 3;

export const chatLink = (project: { full_path: string }, id?: number) =>
  id === undefined
    ? projectLink(project, "ai", "chat")
    : projectLink(project, "ai", "chat", String(id));

export const messageTooLong = (text: string) =>
  new TextEncoder().encode(text.trim()).length > MAX_MESSAGE;

/** The chat a path of the chat pages shows (`undefined`: a new one). */
export function chatFromPath(pathname: string) {
  const found = /\/-\/ai\/chat\/(\d+)$/.exec(pathname);
  return found ? Number(found[1]) : undefined;
}

/** Deploy jobs that succeeded in the chat: a new one means the site changed. */
export const deployedJobs = (turns: readonly ChatTurn[]) =>
  turns.flatMap((turn) =>
    (turn.pipeline?.jobs ?? [])
      .filter((job) => job.deploys && job.status === "success")
      .map((job) => job.id),
  );

/** The turn the agent works on now, if any (always the newest). */
export function activeTurn(detail: Pick<ChatDetail, "turns">) {
  const last = detail.turns.at(-1);
  return last && isActiveTask(last.task) ? last : undefined;
}

/** Whether something shown here is still going to change by itself. */
export const chatWorking = (detail: Pick<ChatDetail, "turns">) =>
  !!activeTurn(detail) ||
  detail.turns.some((turn) => turn.pipeline && isActive(turn.pipeline.status));

/** The live topics of a chat: its agent job, new pipelines, and its newest pipelines. */
export function chatTopics(project: number, detail: Pick<ChatDetail, "turns">) {
  const job = activeTurn(detail)?.task.job_id;
  const pipelines = detail.turns
    .flatMap((turn) => (turn.pipeline ? [turn.pipeline.id] : []))
    .slice(-5);
  return [
    "project:" + String(project) + ":pipelines",
    ...(job ? ["job:" + String(job)] : []),
    ...pipelines.map((id) => "pipeline:" + String(id)),
  ];
}

/** The newest context size the running agent reported (`◔ <tokens>` lines). */
export function liveContext(lines: readonly Pick<LogLine, "text">[]) {
  for (let i = lines.length - 1; i >= 0; i -= 1) {
    const found = /^◔ (\d{1,9})$/.exec(lines[i].text);
    if (found) return Number(found[1]);
  }
  return undefined;
}

/** The context to show for a chat: its newest turn that reported one. */
export function chatContext(turns: readonly ChatTurn[]) {
  const last = turns.findLast((turn) => turn.context_tokens != null);
  const window = turns.findLast((turn) => turn.context_window != null);
  return {
    tokens: last?.context_tokens ?? undefined,
    window: window?.context_window ?? undefined,
  };
}

export const percent = (part: number, whole: number) =>
  Math.min(100, Math.max(0, Math.round((part / whole) * 100)));

/** `45k`, `1M`. */
export function shortCount(n: number) {
  if (n >= 1_000_000) return String(Math.round(n / 100_000) / 10) + "M";
  if (n >= 1000) return String(Math.round(n / 1000)) + "k";
  return String(n);
}

const FAMILY: Record<string, { label: string; hint: string } | undefined> = {
  fable: { label: "Fable", hint: "Hardest and longest tasks" },
  opus: { label: "Opus", hint: "Most coding and multi-step work" },
  sonnet: { label: "Sonnet", hint: "Lighter, well-defined tasks" },
  haiku: { label: "Haiku", hint: "Fast, for simple tasks" },
};
export const familyLabel = (alias: string) => FAMILY[alias]?.label ?? alias;
export const familyHint = (alias: string) => FAMILY[alias]?.hint;

/** `claude-opus-5-6` or `claude-haiku-4-5-20251001` as people say it. */
export function modelName(id: string) {
  const found = /^claude-([a-z]+)-(\d+)(?:-(\d{1,2}))?(?:-\d{8})?$/.exec(id);
  if (!found) return id;
  return (
    familyLabel(found[1]) + " " + found[2] + (found[3] ? "." + found[3] : "")
  );
}

const EFFORT: Record<string, { label: string; hint: string } | undefined> = {
  low: { label: "Low", hint: "Fastest, uses the least of your plan" },
  medium: { label: "Medium", hint: "Balanced" },
  high: { label: "High", hint: "Difficult problems" },
  xhigh: { label: "Extra high", hint: "Long, demanding work" },
  max: { label: "Max", hint: "No restraint; uses your plan quickly" },
};
export const effortLabel = (level: string) => EFFORT[level]?.label ?? level;
export const effortHint = (level: string) => EFFORT[level]?.hint;

/** Chats under Today, Yesterday, Previous 7 days and Older, by last use. */
export function chatGroups(chats: readonly Chat[], now = new Date()) {
  const midnight = new Date(now).setHours(0, 0, 0, 0);
  const day = 86_400_000;
  const groups = [
    { label: "Today", since: midnight },
    { label: "Yesterday", since: midnight - day },
    { label: "Previous 7 days", since: midnight - 7 * day },
    { label: "Older", since: -Infinity },
  ].map((group) => ({ ...group, chats: [] as Chat[] }));
  for (const chat of chats) {
    const used = Date.parse(chat.updated_at);
    groups.find((group) => used >= group.since)?.chats.push(chat);
  }
  return groups.filter((group) => group.chats.length > 0);
}

export type Step =
  | { kind: "tool"; tool: string; detail: string; line: number }
  | { kind: "text"; text: string; line: number };

/**
 * The agent's steps from its job log: `» <tool> <detail>` and `│ <text>` lines
 * (crates/bigit-runner/src/agent/progress.rs); the runner's own lines are left
 * out. Neighbouring text lines are one step.
 */
export function agentSteps(
  lines: readonly Pick<LogLine, "text" | "number">[],
): Step[] {
  const steps: Step[] = [];
  let last = -1;
  for (const { text, number } of lines) {
    if (text.startsWith("» ")) {
      const rest = text.slice(2);
      const space = rest.indexOf(" ");
      steps.push({
        kind: "tool",
        tool: space < 0 ? rest : rest.slice(0, space),
        detail: space < 0 ? "" : rest.slice(space + 1),
        line: number,
      });
    } else if (text.startsWith("│ ")) {
      const previous = steps.at(-1);
      if (previous?.kind === "text" && last === number - 1)
        previous.text += "\n" + text.slice(2);
      else steps.push({ kind: "text", text: text.slice(2), line: number });
      last = number;
    }
  }
  return steps;
}

const TOOL_LABELS: Record<string, string> = {
  Bash: "Ran",
  Read: "Read",
  Edit: "Edited",
  MultiEdit: "Edited",
  Write: "Wrote",
  Grep: "Searched",
  Glob: "Looked for",
  LS: "Listed",
};
export const toolLabel = (tool: string) => TOOL_LABELS[tool] ?? tool;

/** What to say about a commit's pipeline, in words. */
export function pipelineSummary(pipeline: ChatPipeline) {
  const failed = pipeline.jobs.filter((job) => job.status === "failed");
  if (failed.length > 0)
    return "failed: " + failed.map((job) => job.name).join(", ");
  // Optional manual jobs alone make the pipeline `skipped`, as in GitLab.
  const waiting = pipeline.jobs.some((job) => job.status === "manual");
  if (waiting && ["manual", "skipped"].includes(pipeline.status))
    return "is waiting for you to start a job";
  switch (pipeline.status) {
    case "success":
      return "passed";
    case "failed":
      return "failed";
    case "canceled":
      return "was canceled";
    case "skipped":
      return "was skipped";
    default:
      return "is running";
  }
}
