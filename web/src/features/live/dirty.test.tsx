import { describe, expect, it } from "vitest";
import { act, render } from "@testing-library/react";
import { useUnsavedChanges } from "@/features/markdown/unsaved";
import { pageDirty } from "./dirty";

function Draft({ dirty }: { dirty: boolean }) {
  useUnsavedChanges(dirty);
  return null;
}

describe("pageDirty", () => {
  it("sees typing in progress, not search boxes or buttons", () => {
    const { container } = render(
      <form>
        <input name="name" defaultValue="App" />
        <textarea name="description" defaultValue="Text" />
        <select name="visibility" defaultValue="private">
          <option value="private">Private</option>
          <option value="internal">Internal</option>
        </select>
        <input type="checkbox" name="lfs" defaultChecked />
        <input type="search" name="q" />
        <div role="search">
          <input name="filter" />
        </div>
        <input name="ignored" data-live-ignore />
        <input name="locked" readOnly />
        <button type="submit">Save</button>
      </form>,
    );
    const focus = (selector: string) => {
      container.querySelector<HTMLElement>(selector)?.focus();
    };
    expect(pageDirty(container)).toBe(false);
    for (const quiet of [
      "[name=q]",
      "[name=filter]",
      "[name=ignored]",
      "[name=locked]",
      "[name=lfs]",
      "button",
    ]) {
      focus(quiet);
      expect(pageDirty(container), quiet).toBe(false);
    }
    for (const typing of [
      "[name=name]",
      "[name=description]",
      "[name=visibility]",
    ]) {
      focus(typing);
      expect(pageDirty(container), typing).toBe(true);
    }
    // Focus outside the page's main area does not count.
    expect(pageDirty(document.createElement("div"))).toBe(false);
  });

  it("sees registered drafts (editors, comment boxes)", () => {
    const view = render(<Draft dirty={false} />);
    expect(pageDirty(null)).toBe(false);
    act(() => {
      view.rerender(<Draft dirty />);
    });
    expect(pageDirty(null)).toBe(true);
    view.unmount();
    expect(pageDirty(null)).toBe(false);
  });
});
