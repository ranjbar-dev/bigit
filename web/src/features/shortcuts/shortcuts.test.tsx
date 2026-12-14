import { useState } from "react";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ShortcutsProvider, useShortcuts } from "./provider";
import {
  groupShortcuts,
  ignoredKey,
  isTypingTarget,
  SequenceMatcher,
  type Shortcut,
} from "./registry";

afterEach(() => {
  cleanup();
});

const make = (
  keys: string,
  run = vi.fn(),
  group: Shortcut["group"] = "Navigation",
): Shortcut => ({
  keys,
  description: keys,
  group,
  run,
});

describe("SequenceMatcher", () => {
  it("matches single keys and two-key sequences", () => {
    const issues = make("g i");
    const edit = make("e");
    const list = [issues, edit];
    const matcher = new SequenceMatcher(1000);
    expect(matcher.feed("e", 0, list)).toBe(edit);
    expect(matcher.feed("g", 10, list)).toBe("pending");
    expect(matcher.feed("i", 20, list)).toBe(issues);
    expect(matcher.feed("i", 30, list)).toBeUndefined();
  });
  it("drops a sequence after the timeout", () => {
    const issues = make("g i");
    const matcher = new SequenceMatcher(1000);
    expect(matcher.feed("g", 0, [issues])).toBe("pending");
    expect(matcher.feed("i", 1500, [issues])).toBeUndefined();
  });
  it("starts over with the key that broke a sequence", () => {
    const issues = make("g i");
    const edit = make("e");
    const matcher = new SequenceMatcher(1000);
    matcher.feed("g", 0, [issues, edit]);
    expect(matcher.feed("e", 10, [issues, edit])).toBe(edit);
  });
  it("lets the shortcut registered last win a conflict", () => {
    const global = make("g i");
    const page = make("g i");
    const matcher = new SequenceMatcher();
    matcher.feed("g", 0, [global, page]);
    expect(matcher.feed("i", 1, [global, page])).toBe(page);
    expect(groupShortcuts([global, page])[0].shortcuts).toEqual([page]);
  });
});

describe("typing targets and modifiers", () => {
  it("ignores keys typed into fields and editors", () => {
    const host = document.createElement("div");
    host.innerHTML =
      '<input id="i"><textarea id="t"></textarea><select id="s"></select>' +
      '<div contenteditable="true"><span id="ce">x</span></div>' +
      '<div class="cm-editor"><div id="cm">code</div></div>' +
      '<div role="textbox" id="rt"></div><button id="b">ok</button>';
    document.body.append(host);
    for (const id of ["i", "t", "s", "ce", "cm", "rt"])
      expect(isTypingTarget(document.getElementById(id))).toBe(true);
    expect(isTypingTarget(document.getElementById("b"))).toBe(false);
    expect(isTypingTarget(document)).toBe(false);
    host.remove();
  });
  it("ignores keys with Ctrl, Alt or ⌘, held keys and composition", () => {
    const base = {
      key: "i",
      ctrlKey: false,
      metaKey: false,
      altKey: false,
      isComposing: false,
      repeat: false,
    };
    expect(ignoredKey(base)).toBe(false);
    expect(ignoredKey({ ...base, key: "?" })).toBe(false);
    expect(ignoredKey({ ...base, ctrlKey: true })).toBe(true);
    expect(ignoredKey({ ...base, metaKey: true })).toBe(true);
    expect(ignoredKey({ ...base, altKey: true })).toBe(true);
    expect(ignoredKey({ ...base, repeat: true })).toBe(true);
    expect(ignoredKey({ ...base, isComposing: true })).toBe(true);
  });
});

function Page({
  run,
  label = "Go to issues",
}: {
  run: () => void;
  label?: string;
}) {
  useShortcuts([
    { keys: "g i", description: label, group: "Project", run },
    { keys: "/", description: "Search", group: "Global", run },
    { keys: "s", description: "Search", group: "Global", run },
  ]);
  return (
    <div>
      <input aria-label="Title" />
      <textarea aria-label="Comment" />
    </div>
  );
}

function Toggle({ run }: { run: () => void }) {
  const [shown, setShown] = useState(true);
  return (
    <>
      <button
        type="button"
        onClick={() => {
          setShown(false);
        }}
      >
        Leave
      </button>
      {shown && <Page run={run} />}
    </>
  );
}

const press = (key: string, target: Element = document.body, extra = {}) => {
  fireEvent.keyDown(target, { key, ...extra });
};

describe("provider", () => {
  it("runs `g i` from the page, never while typing or with modifiers", () => {
    const run = vi.fn();
    render(
      <ShortcutsProvider>
        <Page run={run} />
      </ShortcutsProvider>,
    );
    press("g");
    press("i");
    expect(run).toHaveBeenCalledOnce();
    press("g", screen.getByLabelText("Title"));
    press("i", screen.getByLabelText("Title"));
    press("g", screen.getByLabelText("Comment"));
    press("i", screen.getByLabelText("Comment"));
    press("g", document.body, { ctrlKey: true });
    press("i", document.body, { ctrlKey: true });
    press("g", document.body, { altKey: true });
    press("i");
    expect(run).toHaveBeenCalledOnce();
  });

  it("drops a page's shortcuts when the page goes away", () => {
    const run = vi.fn();
    render(
      <ShortcutsProvider>
        <Toggle run={run} />
      </ShortcutsProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Leave" }));
    press("g");
    press("i");
    expect(run).not.toHaveBeenCalled();
  });

  it("opens the help dialog with `?`, listing this page's shortcuts by group", async () => {
    render(
      <ShortcutsProvider>
        <Page run={vi.fn()} label="Go to the project’s issues" />
      </ShortcutsProvider>,
    );
    press("?", document.body, { shiftKey: true });
    const dialog = await screen.findByRole("dialog", {
      name: "Keyboard shortcuts",
    });
    const project = within(dialog).getByRole("region", { name: "Project" });
    expect(project.textContent).toContain("Go to the project’s issues");
    expect(project.textContent).toMatch(/g\s*then\s*i/);
    expect(
      within(dialog).getByRole("region", { name: "Global" }).textContent,
    ).toContain("Show keyboard shortcuts");
    // Alternatives share one row.
    const search = within(dialog)
      .getAllByRole("term")
      .filter((term) => term.textContent === "Search");
    expect(search).toHaveLength(1);
    expect(search[0].nextElementSibling?.textContent).toMatch(/\/\s*or\s*s/);
    expect(
      within(dialog)
        .getByRole("link", { name: "All keyboard shortcuts" })
        .getAttribute("href"),
    ).toBe("/-/help/keyboard-shortcuts");
    // Shortcuts are off while the dialog is open, and Esc closes it.
    press("?");
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
  });

  it("does not open the help dialog from the comment editor", () => {
    render(
      <ShortcutsProvider>
        <Page run={vi.fn()} />
      </ShortcutsProvider>,
    );
    act(() => {
      press("?", screen.getByLabelText("Comment"), { shiftKey: true });
    });
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});
