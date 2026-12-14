/**
 * A small Markdown parser for the user guide (docs/user). It produces a tree
 * that is rendered as React elements: no HTML strings, so nothing in a page
 * can inject markup. Supported: ATX headings, paragraphs, emphasis, inline
 * code, links, nested lists, fenced code, GFM tables, block quotes and rules.
 * Raw HTML is shown as text.
 */

export type Inline =
  | { t: "text"; v: string }
  | { t: "code"; v: string }
  | { t: "strong"; c: Inline[] }
  | { t: "em"; c: Inline[] }
  | { t: "link"; href: string; c: Inline[] };

export type Align = "left" | "center" | "right" | null;

export type Block =
  | { t: "heading"; level: number; id: string; text: string; c: Inline[] }
  | { t: "paragraph"; c: Inline[] }
  | { t: "code"; lang: string; v: string }
  | { t: "list"; ordered: boolean; start: number; items: Block[][] }
  | { t: "quote"; c: Block[] }
  | { t: "table"; align: Align[]; head: Inline[][]; rows: Inline[][][] }
  | { t: "rule" };

const FENCE = /^ {0,3}(`{3,}|~{3,})\s*([\w+-]*)[^`]*$/;
const HEADING = /^ {0,3}(#{1,6})\s+(.*?)\s*#*\s*$/;
const RULE = /^ {0,3}([-*_])(?:\s*\1){2,}\s*$/;
const QUOTE = /^ {0,3}>\s?/;
const ITEM = /^( {0,3})([-*+]|\d{1,9}[.)])(\s+|$)/;
const DELIMITER = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;

const indentOf = (line: string) => line.length - line.trimStart().length;
const blank = (line: string) => line.trim() === "";

function startsBlock(line: string) {
  return (
    FENCE.test(line) ||
    HEADING.test(line) ||
    RULE.test(line) ||
    QUOTE.test(line) ||
    ITEM.test(line)
  );
}

/** Splits a table row into cells, keeping `\|` and pipes inside code spans. */
export function splitRow(line: string) {
  let row = line.trim();
  if (row.startsWith("|")) row = row.slice(1);
  if (row.endsWith("|") && !row.endsWith("\\|")) row = row.slice(0, -1);
  const cells: string[] = [];
  let cell = "";
  let code = 0;
  for (let i = 0; i < row.length; i++) {
    const char = row[i];
    if (char === "\\" && row[i + 1] === "|") {
      cell += "|";
      i++;
    } else if (char === "`") {
      let run = 1;
      while (row[i + run] === "`") run++;
      code = code === run ? 0 : code || run;
      cell += "`".repeat(run);
      i += run - 1;
    } else if (char === "|" && !code) {
      cells.push(cell.trim());
      cell = "";
    } else cell += char;
  }
  cells.push(cell.trim());
  return cells;
}

/** GitHub's heading anchors: lower case, punctuation dropped, spaces to dashes. */
export function slugify(text: string) {
  return text
    .toLowerCase()
    .trim()
    .replace(/[^\p{L}\p{N}\s_-]/gu, "")
    .replace(/\s/g, "-");
}

export function plainText(inlines: Inline[]): string {
  return inlines
    .map((node) =>
      node.t === "text" || node.t === "code" ? node.v : plainText(node.c),
    )
    .join("");
}

const PUNCTUATION = /[!-/:-@[-`{-~]/;

/** Inline Markdown: code spans, links, `**strong**`, `*em*`/`_em_`, escapes. */
export function parseInline(source: string): Inline[] {
  const out: Inline[] = [];
  let text = "";
  const flush = () => {
    if (text) out.push({ t: "text", v: text });
    text = "";
  };
  let i = 0;
  while (i < source.length) {
    const char = source[i];
    if (char === "\\" && PUNCTUATION.test(source[i + 1] ?? "")) {
      text += source[i + 1];
      i += 2;
      continue;
    }
    if (char === "`") {
      let run = 1;
      while (source[i + run] === "`") run++;
      const fence = "`".repeat(run);
      let close = source.indexOf(fence, i + run);
      while (close !== -1 && source[close + run] === "`")
        close = source.indexOf(fence, close + run + 1);
      if (close === -1) {
        text += fence;
        i += run;
        continue;
      }
      let code = source.slice(i + run, close).replace(/\n/g, " ");
      if (/^ .* $/.test(code) && code.trim()) code = code.slice(1, -1);
      flush();
      out.push({ t: "code", v: code });
      i = close + run;
      continue;
    }
    if (char === "<") {
      const auto = /^<(https?:\/\/[^\s<>]+)>/.exec(source.slice(i));
      if (auto) {
        flush();
        out.push({ t: "link", href: auto[1], c: [{ t: "text", v: auto[1] }] });
        i += auto[0].length;
        continue;
      }
    }
    if (char === "[") {
      const link = parseLink(source, i);
      if (link) {
        flush();
        out.push({ t: "link", href: link.href, c: parseInline(link.label) });
        i = link.end;
        continue;
      }
    }
    if (char === "*" && source[i + 1] === "*") {
      const close = source.indexOf("**", i + 2);
      if (close > i + 2 && !/\s/.test(source[i + 2])) {
        flush();
        out.push({ t: "strong", c: parseInline(source.slice(i + 2, close)) });
        i = close + 2;
        continue;
      }
    }
    if (
      (char === "*" || char === "_") &&
      source[i + 1] &&
      !/\s/.test(source[i + 1]) &&
      (char === "*" || !/[\p{L}\p{N}]/u.test(source[i - 1] ?? ""))
    ) {
      let close = i + 1;
      for (;;) {
        close = source.indexOf(char, close);
        if (close === -1) break;
        const after = source[close + 1] ?? "";
        if (
          !/\s/.test(source[close - 1]) &&
          (char === "*" ? after !== "*" : !/[\p{L}\p{N}]/u.test(after))
        )
          break;
        close++;
      }
      if (close > i + 1) {
        flush();
        out.push({ t: "em", c: parseInline(source.slice(i + 1, close)) });
        i = close + 1;
        continue;
      }
    }
    text += char;
    i++;
  }
  flush();
  return out;
}

function parseLink(source: string, start: number) {
  let depth = 0;
  let i = start;
  for (; i < source.length; i++) {
    const char = source[i];
    if (char === "\\") {
      i++;
      continue;
    }
    if (char === "`") {
      const close = source.indexOf("`", i + 1);
      if (close !== -1) i = close;
      continue;
    }
    if (char === "[") depth++;
    if (char === "]" && --depth === 0) break;
  }
  if (depth !== 0 || source[i + 1] !== "(") return null;
  const match = /^\(\s*<?([^\s()<>]*)>?(?:\s+"[^"]*")?\s*\)/.exec(
    source.slice(i + 1),
  );
  if (!match) return null;
  return {
    label: source.slice(start + 1, i),
    href: match[1],
    end: i + 1 + match[0].length,
  };
}

/** Parses a document into blocks; heading ids are unique within it. */
export function parseMarkdown(source: string): Block[] {
  const seen = new Map<string, number>();
  return parseBlocks(source.replace(/\r\n?/g, "\n").split("\n"), seen);
}

function parseBlocks(lines: string[], seen: Map<string, number>): Block[] {
  const blocks: Block[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (blank(line)) {
      i++;
      continue;
    }
    const fence = FENCE.exec(line);
    if (fence) {
      const marker = fence[1];
      const indent = indentOf(line);
      const body: string[] = [];
      i++;
      while (
        i < lines.length &&
        !new RegExp(
          "^ {0,3}" + marker[0] + "{" + String(marker.length) + ",}\\s*$",
        ).test(lines[i])
      ) {
        body.push(lines[i].slice(Math.min(indent, indentOf(lines[i]))));
        i++;
      }
      i++;
      blocks.push({ t: "code", lang: fence[2], v: body.join("\n") });
      continue;
    }
    const heading = HEADING.exec(line);
    if (heading) {
      const c = parseInline(heading[2]);
      const text = plainText(c);
      const base = slugify(text);
      const count = seen.get(base) ?? 0;
      seen.set(base, count + 1);
      blocks.push({
        t: "heading",
        level: heading[1].length,
        id: count ? base + "-" + String(count) : base,
        text,
        c,
      });
      i++;
      continue;
    }
    if (RULE.test(line)) {
      blocks.push({ t: "rule" });
      i++;
      continue;
    }
    if (QUOTE.test(line)) {
      const body: string[] = [];
      while (
        i < lines.length &&
        !blank(lines[i]) &&
        (QUOTE.test(lines[i]) || !startsBlock(lines[i]))
      ) {
        body.push(lines[i].replace(QUOTE, ""));
        i++;
      }
      blocks.push({ t: "quote", c: parseBlocks(body, seen) });
      continue;
    }
    if (
      line.includes("|") &&
      DELIMITER.test(lines[i + 1] ?? "") &&
      lines[i + 1].includes("-")
    ) {
      const head = splitRow(line);
      const align = splitRow(lines[i + 1]).map((cell): Align => {
        const left = cell.startsWith(":");
        const right = cell.endsWith(":");
        return left && right
          ? "center"
          : right
            ? "right"
            : left
              ? "left"
              : null;
      });
      i += 2;
      const rows: Inline[][][] = [];
      while (i < lines.length && !blank(lines[i]) && lines[i].includes("|")) {
        const cells = splitRow(lines[i]);
        rows.push(head.map((_, index) => parseInline(cells[index] ?? "")));
        i++;
      }
      blocks.push({
        t: "table",
        align,
        head: head.map((cell) => parseInline(cell)),
        rows,
      });
      continue;
    }
    const item = ITEM.exec(line);
    if (item) {
      const result = parseList(lines, i, seen);
      blocks.push(result.block);
      i = result.end;
      continue;
    }
    const body: string[] = [];
    while (
      i < lines.length &&
      !blank(lines[i]) &&
      (body.length === 0 || !startsBlock(lines[i]))
    ) {
      body.push(lines[i].trim());
      i++;
    }
    blocks.push({ t: "paragraph", c: parseInline(body.join("\n")) });
  }
  return blocks;
}

function parseList(lines: string[], start: number, seen: Map<string, number>) {
  const first = ITEM.exec(lines[start]);
  if (!first) throw new Error("not a list");
  const ordered = /\d/.test(first[2]);
  const items: string[][] = [];
  let i = start;
  let width = 0;
  let current: string[] = [];
  while (i < lines.length) {
    const line = lines[i];
    const item = ITEM.exec(line);
    if (item && indentOf(line) < (items.length || current.length ? width : 4)) {
      if (/\d/.test(item[2]) !== ordered) break;
      if (current.length) items.push(current);
      width =
        item[1].length +
        item[2].length +
        Math.min(Math.max(item[3].length, 1), 4);
      current = [line.slice(width)];
      i++;
      continue;
    }
    if (blank(line)) {
      // A blank line continues the item only if indented content follows.
      let next = i + 1;
      while (next < lines.length && blank(lines[next])) next++;
      if (
        next < lines.length &&
        (indentOf(lines[next]) >= width ||
          (ITEM.exec(lines[next]) &&
            indentOf(lines[next]) < width &&
            /\d/.test(ITEM.exec(lines[next])?.[2] ?? "") === ordered))
      ) {
        for (; i < next; i++) current.push("");
        continue;
      }
      break;
    }
    if (indentOf(line) >= width) {
      current.push(line.slice(width));
      i++;
      continue;
    }
    // Lazy continuation of the item's paragraph.
    const previous = current[current.length - 1] ?? "";
    if (!blank(previous) && !startsBlock(line)) {
      current.push(line.trim());
      i++;
      continue;
    }
    break;
  }
  if (current.length) items.push(current);
  return {
    block: {
      t: "list" as const,
      ordered,
      start: ordered ? Number.parseInt(first[2], 10) : 1,
      items: items.map((body) => parseBlocks(body, seen)),
    },
    end: i,
  };
}
