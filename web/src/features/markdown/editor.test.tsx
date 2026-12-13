import { useState } from "react";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { MarkdownEditor } from "./editor";
import { format, MARKDOWN_LIMIT } from "./format";

afterEach(cleanup);

function Harness({
  initial = "",
  onSubmit,
}: {
  initial?: string;
  onSubmit?: () => void;
}) {
  const [value, setValue] = useState(initial);
  return (
    <MarkdownEditor
      label="Description"
      value={value}
      onChange={setValue}
      onSubmit={onSubmit}
    />
  );
}
const area = () => screen.getByLabelText<HTMLTextAreaElement>("Description");
function select(start: number, end: number) {
  area().focus();
  area().setSelectionRange(start, end);
}

it("wraps, unwraps and prefixes the selection", () => {
  expect(format("make it bold", 8, 12, "bold")).toEqual({
    from: 8,
    to: 12,
    insert: "**bold**",
    start: 10,
    end: 14,
  });
  expect(format("make **it**", 7, 9, "bold")).toMatchObject({
    from: 5,
    to: 11,
    insert: "it",
  });
  expect(format("x", 1, 1, "italic")).toMatchObject({
    insert: "__",
    start: 2,
    end: 2,
  });
  expect(format("a\nb", 0, 3, "code").insert).toBe("```\na\nb\n```");
  expect(format("see docs", 4, 8, "link")).toEqual({
    from: 4,
    to: 8,
    insert: "[docs](url)",
    start: 11,
    end: 14,
  });
  expect(format("one\ntwo", 1, 5, "numbered").insert).toBe("1. one\n2. two");
  expect(format("- [ ] a\n- [ ] b", 0, 15, "task").insert).toBe("a\nb");
  expect(format("- a", 0, 0, "bullet").insert).toBe("a");
  expect(format("quote me", 3, 3, "quote").insert).toBe("> quote me");
});

it("formats the selection from the toolbar and keyboard shortcuts", () => {
  render(<Harness initial="ship it today" />);
  select(5, 7);
  fireEvent.click(screen.getByRole("button", { name: /^Add bold text/ }));
  expect(area().value).toBe("ship **it** today");
  expect([area().selectionStart, area().selectionEnd]).toEqual([7, 9]);
  fireEvent.keyDown(area(), { key: "b", ctrlKey: true });
  expect(area().value).toBe("ship it today");
  select(0, 4);
  fireEvent.keyDown(area(), { key: "i", metaKey: true });
  expect(area().value).toBe("_ship_ it today");
  select(0, 0);
  fireEvent.click(screen.getByRole("button", { name: "Add a checklist" }));
  expect(area().value).toBe("- [ ] _ship_ it today");
  fireEvent.keyDown(area(), { key: "k", ctrlKey: true });
  expect(area().value).toBe("[- [ ] _ship_ it today](url)");
});

it("submits with Ctrl+Enter and reports oversize text", () => {
  const submit = vi.fn();
  render(
    <Harness initial={"a".repeat(MARKDOWN_LIMIT + 1)} onSubmit={submit} />,
  );
  fireEvent.keyDown(area(), { key: "Enter", ctrlKey: true });
  expect(submit).toHaveBeenCalledTimes(1);
  expect(area().getAttribute("aria-invalid")).toBe("true");
  expect(screen.getByText(/Too long: 100 KiB of 100 KiB/)).toBeDefined();
  fireEvent.change(area(), { target: { value: "short" } });
  expect(area().getAttribute("aria-invalid")).toBeNull();
  expect(screen.queryByText(/Too long/)).toBeNull();
});
