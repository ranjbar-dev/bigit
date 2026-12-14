export type Segment = { text: string; match: boolean };

const isHigh = (code: number) => code >= 0xd800 && code <= 0xdbff;
const isLow = (code: number) => code >= 0xdc00 && code <= 0xdfff;

/** Moves an offset off the middle of a surrogate pair (towards `direction`). */
function snap(text: string, offset: number, direction: -1 | 1) {
  if (
    offset > 0 &&
    offset < text.length &&
    isLow(text.charCodeAt(offset)) &&
    isHigh(text.charCodeAt(offset - 1))
  )
    return offset + direction;
  return offset;
}

/**
 * Splits a line into plain and matched segments for rendering as text nodes
 * and `<mark>` elements (never HTML). `ranges` are the server's `[start, end)`
 * UTF-16 offsets (JavaScript string indices). Invalid ranges are dropped,
 * ranges are clamped to the line, overlapping and touching ranges are merged,
 * and an offset inside a surrogate pair is widened to the whole character.
 */
export function splitHighlights(
  text: string,
  ranges: readonly (readonly number[])[],
): Segment[] {
  const spans: [number, number][] = [];
  for (const range of ranges) {
    if (range.length < 2) continue;
    const [rawStart, rawEnd] = range;
    if (!Number.isInteger(rawStart) || !Number.isInteger(rawEnd)) continue;
    const start = snap(text, Math.max(0, Math.min(rawStart, text.length)), -1);
    const end = snap(text, Math.max(0, Math.min(rawEnd, text.length)), 1);
    if (end > start) spans.push([start, end]);
  }
  spans.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  const merged: [number, number][] = [];
  for (const span of spans) {
    const last = merged.at(-1);
    if (last && span[0] <= last[1]) last[1] = Math.max(last[1], span[1]);
    else merged.push([span[0], span[1]]);
  }
  const segments: Segment[] = [];
  let at = 0;
  for (const [start, end] of merged) {
    if (start > at)
      segments.push({ text: text.slice(at, start), match: false });
    segments.push({ text: text.slice(start, end), match: true });
    at = end;
  }
  if (at < text.length || !segments.length)
    segments.push({ text: text.slice(at), match: false });
  return segments;
}
