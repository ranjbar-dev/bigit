/**
 * A small ANSI terminal parser for job logs. It understands SGR (colours,
 * bold, italic, underline, reset), `\r` overwrites, erase-in-line and
 * GitLab's collapsible section markers; every other escape or control
 * sequence is dropped. It returns plain text segments only: the log is always
 * rendered as React text nodes, never as HTML.
 *
 * Styles are packed into a number: bits 0-4 the foreground (0 = default,
 * 1-16 = palette colour + 1), bits 5-9 the background, then bold, italic and
 * underline. 256-colour and truecolour values map to the nearest of the 16
 * palette colours, which the stylesheet tunes for readable contrast.
 */

export type Segment = { text: string; style: number };
export type Marker = {
  kind: "start" | "end";
  name: string;
  /** Unix seconds from the marker. */
  time: number;
  collapsed: boolean;
};
export type ParsedLine = {
  segments: Segment[];
  text: string;
  markers: Marker[];
};

const FG = 0x1f;
const BG = 0x1f << 5;
const BOLD = 1 << 10;
const ITALIC = 1 << 11;
const UNDERLINE = 1 << 12;

export const styleParts = (style: number) => ({
  fg: (style & FG) - 1,
  bg: ((style & BG) >> 5) - 1,
  bold: (style & BOLD) !== 0,
  italic: (style & ITALIC) !== 0,
  underline: (style & UNDERLINE) !== 0,
});

const classes = new Map<number, string>();
/** Tailwind-independent class names from globals.css (`term-*`). */
export function styleClass(style: number) {
  let cached = classes.get(style);
  if (cached !== undefined) return cached;
  const parts = styleParts(style);
  const names: string[] = [];
  if (parts.bg >= 0) names.push("term-bg-" + String(parts.bg));
  if (parts.fg >= 0) names.push("term-fg-" + String(parts.fg));
  if (parts.bold) names.push("term-bold");
  if (parts.italic) names.push("term-italic");
  if (parts.underline) names.push("term-underline");
  cached = names.join(" ");
  classes.set(style, cached);
  return cached;
}

/** xterm's default 16 colours, used to map 256-colour and truecolour values. */
const PALETTE: [number, number, number][] = [
  [0, 0, 0],
  [205, 0, 0],
  [0, 205, 0],
  [205, 205, 0],
  [0, 0, 238],
  [205, 0, 205],
  [0, 205, 205],
  [229, 229, 229],
  [127, 127, 127],
  [255, 0, 0],
  [0, 255, 0],
  [255, 255, 0],
  [92, 92, 255],
  [255, 0, 255],
  [0, 255, 255],
  [255, 255, 255],
];

export function nearestColour(r: number, g: number, b: number) {
  let best = 0;
  let distance = Infinity;
  PALETTE.forEach(([pr, pg, pb], index) => {
    const d = (pr - r) ** 2 + (pg - g) ** 2 + (pb - b) ** 2;
    if (d < distance) {
      distance = d;
      best = index;
    }
  });
  return best;
}

/** A 256-colour index as one of the 16 palette colours. */
export function colour256(n: number) {
  if (n < 16) return n;
  if (n < 232) {
    const level = (v: number) => (v === 0 ? 0 : 55 + v * 40);
    const i = n - 16;
    return nearestColour(
      level(Math.floor(i / 36)),
      level(Math.floor(i / 6) % 6),
      level(i % 6),
    );
  }
  const grey = 8 + (n - 232) * 10;
  return nearestColour(grey, grey, grey);
}

const withFg = (style: number, colour: number) => (style & ~FG) | (colour + 1);
const withBg = (style: number, colour: number) =>
  (style & ~BG) | ((colour + 1) << 5);

/** Applies one SGR sequence (`\e[...m`) to `style`. */
export function applySgr(style: number, params: string) {
  // `38:2::r:g:b` (ITU sub-parameters) reads like `38;2;r;g;b`.
  const codes = (params === "" ? "0" : params)
    .replace(/:+/g, ";")
    .split(";")
    .map((code) => (code === "" ? 0 : Number(code)));
  for (let i = 0; i < codes.length; i++) {
    const code = codes[i];
    if (!Number.isInteger(code)) continue;
    if (code === 0) style = 0;
    else if (code === 1) style |= BOLD;
    else if (code === 3) style |= ITALIC;
    else if (code === 4) style |= UNDERLINE;
    else if (code === 22) style &= ~BOLD;
    else if (code === 23) style &= ~ITALIC;
    else if (code === 24) style &= ~UNDERLINE;
    else if (code >= 30 && code <= 37) style = withFg(style, code - 30);
    else if (code >= 90 && code <= 97) style = withFg(style, code - 82);
    else if (code === 39) style &= ~FG;
    else if (code >= 40 && code <= 47) style = withBg(style, code - 40);
    else if (code >= 100 && code <= 107) style = withBg(style, code - 92);
    else if (code === 49) style &= ~BG;
    else if (code === 38 || code === 48) {
      const set = code === 38 ? withFg : withBg;
      const mode = codes.at(i + 1);
      if (mode === 5 && codes.at(i + 2) !== undefined) {
        const n = codes[i + 2];
        if (n >= 0 && n <= 255) style = set(style, colour256(n));
        i += 2;
      } else if (mode === 2 && codes.at(i + 4) !== undefined) {
        // Some writers put a colour-space id first (`38:2:<id>:r:g:b`).
        const extra = codes.length - i >= 6 && params.includes(":") ? 1 : 0;
        const [r, g, b] = codes.slice(i + 2 + extra, i + 5 + extra);
        if ([r, g, b].every((v) => v >= 0 && v <= 255))
          style = set(style, nearestColour(r, g, b));
        i += 4 + extra;
      } else {
        // Malformed: ignore the rest of the sequence.
        break;
      }
    }
  }
  return style;
}

const MARKER =
  /^section_(start|end):(\d{1,12}):([A-Za-z0-9_.-]{1,100})(?:\[([^\]]*)\])?$/;

type Part = { segments: Segment[]; text: string; erased: boolean };

/** Parses the text between two `\r` of one line. */
function parsePart(part: string, style: number): { part: Part; style: number } {
  const segments: Segment[] = [];
  let text = "";
  let erased = false;
  let run = "";
  const flush = () => {
    if (!run) return;
    const last = segments.at(-1);
    if (last && last.style === style) last.text += run;
    else segments.push({ text: run, style });
    text += run;
    run = "";
  };
  let i = 0;
  const length = part.length;
  while (i < length) {
    const code = part.charCodeAt(i);
    if (code === 0x1b) {
      const next = part[i + 1];
      if (next === "[") {
        // CSI: parameters, intermediates, final byte.
        let j = i + 2;
        while (j < length && /[0-?]/.test(part[j])) j++;
        const params = part.slice(i + 2, j);
        while (j < length && /[ -/]/.test(part[j])) j++;
        if (j >= length) break; // Incomplete: drop it.
        const final = part[j];
        if (final === "m") {
          flush();
          if (/^[\d;:]*$/.test(params)) style = applySgr(style, params);
        } else if (
          final === "K" &&
          (params === "" || params === "0" || params === "2")
        ) {
          if (!text && !run) erased = true;
        }
        i = j + 1;
      } else if (next === "]" || next === "P" || next === "_" || next === "^") {
        // OSC, DCS, APC, PM: up to BEL or ST.
        let j = i + 2;
        while (
          j < length &&
          part.charCodeAt(j) !== 0x07 &&
          !(part[j] === "\x1b" && part[j + 1] === "\\")
        )
          j++;
        if (j >= length) break;
        i = part.charCodeAt(j) === 0x07 ? j + 1 : j + 2;
      } else if (next === "(" || next === ")" || next === "*" || next === "+") {
        i += 3;
      } else {
        i += i + 1 < length ? 2 : 1;
      }
      continue;
    }
    if (
      (code < 0x20 && code !== 0x09) ||
      code === 0x7f ||
      (code >= 0x80 && code <= 0x9f)
    ) {
      i++;
      continue;
    }
    // A run of printable text.
    let j = i + 1;
    while (j < length) {
      const c = part.charCodeAt(j);
      if (
        c === 0x1b ||
        (c < 0x20 && c !== 0x09) ||
        c === 0x7f ||
        (c >= 0x80 && c <= 0x9f)
      )
        break;
      j++;
    }
    run += part.slice(i, j);
    i = j;
  }
  flush();
  return { part: { segments, text, erased }, style };
}

/**
 * Parses one log line (without its `\n`) starting in `style`; returns the
 * visible segments, the section markers and the style after the line.
 * Text after a `\r` replaces what came before it (progress output), and
 * GitLab section markers (`section_start:<ts>:<name>[collapsed=true]`) are
 * taken out of the text.
 */
export function parseLine(
  raw: string,
  style: number,
): { line: ParsedLine; style: number } {
  const body = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
  const markers: Marker[] = [];
  let segments: Segment[] = [];
  let text = "";
  for (const piece of body.split("\r")) {
    const parsed = parsePart(piece, style);
    style = parsed.style;
    const match = MARKER.exec(parsed.part.text.trim());
    if (match) {
      markers.push({
        kind: match[1] === "start" ? "start" : "end",
        time: Number(match[2]),
        name: match[3],
        collapsed: /(^|,)\s*collapsed\s*=\s*true\s*(,|$)/.test(
          match.at(4) ?? "",
        ),
      });
      // The marker itself is erased; whatever followed on the line stays.
      continue;
    }
    if (parsed.part.text || parsed.part.erased) {
      segments = parsed.part.segments;
      text = parsed.part.text;
    }
  }
  return { line: { segments, text, markers }, style };
}

/** The visible text of a log (escapes, markers and overwritten text removed). */
export function plainText(raw: string) {
  let style = 0;
  return raw
    .split("\n")
    .map((line) => {
      const parsed = parseLine(line, style);
      style = parsed.style;
      return parsed.line.text;
    })
    .join("\n");
}
