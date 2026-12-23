// bigit-agent-stream <claude|codex> <output directory>
//
// Reads a CLI's JSON event stream on stdin while a chat agent works (docs/AI_AGENTS.md
// section 6). Prints one short JSON line per step for the job log, {"tool","detail"},
// {"text"} or {"context": tokens}, and keeps only what the runner needs at the end:
//   claude: the final `result` event as cli.json, and the model and context as usage.json
//   codex:  the `turn.completed` events (token counts) as events.jsonl
// The runner does not trust these lines: it validates, redacts and bounds them itself.
import { appendFileSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";

const [backend, out] = process.argv.slice(2);
const MAX = 2000;
const usage = {};

const print = (step) => process.stdout.write(JSON.stringify(step) + "\n");
const short = (value) => String(value ?? "").slice(0, MAX);
const file = (path) =>
  short(path).replace(/^\/work\//, "").replace(/^\/context\/attachments\/\d+-/, "");

function text(value) {
  // The JSON result, bare or fenced at the end of a message, is the reply, not a step.
  const said = String(value ?? "")
    .replace(/(```(json)?\s*)?\{\s*"reply"\s*:[\s\S]*$/, "")
    .trim();
  if (said) print({ text: said.slice(0, MAX) });
}

function tool(name, input = {}) {
  const target = String(input.file_path ?? input.command ?? "");
  if (target.includes("/output/result.json")) return;
  const detail =
    (input.command !== undefined ? short(input.command).replace(/^cd \/work\s*(;|&&)\s*/, "") : undefined) ??
    (input.file_path !== undefined ? file(input.file_path) : undefined) ??
    input.pattern ??
    (input.path !== undefined ? file(input.path) : undefined) ??
    "";
  print({ tool: short(name), detail: short(detail) });
}

/** What the last request put into the model's context window, as Claude Code counts it. */
function context(message) {
  const u = message?.usage;
  if (!u) return;
  const tokens =
    (u.input_tokens ?? 0) +
    (u.cache_read_input_tokens ?? 0) +
    (u.cache_creation_input_tokens ?? 0);
  if (message.model) usage.model = message.model;
  if (tokens > 0 && tokens !== usage.context_tokens) {
    usage.context_tokens = tokens;
    print({ context: tokens });
  }
}

function claude(event, line) {
  if (event.type === "result") {
    writeFileSync(`${out}/cli.json`, line);
    const used = event.modelUsage ?? {};
    // Names can carry a suffix such as [1m]; helpers may have run on another model.
    const key =
      Object.keys(used).find((name) => name.replace(/\[.*$/, "") === usage.model) ??
      Object.keys(used)[0];
    if (key) {
      usage.model = key.replace(/\[.*$/, "");
      if (used[key].contextWindow > 0) usage.context_window = used[key].contextWindow;
    }
    writeFileSync(`${out}/usage.json`, JSON.stringify(usage));
  }
  // Subagents have a context of their own.
  if (event.type !== "assistant" || event.parent_tool_use_id) return;
  for (const part of event.message?.content ?? []) {
    if (part.type === "text") text(part.text);
    else if (part.type === "tool_use") tool(part.name, part.input);
  }
  context(event.message);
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
