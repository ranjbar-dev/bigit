import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { DndContext } from "@dnd-kit/core";
import { SortableContext } from "@dnd-kit/sortable";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { toast } from "sonner";
import { api } from "@/lib/api/client";
import type { Project } from "@/features/issues/model";
import type { Owner } from "@/features/issues/queries";
import { boardKeys } from "./api";
import { Card } from "./boards";
import {
  flatten,
  movedCard,
  neighbours,
  orderLists,
  place,
  repage,
  stepIndex,
  type BoardIssue,
  type BoardList,
  type ListPages,
} from "./model";
import { CONFLICT_MESSAGE, moveCard } from "./move";

vi.mock("next/navigation", () => ({
  usePathname: () => "/eng/web/-/boards/1",
  useSearchParams: () => new URLSearchParams(),
  useRouter: () => ({ push: vi.fn(), replace: vi.fn() }),
}));
vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const label = (id: number, name: string) => ({
  id,
  name,
  color: "#336699",
  text_color: "#ffffff",
  description: "",
});
const doing = label(11, "Doing");
const review = label(12, "Review");

const list = (
  id: number,
  list_type: string,
  extra: Partial<BoardList> = {},
): BoardList => ({ id, board_id: 1, list_type, issues_count: 0, ...extra });
const backlog = list(1, "backlog");
const doingList = list(2, "label", { label: doing, position: 0 });
const reviewList = list(3, "label", { label: review, position: 1 });
const closed = list(4, "closed");
const meta = { 1: backlog, 2: doingList, 3: reviewList, 4: closed };

const card = (id: number, extra: Partial<BoardIssue> = {}): BoardIssue => ({
  id,
  iid: id,
  project_id: 7,
  title: "Issue " + String(id),
  state: "opened",
  confidential: false,
  labels: [],
  assignees: [],
  reference: "eng/web#" + String(id),
  user_notes_count: 0,
  created_at: "2026-01-01T00:00:00Z",
  updated_at: "2026-01-01T00:00:00Z",
  ...extra,
});

describe("board model", () => {
  it("orders lists Open, label lists by position, Closed and hides lists", () => {
    const lists = [closed, reviewList, backlog, doingList];
    expect(orderLists(lists).map((l) => l.id)).toEqual([1, 2, 3, 4]);
    const board = {
      id: 1,
      name: "Dev",
      hide_backlog_list: true,
      hide_closed_list: true,
      lists: [],
    };
    expect(orderLists(lists, board).map((l) => l.id)).toEqual([2, 3]);
  });

  it("computes the neighbours of the card in its final place", () => {
    const final = [card(1), card(2), card(3)];
    expect(neighbours(final, 0)).toEqual({
      move_before_id: null,
      move_after_id: 2,
    });
    expect(neighbours(final, 1)).toEqual({
      move_before_id: 1,
      move_after_id: 3,
    });
    expect(neighbours(final, 2)).toEqual({
      move_before_id: 2,
      move_after_id: null,
    });
  });

  it("reorders within a list and reports the new neighbours", () => {
    const lists = { 2: [card(1), card(2), card(3)] };
    const result = place(lists, meta, 1, { from: 2, to: 2, index: 2 });
    expect(result?.lists[2].map((c) => c.id)).toEqual([2, 3, 1]);
    expect(result?.neighbours).toEqual({
      move_before_id: 3,
      move_after_id: null,
    });
    // Dropping a card where it already is changes nothing.
    expect(place(lists, meta, 2, { from: 2, to: 2, index: 1 })).toBeUndefined();
  });

  it("swaps the list label and closes or reopens across lists", () => {
    const issue = card(5, { labels: [doing] });
    const toReview = movedCard(issue, doingList, reviewList);
    expect(toReview.labels.map((l) => l.name)).toEqual(["Review"]);
    const toClosed = movedCard(issue, doingList, closed);
    expect(toClosed.state).toBe("closed");
    expect(toClosed.labels).toEqual([]);
    expect(movedCard(card(6, { state: "closed" }), closed, backlog).state).toBe(
      "opened",
    );

    const lists = { 2: [issue, card(6)], 3: [card(7), card(8)] };
    const result = place(lists, meta, 5, { from: 2, to: 3, index: 1 });
    expect(result?.lists[2].map((c) => c.id)).toEqual([6]);
    expect(result?.lists[3].map((c) => c.id)).toEqual([7, 5, 8]);
    expect(result?.neighbours).toEqual({ move_before_id: 7, move_after_id: 8 });
    expect(result?.card.labels.map((l) => l.name)).toEqual(["Review"]);
  });

  it("maps keyboard steps to indexes", () => {
    expect(stepIndex("top", 3, 5)).toBe(0);
    expect(stepIndex("up", 0, 5)).toBe(0);
    expect(stepIndex("up", 3, 5)).toBe(2);
    expect(stepIndex("down", 4, 5)).toBe(4);
    expect(stepIndex("bottom", 1, 5)).toBe(4);
  });

  it("keeps page sizes when writing items back", () => {
    const data: ListPages = {
      pages: [{ data: [card(1), card(2)], next: "2" }, { data: [card(3)] }],
      pageParams: [undefined, "2"],
    };
    const next = repage(data, [card(9), card(1), card(2), card(3)]);
    expect(next.pages.map((p) => p.data.map((c) => c.id))).toEqual([
      [9, 1],
      [2, 3],
    ]);
    expect(next.pages[0].next).toBe("2");
  });
});

describe("optimistic moves", () => {
  const project = { id: 7, full_path: "eng/web" } as Project;
  const owner: Owner = { kind: "project", item: project };
  const filters = { labels: [] };
  const lists = [backlog, doingList, reviewList, closed];
  function seed() {
    const client = new QueryClient();
    const pages = (items: BoardIssue[]): ListPages => ({
      pages: [{ data: items }],
      pageParams: [undefined],
    });
    client.setQueryData(
      boardKeys.issues(owner, 1, 2, filters),
      pages([card(5, { labels: [doing] }), card(6)]),
    );
    client.setQueryData(
      boardKeys.issues(owner, 1, 3, filters),
      pages([card(7), card(8)]),
    );
    client.setQueryData(boardKeys.lists(owner, 1, filters), [
      backlog,
      { ...doingList, issues_count: 2 },
      { ...reviewList, issues_count: 2 },
      closed,
    ]);
    return client;
  }
  const ids = (client: QueryClient, list: number) =>
    flatten(
      client.getQueryData<ListPages>(boardKeys.issues(owner, 1, list, filters)),
    ).map((c) => c.id);

  it("moves at once and sends the neighbours to the server", async () => {
    const client = seed();
    const post = vi.spyOn(api, "POST").mockResolvedValue({
      response: new Response(null, { status: 200 }),
      data: card(5, { labels: [review] }),
    });
    const result = await moveCard(
      client,
      { owner, board: 1, filters, lists },
      5,
      { from: 2, to: 3, index: 1 },
    );
    expect(result.status).toBe("moved");
    expect(post).toHaveBeenCalledWith(
      "/api/v1/projects/{id}/issues/{iid}/move",
      expect.objectContaining({
        body: {
          board_id: 1,
          from_list_id: 2,
          to_list_id: 3,
          move_before_id: 7,
          move_after_id: 8,
        },
      }),
    );
    expect(ids(client, 2)).toEqual([6]);
    expect(ids(client, 3)).toEqual([7, 5, 8]);
  });

  it("reorders within a list through the reorder endpoint", async () => {
    const client = seed();
    const put = vi.spyOn(api, "PUT").mockResolvedValue({
      response: new Response(null, { status: 200 }),
      data: card(5),
    });
    await moveCard(client, { owner, board: 1, filters, lists }, 5, {
      from: 2,
      to: 2,
      index: 1,
    });
    expect(put).toHaveBeenCalledWith(
      "/api/v1/projects/{id}/issues/{iid}/reorder",
      expect.objectContaining({
        body: { move_before_id: 6, move_after_id: null },
      }),
    );
    expect(ids(client, 2)).toEqual([6, 5]);
  });

  it("reloads both lists and says so on a 409", async () => {
    const client = seed();
    const invalidate = vi.spyOn(client, "invalidateQueries");
    vi.spyOn(api, "POST").mockResolvedValue({
      response: new Response(null, { status: 409 }),
      error: { detail: "not adjacent" },
    });
    const result = await moveCard(
      client,
      { owner, board: 1, filters, lists },
      5,
      { from: 2, to: 3, index: 0 },
    );
    expect(result.status).toBe("conflict");
    expect(toast.error).toHaveBeenCalledWith(CONFLICT_MESSAGE);
    const keys = invalidate.mock.calls.map(([filter]) => filter?.queryKey);
    expect(keys).toContainEqual(boardKeys.issues(owner, 1, 2, filters));
    expect(keys).toContainEqual(boardKeys.issues(owner, 1, 3, filters));
  });

  it("puts the cards back on other failures", async () => {
    const client = seed();
    vi.spyOn(api, "POST").mockResolvedValue({
      response: new Response(null, { status: 500 }),
      error: {},
    });
    const result = await moveCard(
      client,
      { owner, board: 1, filters, lists },
      5,
      { from: 2, to: 3, index: 0 },
    );
    expect(result.status).toBe("failed");
    expect(ids(client, 2)).toEqual([5, 6]);
    expect(ids(client, 3)).toEqual([7, 8]);
    const counts = client
      .getQueryData<BoardList[]>(boardKeys.lists(owner, 1, filters))
      ?.map((l) => l.issues_count);
    expect(counts).toEqual([0, 2, 2, 0]);
  });
});

describe("keyboard move menu", () => {
  function mount(index: number, onMove = vi.fn()) {
    render(
      <QueryClientProvider client={new QueryClient()}>
        <DndContext>
          <SortableContext items={["card:2:5"]}>
            <ul>
              <Card
                issue={card(5, { labels: [doing] })}
                list={doingList}
                lists={[backlog, doingList, reviewList, closed]}
                index={index}
                length={3}
                group={false}
                canMove
                onMove={onMove}
              />
            </ul>
          </SortableContext>
        </DndContext>
      </QueryClientProvider>,
    );
    fireEvent.keyDown(
      screen.getByRole("button", { name: "Move issue eng/web#5" }),
      { key: "Enter" },
    );
    return { onMove, menu: screen.getByRole("menu") };
  }

  it("moves within the list and to other lists", () => {
    const { onMove, menu } = mount(1);
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Move down" }));
    expect(onMove).toHaveBeenCalledWith(5, { from: 2, to: 2, index: 2 });
    cleanup();
    const second = mount(1);
    fireEvent.click(
      within(second.menu).getByRole("menuitem", { name: "Closed" }),
    );
    expect(second.onMove).toHaveBeenCalledWith(5, { from: 2, to: 4, index: 0 });
  });

  it("disables steps past the ends and leaves out the current list", () => {
    const { menu } = mount(0);
    for (const name of ["Move to top", "Move up"])
      expect(
        within(menu)
          .getByRole("menuitem", { name })
          .getAttribute("aria-disabled"),
      ).toBe("true");
    expect(
      within(menu)
        .getByRole("menuitem", { name: "Move down" })
        .getAttribute("aria-disabled"),
    ).toBeNull();
    expect(within(menu).queryByRole("menuitem", { name: "Doing" })).toBeNull();
    within(menu).getByRole("menuitem", { name: "Open" });
  });
});
