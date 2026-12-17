// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api, type Models } from "@/lib/api/client";
import { TodosPage, todoAction, todoHref, todoSummary } from "./todos";
import { TodoToggle } from "./toggle";

let search = "";
vi.mock("next/navigation", () => ({
  usePathname: () => "/dashboard/todos",
  useSearchParams: () => new URLSearchParams(search),
  useRouter: () => ({ push: vi.fn(), replace: vi.fn() }),
}));
vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  search = "";
});
const show = (node: ReactNode) =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      {node}
    </QueryClientProvider>,
  );
const reply = (data?: unknown) =>
  Promise.resolve({
    response: new Response(null, { status: data === undefined ? 204 : 200 }),
    data,
  });

describe("to-do summaries", () => {
  const author = { id: 2, username: "ana", name: "Ana" };
  it.each([
    ["assigned", 1, "Ana", "assigned you"],
    ["assigned", 2, "You", "assigned yourself"],
    ["marked", 2, "You", "added a to-do for"],
    ["build_failed", 2, "", "The pipeline failed in"],
  ])("%s read by %i", (action_name, me, who, what) => {
    expect(todoSummary({ action_name, author }, me)).toEqual({ who, what });
  });
});

describe("to-do page and button", () => {
  it("restores a done to-do", async () => {
    search = "state=done";
    vi.spyOn(api, "GET").mockImplementation(((path: string) =>
      reply(
        path === "/api/v1/todos"
          ? [
              {
                id: 5,
                action_name: "assigned",
                state: "done",
                created_at: "2026-01-01T00:00:00Z",
                author: { id: 2, username: "ana", name: "Ana" },
                project: { id: 3, full_path: "g/p" },
                target_type: "mr",
                target: { id: 40, iid: 4, title: "Fix", state: "merged" },
                note_id: null,
              },
            ]
          : path === "/api/v1/todos/count"
            ? { pending: 0 }
            : { id: 1 },
      )) as never);
    const post = vi
      .spyOn(api, "POST")
      .mockImplementation((() => reply()) as never);
    show(<TodosPage />);
    fireEvent.click(
      await screen.findByRole("button", { name: "Restore: Fix" }),
    );
    expect(screen.getByText("Merged")).toBeTruthy();
    await waitFor(() => {
      expect(post).toHaveBeenCalledWith("/api/v1/todos/{id}/restore", {
        params: { path: { id: 5 } },
      });
    });
  });

  it("adds a to-do from the sidebar", async () => {
    let pending = false;
    vi.spyOn(api, "GET").mockImplementation((() =>
      reply({ pending })) as never);
    vi.spyOn(api, "POST").mockImplementation((() => {
      pending = true;
      return reply({ pending });
    }) as never);
    show(<TodoToggle project={3} kind="issues" iid={4} />);
    const add = await screen.findByRole("button", { name: "Add a to-do item" });
    await waitFor(() => {
      expect(add.hasAttribute("disabled")).toBe(false);
    });
    fireEvent.click(add);
    expect(
      await screen.findByRole("button", { name: "Mark as done" }),
    ).toBeTruthy();
  });
});

describe("to-do actions", () => {
  it.each([
    ["assigned", "assigned you"],
    ["mentioned", "mentioned you on"],
    ["directly_addressed", "mentioned you on"],
    ["review_requested", "requested a review of"],
    ["approval_required", "set you as an approver for"],
    ["build_failed", "had a failed pipeline on"],
    ["marked", "added a to-do for"],
    ["unmergeable", "can’t merge"],
  ])("labels %s", (action, label) => {
    expect(todoAction(action)).toBe(label);
  });

  it("falls back for unknown or inherited names", () => {
    expect(todoAction("something_new")).toBe("updated");
    expect(todoAction("toString")).toBe("updated");
  });
});

describe("to-do links", () => {
  it("points at a merge request note", () => {
    expect(
      todoHref({
        id: 1,
        action_name: "review_requested",
        state: "pending",
        created_at: "2026-01-01T00:00:00Z",
        author: { id: 2, username: "ana", name: "Ana" },
        project: { id: 3, full_path: "g/p" },
        target_type: "mr",
        target: { id: 40, iid: 4, title: "Fix", state: "opened" },
        note_id: 9,
      } satisfies Models["Todo"]),
    ).toBe("/g/p/-/merge_requests/4#note_9");
  });
});
