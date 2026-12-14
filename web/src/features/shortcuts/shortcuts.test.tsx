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
import { useEditShortcut, useNavigationShortcuts } from "./pages";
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

function Project({ repository }: { repository: boolean }) {
  useNavigationShortcuts({
    signedIn: true,
    openSearch: vi.fn(),
    project: {
      full_path: "eng/web",
      default_branch: "main",
      issues: true,
      mergeRequests: repository,
      repository,
    },
  });
  return null;
}

function WikiPage({ canEdit }: { canEdit: boolean }) {
  useEditShortcut("Edit the wiki page", "Wiki", canEdit);
  return canEdit ? (
    <a href="#edit" data-shortcut="edit">
      Edit
    </a>
  ) : null;
}

describe("page shortcuts", () => {
  async function help() {
    press("?", document.body, { shiftKey: true });
    return screen.findByRole("dialog", { name: "Keyboard shortcuts" });
  }

  it("lists the boards, wiki, snippets and releases chords", async () => {
    render(
      <ShortcutsProvider>
        <Project repository />
      </ShortcutsProvider>,
    );
    const project = within(await help()).getByRole("region", {
      name: "Project",
    }).textContent;
    for (const description of [
      "Go to the issue boards",
      "Go to the wiki",
      "Go to the snippets",
      "Go to the releases",
    ])
      expect(project).toContain(description);
  });

  it("leaves out snippets and releases without repository access", async () => {
    render(
      <ShortcutsProvider>
        <Project repository={false} />
      </ShortcutsProvider>,
    );
    const project = within(await help()).getByRole("region", {
      name: "Project",
    }).textContent;
    expect(project).toContain("Go to the wiki");
    expect(project).not.toContain("Go to the snippets");
    expect(project).not.toContain("Go to the releases");
  });

  it("`e` follows the page's Edit control, only when there is one", async () => {
    const clicked = vi.fn();
    const { unmount } = render(
      <ShortcutsProvider>
        <WikiPage canEdit />
      </ShortcutsProvider>,
    );
    screen
      .getByRole("link", { name: "Edit" })
      .addEventListener("click", (e) => {
        e.preventDefault();
        clicked();
      });
    press("e");
    expect(clicked).toHaveBeenCalledOnce();
    expect(
      within(await help()).getByRole("region", { name: "Wiki" }).textContent,
    ).toContain("Edit the wiki page");
    unmount();
    render(
      <ShortcutsProvider>
        <WikiPage canEdit={false} />
      </ShortcutsProvider>,
    );
    expect(
      within(await help()).queryByRole("region", { name: "Wiki" }),
    ).toBeNull();
  });
});
