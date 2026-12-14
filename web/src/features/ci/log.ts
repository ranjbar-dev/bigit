import { parseLine, type Segment } from "./ansi";

export type LogLine = {
  /** 1-based physical line number (`#L<number>`). */
  number: number;
  segments: Segment[];
  text: string;
  /** The innermost section the line belongs to. */
  section?: number;
  /** The section this line is the header of. */
  header?: number;
  /** A line that only closed a section: it has nothing to show. */
  empty?: boolean;
};

export type Section = {
  name: string;
  /** Index of the header line. */
  header: number;
  /** Index of the line that closed the section. */
  end?: number;
  start: number;
  finish?: number;
  collapsed: boolean;
  parent?: number;
};

/**
 * The parsed job log, built incrementally from trace slices. Complete lines
 * are parsed once; the unterminated last line is re-parsed with every slice
 * (so an escape sequence split across slices renders correctly once the rest
 * arrives) and its section markers take effect only when it is complete.
 */
export class LogModel {
  lines: LogLine[] = [];
  sections: Section[] = [];
  private stack: number[] = [];
  private style = 0;
  private partial = "";
  private tail?: LogLine;
  /** Bumped on every change, for React. */
  version = 0;

  append(chunk: string) {
    if (!chunk) return;
    const text = this.partial + chunk;
    let start = 0;
    for (;;) {
      const newline = text.indexOf("\n", start);
      if (newline < 0) break;
      this.commit(text.slice(start, newline));
      start = newline + 1;
    }
    this.partial = text.slice(start);
    this.tail = this.partial ? this.provisional(this.partial) : undefined;
    this.version += 1;
  }

  /** Commits the unterminated last line (the log is complete). */
  finish() {
    if (!this.partial) return;
    this.commit(this.partial);
    this.partial = "";
    this.tail = undefined;
    this.version += 1;
  }

  /** Every line, including the unterminated last one. */
  get all(): LogLine[] {
    return this.tail ? [...this.lines, this.tail] : this.lines;
  }

  get length() {
    return this.lines.length + (this.tail ? 1 : 0);
  }

  line(index: number): LogLine | undefined {
    return index < this.lines.length
      ? this.lines[index]
      : index === this.lines.length
        ? this.tail
        : undefined;
  }

  private provisional(raw: string): LogLine {
    const { line } = parseLine(raw, this.style);
    return {
      number: this.lines.length + 1,
      segments: line.segments,
      text: line.text,
      section: this.stack.at(-1),
    };
  }

  private commit(raw: string) {
    const { line, style } = parseLine(raw, this.style);
    this.style = style;
    const index = this.lines.length;
    let header: number | undefined;
    let closed = false;
    for (const marker of line.markers) {
      if (marker.kind === "end") {
        const at = this.stack.findLastIndex(
          (section) => this.sections[section].name === marker.name,
        );
        if (at < 0) continue;
        for (const section of this.stack.splice(at)) {
          this.sections[section].end = index;
          this.sections[section].finish ??= marker.time;
        }
        closed = true;
      } else {
        const parent = header ?? this.stack.at(-1);
        this.sections.push({
          name: marker.name,
          header: index,
          start: marker.time,
          collapsed: marker.collapsed,
          parent,
        });
        header = this.sections.length - 1;
        this.stack.push(header);
      }
    }
    const owner =
      header !== undefined ? this.sections[header].parent : this.stack.at(-1);
    this.lines.push({
      number: index + 1,
      segments: line.segments,
      text: line.text,
      section: owner,
      header,
      empty: closed && header === undefined && !line.text,
    });
  }
}

/** Section duration in seconds (`undefined` while it is open). */
export function sectionDuration(section: Section) {
  return section.finish === undefined
    ? undefined
    : Math.max(0, section.finish - section.start);
}

/**
 * Indexes of the lines to render: lines inside a collapsed section (or one
 * of its ancestors) and lines that only closed a section are left out.
 * `collapsed` overrides each section's default.
 */
export function visibleLines(
  lines: LogLine[],
  sections: Section[],
  collapsed: ReadonlyMap<number, boolean>,
) {
  const hidden: boolean[] = [];
  sections.forEach((section, index) => {
    hidden[index] =
      (collapsed.get(index) ?? section.collapsed) ||
      (section.parent !== undefined && hidden[section.parent]);
  });
  const rows: number[] = [];
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.empty) continue;
    if (line.section !== undefined && hidden[line.section]) continue;
    rows.push(i);
  }
  return rows;
}

/** The sections that contain line `index` (to expand them for a deep link or a search hit). */
export function enclosingSections(
  lines: LogLine[],
  sections: Section[],
  index: number,
) {
  const result: number[] = [];
  let section = lines[index]?.section;
  while (section !== undefined) {
    result.push(section);
    section = sections[section].parent;
  }
  return result;
}
