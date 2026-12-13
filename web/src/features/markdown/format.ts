/** Server cap for descriptions and notes (docs/DECISIONS.md: 100 KiB). */
export const MARKDOWN_LIMIT = 100 * 1024;
const encoder = new TextEncoder();
export const markdownBytes = (text: string) => encoder.encode(text).length;
export const markdownTooLong = (text: string) =>
  markdownBytes(text) > MARKDOWN_LIMIT;

export type Action =
  | "bold"
  | "italic"
  | "code"
  | "link"
  | "bullet"
  | "numbered"
  | "task"
  | "quote";

/** Replace `from..to` of the text with `insert`, then select `start..end`. */
export type Change = {
  from: number;
  to: number;
  insert: string;
  start: number;
  end: number;
};

const INLINE = { bold: "**", italic: "_", code: "`" } as const;
const PREFIX = {
  bullet: "- ",
  numbered: "1. ",
  task: "- [ ] ",
  quote: "> ",
} as const;
const PATTERN = {
  bullet: /^[-*+] (?!\[[ xX]\] )/,
  numbered: /^\d+\. /,
  task: /^[-*+] \[[ xX]\] /,
  quote: /^> ?/,
} as const;

/** The edit a toolbar button or shortcut makes to the current selection. */
export function format(
  text: string,
  start: number,
  end: number,
  action: Action,
): Change {
  const selected = text.slice(start, end);
  if (action === "link") {
    const label = selected || "text";
    const insert = "[" + label + "](url)";
    const at = start + label.length + 3;
    return { from: start, to: end, insert, start: at, end: at + 3 };
  }
  if (action === "code" && selected.includes("\n")) {
    const insert = "```\n" + selected + "\n```";
    return { from: start, to: end, insert, start: start + 4, end: end + 4 };
  }
  if (action === "bold" || action === "italic" || action === "code") {
    const mark = INLINE[action];
    const size = mark.length;
    if (
      text.slice(start - size, start) === mark &&
      text.slice(end, end + size) === mark
    )
      return {
        from: start - size,
        to: end + size,
        insert: selected,
        start: start - size,
        end: end - size,
      };
    return {
      from: start,
      to: end,
      insert: mark + selected + mark,
      start: start + size,
      end: end + size,
    };
  }
  const from = text.lastIndexOf("\n", start - 1) + 1;
  const stop = text.indexOf(
    "\n",
    end > start && text[end - 1] === "\n" ? end - 1 : end,
  );
  const to = stop < 0 ? text.length : stop;
  const lines = text.slice(from, to).split("\n");
  const pattern = PATTERN[action];
  const remove = lines.every((line) => pattern.test(line));
  const insert = lines
    .map((line, i) =>
      remove
        ? line.replace(pattern, "")
        : (action === "numbered" ? String(i + 1) + ". " : PREFIX[action]) +
          line,
    )
    .join("\n");
  if (start === end && !remove && lines.length === 1 && !lines[0]) {
    const at = from + insert.length;
    return { from, to, insert, start: at, end: at };
  }
  return { from, to, insert, start: from, end: from + insert.length };
}

/** Keyboard shortcuts (with Ctrl or ⌘), as in GitLab. */
export const SHORTCUTS: Partial<Record<string, Action>> = {
  b: "bold",
  i: "italic",
  k: "link",
};

/**
 * A GitLab suggestion block replacing the commented line with `line`
 * (`suggestion:-0+0`: no extra lines above or below).
 */
export function suggestionBlock(line: string) {
  const fence = /```/.test(line) ? "````" : "```";
  return fence + "suggestion:-0+0\n" + line + "\n" + fence + "\n";
}
