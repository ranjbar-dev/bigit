import { describe, expect, it } from "vitest";
import type { Models } from "@/lib/api/client";
import { todoAction, todoHref } from "./todos";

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
