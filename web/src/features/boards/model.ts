import type { Models } from "@/lib/api/client";

export type Board = Models["Board"];
export type BoardList = Models["BoardList"];
export type BoardIssue = Models["BoardIssue"];

/** A page of a list's issues (`X-Next-Cursor` names the next one). */
export type IssuePage = { data: BoardIssue[]; next?: string };
export type ListPages = { pages: IssuePage[]; pageParams: unknown[] };

/** Where a card goes: `index` is its position in the target list afterwards. */
export type Placement = { from: number; to: number; index: number };

/** The `move`/`reorder` neighbours: the issue above (`before`) and below (`after`). */
export type Neighbours = {
  move_before_id: number | null;
  move_after_id: number | null;
};

export const listTitle = (list: BoardList) =>
  list.list_type === "backlog"
    ? "Open"
    : list.list_type === "closed"
      ? "Closed"
      : (list.label?.name ?? "Label");

/** Lists in board order: Open, label lists by position, Closed. */
export function orderLists(lists: BoardList[], board?: Board) {
  const rank = (list: BoardList) =>
    list.list_type === "backlog" ? -1 : list.list_type === "closed" ? 1e9 : 0;
  return lists
    .filter(
      (list) =>
        !(list.list_type === "backlog" && board?.hide_backlog_list) &&
        !(list.list_type === "closed" && board?.hide_closed_list),
    )
    .sort(
      (a, b) =>
        rank(a) - rank(b) ||
        (a.position ?? 0) - (b.position ?? 0) ||
        a.id - b.id,
    );
}

/** The neighbours of the card at `index` in the final order of a list. */
export function neighbours(final: BoardIssue[], index: number): Neighbours {
  return {
    move_before_id: final[index - 1]?.id ?? null,
    move_after_id: final[index + 1]?.id ?? null,
  };
}

/**
 * The card as it looks after the move, until the server answers: the server
 * swaps the source list's label for the target list's, and moving into or out
 * of Closed closes or reopens the issue.
 */
export function movedCard(
  card: BoardIssue,
  from: BoardList,
  to: BoardList,
): BoardIssue {
  if (from.id === to.id) return card;
  let labels = card.labels;
  if (from.list_type === "label" && from.label)
    labels = labels.filter((label) => label.id !== from.label?.id);
  if (
    to.list_type === "label" &&
    to.label &&
    !labels.some((label) => label.id === to.label?.id)
  )
    labels = [...labels, to.label];
  const state =
    to.list_type === "closed"
      ? "closed"
      : from.list_type === "closed"
        ? "opened"
        : card.state;
  return { ...card, labels, state };
}

/**
 * Moves the card `issue` from one list to a position in another (or the same)
 * list. Returns the new item arrays of the two lists and the neighbours to
 * send, or `undefined` when nothing changes.
 */
export function place(
  lists: Record<number, BoardIssue[]>,
  meta: Record<number, BoardList>,
  issue: number,
  { from, to, index }: Placement,
) {
  const source = lists[from] ?? [];
  const at = source.findIndex((card) => card.id === issue);
  const fromList = meta[from] as BoardList | undefined;
  const toList = meta[to] as BoardList | undefined;
  if (at < 0 || !fromList || !toList) return undefined;
  const card = source[at];
  const remaining = source.filter((_, i) => i !== at);
  const target =
    from === to
      ? remaining
      : (lists[to] ?? []).filter((other) => other.id !== issue);
  const position = Math.max(0, Math.min(index, target.length));
  if (from === to && position === at) return undefined;
  const moved = movedCard(card, fromList, toList);
  const final = [
    ...target.slice(0, position),
    moved,
    ...target.slice(position),
  ];
  return {
    lists: { ...lists, [from]: remaining, [to]: final },
    card: moved,
    neighbours: neighbours(final, position),
  };
}

/** Keyboard "Move" menu targets for the card at `index` of a list of `length`. */
export type Step = "top" | "up" | "down" | "bottom";
export function stepIndex(step: Step, index: number, length: number) {
  switch (step) {
    case "top":
      return 0;
    case "up":
      return Math.max(0, index - 1);
    case "down":
      return Math.min(length - 1, index + 1);
    case "bottom":
      return length - 1;
  }
}

/** All items of an infinite list. */
export const flatten = (data: ListPages | undefined) =>
  data?.pages.flatMap((page) => page.data) ?? [];

/**
 * Writes `items` back into the page structure: every page keeps its size
 * (so its cursor still follows the right card) and the last one absorbs the
 * difference.
 */
export function repage(data: ListPages, items: BoardIssue[]): ListPages {
  let offset = 0;
  const pages = data.pages.map((page, i) => {
    const last = i === data.pages.length - 1;
    const size = last ? items.length - offset : page.data.length;
    const slice = items.slice(offset, offset + Math.max(0, size));
    offset += slice.length;
    return { ...page, data: slice };
  });
  return { ...data, pages };
}

/** Board list filters (the issue list's, without state and sorting). */
export type BoardFilters = {
  search?: string;
  author?: string;
  assignee?: string;
  labels: string[];
  milestone?: string;
  confidential?: boolean;
};
const PRESENCE = new Set(["None", "Any"]);
export function boardQuery(filters: BoardFilters) {
  const assignee = filters.assignee;
  return {
    search: filters.search,
    author_username: filters.author,
    assignee_id: assignee && PRESENCE.has(assignee) ? assignee : undefined,
    assignee_username:
      assignee && !PRESENCE.has(assignee) ? assignee : undefined,
    labels: filters.labels.length ? filters.labels.join(",") : undefined,
    milestone: filters.milestone,
    confidential: filters.confidential,
  };
}

/** `group/project#12` → `group/project`. */
export const referencePath = (reference: string) =>
  reference.replace(/#\d+$/, "");
