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

/** The server's limit for one message, in UTF-8 bytes. */
export const MAX_MESSAGE = 16_000;
/** Automatic repairs in a row (docs/AI_AGENTS.md §6). */
export const MAX_FIXES = 3;

export const chatLink = (project: { full_path: string }, id?: number) =>
  id === undefined
    ? projectLink(project, "ai", "chat")
    : projectLink(project, "ai", "chat", String(id));

export const messageTooLong = (text: string) =>
  new TextEncoder().encode(text.trim()).length > MAX_MESSAGE;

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
