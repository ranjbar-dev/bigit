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
import { snoozeUntil, snoozeUntilDate } from "./snooze";

let search = "";
const replace = vi.hoisted(() => vi.fn());
vi.mock("next/navigation", () => ({
  usePathname: () => "/dashboard/todos",
  useSearchParams: () => new URLSearchParams(search),
  useRouter: () => ({ push: vi.fn(), replace }),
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
  const mrTodo = {
    id: 5,
    action_name: "assigned",
    state: "done",
    created_at: "2026-01-01T00:00:00Z",
    author: { id: 2, username: "ana", name: "Ana" },
    project: { id: 3, full_path: "g/p" },
    target_type: "mr",
    target: { id: 40, iid: 4, title: "Fix", state: "merged" },
    note_id: null,
  };
  const personal = {
    id: 6,
    action_name: "personal",
    state: "pending",
    created_at: "2026-01-01T00:00:00Z",
    author: { id: 1, username: "me", name: "Me" },
    project: null,
    target_type: "personal",
    target: null,
    note_id: null,
    title: "Call the bank",
    description: "Ask about fees",
    due_date: "2020-01-05",
  };
  const serve = (todos: unknown[]) =>
    vi
      .spyOn(api, "GET")
      .mockImplementation(((path: string) =>
        reply(
          path === "/api/v1/todos"
            ? todos
            : path === "/api/v1/todos/count"
              ? { pending: 0 }
              : path === "/api/v1/projects"
                ? [{ id: 3, full_path: "g/p" }]
                : { id: 1 },
        )) as never);

  it("restores a done to-do", async () => {
    search = "state=done";
    serve([mrTodo]);
    const post = vi
      .spyOn(api, "POST")
      .mockImplementation((() => reply({ updated: 1 })) as never);
    show(<TodosPage />);
    fireEvent.click(
      await screen.findByRole("button", { name: "Restore: Fix" }),
    );
    expect(screen.getByText("Merged")).toBeTruthy();
    await waitFor(() => {
      expect(post).toHaveBeenCalledWith("/api/v1/todos/bulk", {
        body: { ids: [5], action: "restore", snoozed_until: null },
      });
    });
  });

  it("shows a personal to-do with its notes and overdue date", async () => {
    serve([personal]);
    show(<TodosPage />);
    expect(await screen.findByText("Call the bank")).toBeTruthy();
    expect(screen.getByText("Ask about fees")).toBeTruthy();
    expect(screen.getByText(/Overdue:/)).toBeTruthy();
    expect(screen.queryByRole("link", { name: "Call the bank" })).toBeNull();
  });

  it("marks selected to-dos as done in one request", async () => {
    serve([{ ...mrTodo, state: "pending" }, personal]);
    const post = vi
      .spyOn(api, "POST")
      .mockImplementation((() => reply({ updated: 2 })) as never);
    show(<TodosPage />);
    fireEvent.click(
      await screen.findByRole("checkbox", {
        name: "Select all to-dos on this page",
      }),
    );
    expect(screen.getByText("2 selected")).toBeTruthy();
    fireEvent.click(
      screen.getByRole("button", { name: "Mark selected as done" }),
    );
    await waitFor(() => {
      expect(post).toHaveBeenCalledWith("/api/v1/todos/bulk", {
        body: { ids: [5, 6], action: "done", snoozed_until: null },
      });
    });
  });

  it("adds a personal to-do from New to-do", async () => {
    serve([]);
    const post = vi
      .spyOn(api, "POST")
      .mockImplementation((() => reply({ ...personal, id: 9 })) as never);
    show(<TodosPage />);
    fireEvent.click(await screen.findByRole("button", { name: "New to-do" }));
    fireEvent.change(await screen.findByLabelText("Title"), {
      target: { value: "Write the report" },
    });
    fireEvent.change(screen.getByLabelText("Due date"), {
      target: { value: "2027-02-01" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Add to-do" }));
    await waitFor(() => {
      expect(post).toHaveBeenCalledWith("/api/v1/todos", {
        body: {
          title: "Write the report",
          description: null,
          due_date: "2027-02-01",
          project_id: null,
        },
      });
    });
  });

  it("keeps filters in the URL", async () => {
    replace.mockClear();
    search = "state=snoozed";
    const get = serve([]);
    show(<TodosPage />);
    expect(await screen.findByText("No snoozed to-dos")).toBeTruthy();
    const calls = get.mock.calls as unknown as [string, unknown][];
    const call = calls.find(([path]) => path === "/api/v1/todos");
    expect(JSON.stringify(call?.[1])).toContain('"state":"snoozed"');
    fireEvent.change(screen.getByLabelText("Type"), {
      target: { value: "personal" },
    });
    expect(replace).toHaveBeenCalledWith(
      "/dashboard/todos?state=snoozed&type=personal",
    );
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

describe("snooze times", () => {
  it("ends an hour later, tomorrow at 8:00 or next Monday at 8:00", () => {
    const now = new Date(2026, 11, 17, 15, 30); // a Thursday
    expect(snoozeUntil("hour", now)).toBe(
      new Date(2026, 11, 17, 16, 30).toISOString(),
    );
    expect(snoozeUntil("tomorrow", now)).toBe(
      new Date(2026, 11, 18, 8).toISOString(),
    );
    expect(snoozeUntil("week", now)).toBe(
      new Date(2026, 11, 21, 8).toISOString(),
    );
    expect(snoozeUntilDate("2027-01-02")).toBe(
      new Date(2027, 0, 2, 8).toISOString(),
    );
    expect(snoozeUntilDate("soon")).toBeUndefined();
  });
});

describe("to-do links", () => {
  it("has no link for a personal to-do", () => {
    expect(
      todoHref({
        id: 1,
        action_name: "personal",
        state: "pending",
        created_at: "2026-01-01T00:00:00Z",
        author: { id: 2, username: "ana", name: "Ana" },
        project: null,
        target_type: "personal",
        target: null,
        note_id: null,
        title: "Mine",
      } satisfies Models["Todo"]),
    ).toBeUndefined();
  });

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
