import type { Job, Stage } from "./model";

export type GraphJob = Pick<
  Job,
  | "id"
  | "name"
  | "stage"
  | "stage_position"
  | "status"
  | "needs"
  | "allow_failure"
  | "when"
>;
export type Column<T extends GraphJob = GraphJob> = {
  name: string;
  position: number;
  status?: string;
  /** Passed with warnings: an `allow_failure` job failed in it. */
  warnings?: boolean;
  jobs: T[];
};
export type Link = { from: number; to: number };

const collator = new Intl.Collator(undefined, { numeric: true });

/**
 * Stage columns in pipeline order. Stages come from the pipeline when it has
 * them (so empty stages keep their status), otherwise from the jobs. Jobs in
 * a column are sorted by name, with natural numbers (`test 2/10` before
 * `test 10/10`).
 */
export function stageColumns<T extends GraphJob>(
  jobs: T[],
  stages?: Stage[] | null,
): Column<T>[] {
  const columns = new Map<string, Column<T>>();
  for (const stage of stages ?? [])
    columns.set(stage.name, {
      name: stage.name,
      position: stage.position,
      status: stage.status,
      warnings: stage.warnings,
      jobs: [],
    });
  for (const job of jobs) {
    let column = columns.get(job.stage);
    if (!column) {
      column = { name: job.stage, position: job.stage_position, jobs: [] };
      columns.set(job.stage, column);
    }
    column.jobs.push(job);
  }
  return [...columns.values()]
    .filter((column) => column.jobs.length > 0)
    .sort((a, b) => a.position - b.position)
    .map((column) => ({
      ...column,
      // Also from the jobs, so a stage shown before the server recomputes it
      // (or by an older server) never looks like a clean pass.
      warnings:
        column.warnings ||
        column.jobs.some((job) => job.status === "failed" && job.allow_failure),
      jobs: [...column.jobs].sort((a, b) => collator.compare(a.name, b.name)),
    }));
}

/** `build` needs every `build 1/3` … and every matrix job `build: [a, b]`. */
function matches(name: string, need: string) {
  return (
    name === need ||
    (name.startsWith(need + " ") &&
      /^\d+\/\d+$/.test(name.slice(need.length + 1))) ||
    (name.startsWith(need + ": [") && name.endsWith("]"))
  );
}

/** One link per `needs` edge, from the needed job to the job that needs it. */
export function needsLinks(jobs: GraphJob[]): Link[] {
  const links: Link[] = [];
  for (const job of jobs) {
    for (const need of job.needs ?? []) {
      for (const other of jobs)
        if (other.id !== job.id && matches(other.name, need))
          links.push({ from: other.id, to: job.id });
    }
  }
  return links;
}

/** Jobs linked to `id` in either direction (highlighted together). */
export function related(links: Link[], id: number) {
  const ids = new Set<number>([id]);
  for (const link of links) {
    if (link.from === id) ids.add(link.to);
    if (link.to === id) ids.add(link.from);
  }
  return ids;
}

export type Box = { left: number; right: number; top: number; bottom: number };

/**
 * An SVG path from the right edge of `from` to the left edge of `to`. When
 * the target is not to the right (same stage), the curve loops back into the
 * target's right edge instead of crossing the cards.
 */
const point = ([x, y]: [number, number]) =>
  String(Math.round(x * 10) / 10) + " " + String(Math.round(y * 10) / 10);
const path = (
  start: [number, number],
  c1: [number, number],
  c2: [number, number],
  end: [number, number],
) =>
  "M " +
  point(start) +
  " C " +
  point(c1) +
  ", " +
  point(c2) +
  ", " +
  point(end);

export function linkPath(from: Box, to: Box) {
  const fy = (from.top + from.bottom) / 2;
  const ty = (to.top + to.bottom) / 2;
  const fx = from.right;
  if (to.left > fx) {
    const tx = to.left;
    const bend = Math.max(16, (tx - fx) / 2);
    return path([fx, fy], [fx + bend, fy], [tx - bend, ty], [tx, ty]);
  }
  const tx = to.right;
  const out = Math.max(fx, tx) + 24;
  return path([fx, fy], [out, fy], [out, ty], [tx, ty]);
}

/**
 * Arrow-key navigation over the graph: up and down within a stage, left and
 * right to the nearest row of the neighbouring stage.
 */
export function neighbour(
  columns: Column[],
  current: { column: number; row: number },
  key: string,
) {
  const { column, row } = current;
  if (key === "ArrowDown")
    return { column, row: Math.min(row + 1, columns[column].jobs.length - 1) };
  if (key === "ArrowUp") return { column, row: Math.max(row - 1, 0) };
  if (key === "Home") return { column, row: 0 };
  if (key === "End") return { column, row: columns[column].jobs.length - 1 };
  if (key === "ArrowRight" || key === "ArrowLeft") {
    const next = column + (key === "ArrowRight" ? 1 : -1);
    if (next < 0 || next >= columns.length) return current;
    return { column: next, row: Math.min(row, columns[next].jobs.length - 1) };
  }
  return current;
}
