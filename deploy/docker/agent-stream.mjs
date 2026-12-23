// bigit-agent-stream <claude|codex> <output directory>
//
// Reads a CLI's JSON event stream on stdin while a chat agent works (docs/AI_AGENTS.md
// section 6). Prints one short JSON line per step for the job log, {"tool","detail"} or
// {"text"}, and keeps only the events the runner needs at the end:
//   claude: the final `result` event as cli.json
//   codex:  the `turn.completed` events (token counts) as events.jsonl
// The runner does not trust these lines: it validates, redacts and bounds them itself.
import { appendFileSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";

const [backend, out] = process.argv.slice(2);
const MAX = 2000;

const print = (step) => process.stdout.write(JSON.stringify(step) + "\n");
const short = (value) => String(value ?? "").slice(0, MAX);
const file = (path) => short(path).replace(/^\/work\//, "");

function text(value) {
  const trimmed = String(value ?? "").trim();
  // The final message is the JSON result: it is shown as the reply, not as a step.
  if (trimmed && !/^(```(json)?\s*)?\{/.test(trimmed)) print({ text: trimmed.slice(0, MAX) });
}

function tool(name, input = {}) {
  if (String(input.file_path ?? "").startsWith("/output/")) return;
  const detail =
    input.command ??
    (input.file_path !== undefined ? file(input.file_path) : undefined) ??
    input.pattern ??
    (input.path !== undefined ? file(input.path) : undefined) ??
    "";
  print({ tool: short(name), detail: short(detail) });
}

function claude(event, line) {
  if (event.type === "result") writeFileSync(`${out}/cli.json`, line);
  if (event.type !== "assistant") return;
  for (const part of event.message?.content ?? []) {
    if (part.type === "text") text(part.text);
    else if (part.type === "tool_use") tool(part.name, part.input);
  }
}

function codex(event, line) {
  if (event.type === "turn.completed") appendFileSync(`${out}/events.jsonl`, line + "\n");
  const item = event.item ?? {};
  if (event.type === "item.started" && item.type === "command_execution")
    tool("Bash", { command: item.command });
  if (event.type !== "item.completed") return;
  if (item.type === "agent_message") text(item.text);
  else if (item.type === "file_change")
    for (const change of item.changes ?? []) tool("Edit", { file_path: change.path });
}

const handle = backend === "claude" ? claude : codex;
for await (const line of createInterface({ input: process.stdin, crlfDelay: Infinity })) {
  let event;
  try {
    event = JSON.parse(line);
  } catch {
    continue;
  }
  if (event && typeof event === "object") handle(event, line);
}
