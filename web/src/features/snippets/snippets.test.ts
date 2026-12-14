import { describe, expect, it } from "vitest";
import { canManage, fileActions, fileProblem, type EditorFile } from "./model";

const file = (extra: Partial<EditorFile> & { path: string }): EditorFile => ({
  key: extra.path,
  content: "",
  ...extra,
});

describe("snippet file actions", () => {
  it("creates every file of a new snippet", () => {
    expect(
      fileActions([file({ path: "a.rs", content: "fn main() {}" })], []),
    ).toEqual([
      { action: "create", file_path: "a.rs", content: "fn main() {}" },
    ]);
  });

  it("diffs the edited files against the saved ones", () => {
    const files = [
      // unchanged: no action
      file({ path: "keep.md", original: "keep.md", content: "x", saved: "x" }),
      // changed content: update
      file({
        path: "edit.md",
        original: "edit.md",
        content: "new",
        saved: "old",
      }),
      // renamed: move with its content
      file({
        path: "renamed.md",
        original: "old.md",
        content: "c",
        saved: "c",
      }),
      // added
      file({ path: "gone.md", content: "takes a freed name" }),
    ];
    const actions = fileActions(files, [
      "keep.md",
      "edit.md",
      "old.md",
      "gone.md",
    ]);
    expect(actions).toEqual([
      { action: "delete", file_path: "gone.md" },
      {
        action: "move",
        file_path: "renamed.md",
        previous_path: "old.md",
        content: "c",
      },
      { action: "update", file_path: "edit.md", content: "new" },
      { action: "create", file_path: "gone.md", content: "takes a freed name" },
    ]);
  });

  it("never sends content that was not loaded", () => {
    const actions = fileActions(
      [
        file({ path: "b.txt", original: "a.txt" }),
        file({ path: "c.txt", original: "c.txt" }),
      ],
      ["a.txt", "c.txt"],
    );
    expect(actions).toEqual([
      { action: "move", file_path: "b.txt", previous_path: "a.txt" },
    ]);
  });

  it("checks names, duplicates, counts and sizes", () => {
    expect(fileProblem([])).toMatch(/at least one file/);
    expect(fileProblem([file({ path: " " })])).toMatch(/needs a name/);
    expect(fileProblem([file({ path: "a/b" })])).toMatch(/slashes/);
    expect(fileProblem([file({ path: ".." })])).toMatch(/not a valid/);
    expect(fileProblem([file({ path: "a" }), file({ path: "a" })])).toMatch(
      /Two files/,
    );
    expect(
      fileProblem(
        Array.from({ length: 11 }, (_, i) => file({ path: String(i) })),
      ),
    ).toMatch(/at most 10/);
    expect(
      fileProblem([
        file({ path: "big", content: "x".repeat(1024 * 1024 + 1) }),
      ]),
    ).toMatch(/larger than 1 MiB/);
    expect(
      fileProblem([file({ path: "ok.txt", content: "fine" })]),
    ).toBeUndefined();
  });

  it("lets authors and project maintainers manage snippets", () => {
    const snippet = { author: { id: 1 }, project_id: 7 } as Parameters<
      typeof canManage
    >[0];
    expect(canManage(snippet, 1)).toBe(true);
    expect(canManage(snippet, 2)).toBe(false);
    expect(canManage(snippet, 2, { access_level: 40, archived: false })).toBe(
      true,
    );
    expect(canManage(snippet, 2, { access_level: 30, archived: false })).toBe(
      false,
    );
    expect(canManage(snippet, 1, { access_level: 50, archived: true })).toBe(
      false,
    );
  });
});
