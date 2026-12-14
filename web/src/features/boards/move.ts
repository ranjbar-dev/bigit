"use client";
import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { describeFailure } from "@/features/shared/form";
import type { Owner } from "@/features/issues/queries";
import { ApiFailure } from "@/lib/api/client";
import { boardKeys, moveIssue, reorderIssue } from "./api";
import {
  flatten,
  listTitle,
  place,
  repage,
  type BoardFilters,
  type BoardIssue,
  type BoardList,
  type ListPages,
  type Placement,
} from "./model";

export const CONFLICT_MESSAGE =
  "The list changed while you moved the card. It was reloaded: try again.";

/**
 * Moves a card with an optimistic update: the card jumps at once, the server
 * call follows (`reorder` within a list, `move` across lists). A 409 (the
 * neighbours are no longer adjacent) reloads both lists and says so; any
 * other failure puts the cards back where they were.
 */
export async function moveCard(
  client: QueryClient,
  {
    owner,
    board,
    filters,
    lists,
  }: {
    owner: Owner;
    board: number;
    filters: BoardFilters;
    lists: BoardList[];
  },
  issue: number,
  placement: Placement,
): Promise<{
  status: "moved" | "unchanged" | "conflict" | "failed";
  message: string;
}> {
  const meta = Object.fromEntries(lists.map((list) => [list.id, list]));
  const fromKey = boardKeys.issues(owner, board, placement.from, filters);
  const toKey = boardKeys.issues(owner, board, placement.to, filters);
  const listsKey = boardKeys.lists(owner, board, filters);
  await Promise.all([
    client.cancelQueries({ queryKey: fromKey }),
    client.cancelQueries({ queryKey: toKey }),
  ]);
  const before = {
    from: client.getQueryData<ListPages>(fromKey),
    to: client.getQueryData<ListPages>(toKey),
    lists: client.getQueryData<BoardList[]>(listsKey),
  };
  const result = place(
    {
      [placement.to]: flatten(before.to),
      [placement.from]: flatten(before.from),
    },
    meta,
    issue,
    placement,
  );
  if (!result) return { status: "unchanged", message: "" };
  const empty: ListPages = { pages: [{ data: [] }], pageParams: [undefined] };
  const write = (
    key: readonly unknown[],
    data: ListPages | undefined,
    items: BoardIssue[],
  ) => {
    client.setQueryData<ListPages>(key, repage(data ?? empty, items));
  };
  write(fromKey, before.from, result.lists[placement.from]);
  if (placement.to !== placement.from)
    write(toKey, before.to, result.lists[placement.to]);
  const across = placement.from !== placement.to;
  if (across && before.lists)
    client.setQueryData<BoardList[]>(
      listsKey,
      before.lists.map((list) =>
        list.id === placement.from
          ? { ...list, issues_count: Math.max(0, list.issues_count - 1) }
          : list.id === placement.to
            ? { ...list, issues_count: list.issues_count + 1 }
            : list,
      ),
    );
  const card = result.card;
  const target = meta[placement.to];
  try {
    const updated = across
      ? await moveIssue(card.project_id, card.iid, {
          board_id: board,
          from_list_id: placement.from,
          to_list_id: placement.to,
          ...result.neighbours,
        })
      : await reorderIssue(card.project_id, card.iid, result.neighbours);
    const current = client.getQueryData<ListPages>(toKey);
    if (current)
      client.setQueryData<ListPages>(
        toKey,
        repage(
          current,
          flatten(current).map((item) =>
            item.id === updated.id ? updated : item,
          ),
        ),
      );
    return {
      status: "moved",
      message:
        "Moved " +
        card.reference +
        " to " +
        listTitle(target) +
        ", position " +
        String(placement.index + 1) +
        ".",
    };
  } catch (error) {
    if (error instanceof ApiFailure && error.status === 409) {
      toast.error(CONFLICT_MESSAGE);
      await Promise.all([
        client.invalidateQueries({ queryKey: fromKey }),
        client.invalidateQueries({ queryKey: toKey }),
      ]);
      return { status: "conflict", message: CONFLICT_MESSAGE };
    }
    if (before.from) client.setQueryData(fromKey, before.from);
    if (across) {
      if (before.to) client.setQueryData(toKey, before.to);
      else client.removeQueries({ queryKey: toKey, exact: true });
    }
    if (before.lists) client.setQueryData(listsKey, before.lists);
    const message = "The card couldn’t be moved. " + describeFailure(error);
    toast.error(message);
    return { status: "failed", message };
  } finally {
    if (across) void client.invalidateQueries({ queryKey: listsKey });
  }
}

export function useMoveCard(context: Parameters<typeof moveCard>[1]) {
  const client = useQueryClient();
  return (issue: number, placement: Placement) =>
    moveCard(client, context, issue, placement);
}
