import { afterEach, describe, expect, it, vi } from "vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { api } from "@/lib/api/client";
import { matchRefs, RefField, RefSelector } from "./ref-selector";

const project = { id: 19, full_path: "group/release", default_branch: "main" };
const ref = (name: string, extra: object = {}) => ({
  name,
  target: "a".repeat(40),
  default: false,
  protected: false,
  ...extra,
});
const BRANCHES = [
  ref("feature/login"),
  ref("main", { default: true, protected: true }),
  ref("fix-typo"),
];
const TAGS = [ref("v1.0.0"), ref("v1.1.0")];

function reply(data: unknown, next?: string, status = 200) {
  return Promise.resolve({
    response: new Response(null, {
      status,
      headers: next ? { "X-Next-Cursor": next } : {},
    }),
    data: status < 400 ? data : undefined,
  });
}
type Query = { cursor?: string } | undefined;
type Init = { params: { query?: Query; path: { sha?: string } } };
function mockGet(
  handler: (path: string, init: Init) => ReturnType<typeof reply> | undefined,
) {
  return vi
    .spyOn(api, "GET")
    .mockImplementation(
      (path: string, init: Init) => handler(path, init) ?? reply([]),
    );
}
function lists(path: string) {
  if (path.endsWith("/branches")) return reply(BRANCHES);
  if (path.endsWith("/tags")) return reply(TAGS);
  return undefined;
}
function mount(props: Partial<Parameters<typeof RefSelector>[0]> = {}) {
  const onSelect = vi.fn();
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  render(
    <QueryClientProvider client={client}>
      <main>
        <RefSelector
          project={project}
          value="main"
          label="Switch branch or tag"
          onSelect={onSelect}
          {...props}
        />
        <button type="button">Elsewhere</button>
      </main>
    </QueryClientProvider>,
  );
  return onSelect;
}
const trigger = () =>
  screen.getByRole("button", { name: /Switch branch or tag$/ });
const search = () => screen.getByRole("combobox");
async function openList() {
  fireEvent.click(trigger());
  return screen.findByRole("listbox");
}

// jsdom does not lay out, so it has no scrolling.
Element.prototype.scrollIntoView = () => undefined;

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("RefSelector", () => {
  it("names the trigger after the visible ref and fetches nothing while closed", () => {
    const get = mockGet(lists);
    mount();
    const button = trigger();
    expect(button.textContent).toContain("main");
    expect(button.getAttribute("aria-haspopup")).toBe("listbox");
    expect(button.getAttribute("aria-expanded")).toBe("false");
    expect(get).not.toHaveBeenCalled();
  });

  it("opens below the button with the first page, sections and badges", async () => {
    mockGet(lists);
    mount();
    const list = await openList();
    expect(trigger().getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(search());
    const branches = within(list).getByRole("group", {
      name: "Branches (3)",
    });
    const tags = within(list).getByRole("group", { name: "Tags (2)" });
    const names = within(branches)
      .getAllByRole("option")
      .map((option) => option.textContent);
    // The default branch comes first, with its badges.
    expect(names[0]).toBe("main default protected");
    expect(within(tags).getAllByRole("option")).toHaveLength(2);
    const current = within(list).getByRole("option", { selected: true });
    expect(current.textContent).toContain("main");
    expect(
      screen.getByRole("link", { name: "View all branches" }),
    ).toBeDefined();
    expect(
      screen.getByRole("link", { name: "View all tags" }).getAttribute("href"),
    ).toBe("/group/release/-/tags");
  });

  it("narrows the list as you type and says when nothing matches", async () => {
    mockGet(lists);
    mount();
    await openList();
    fireEvent.change(search(), { target: { value: "FIX" } });
    await waitFor(() => {
      expect(screen.getAllByRole("option")).toHaveLength(1);
    });
    expect(screen.getByRole("option").textContent).toBe("fix-typo");
    expect(screen.queryByRole("group", { name: /Tags/ })).toBeNull();
    fireEvent.change(search(), { target: { value: "nothing" } });
    expect(await screen.findByText("No matching results")).toBeDefined();
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(search().getAttribute("aria-expanded")).toBe("false");
  });

  it("moves through both sections with the arrow keys and selects with Enter", async () => {
    mockGet(lists);
    const onSelect = mount();
    await openList();
    for (let i = 0; i < 4; i += 1)
      fireEvent.keyDown(search(), { key: "ArrowDown" });
    const active = search().getAttribute("aria-activedescendant") ?? "";
    expect(document.getElementById(active)?.textContent).toBe("v1.0.0");
    fireEvent.keyDown(search(), { key: "ArrowUp" });
    fireEvent.keyDown(search(), { key: "ArrowDown" });
    fireEvent.keyDown(search(), { key: "Enter" });
    expect(onSelect).toHaveBeenCalledWith("v1.0.0", "tag");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(document.activeElement).toBe(trigger());
  });

  it("selects with a click and starts a search when you type on the button", async () => {
    mockGet(lists);
    const onSelect = mount();
    trigger().focus();
    fireEvent.keyDown(trigger(), { key: "f" });
    expect((search() as HTMLInputElement).value).toBe("f");
    await waitFor(() => {
      expect(screen.getAllByRole("option")).toHaveLength(2);
    });
    fireEvent.click(screen.getByRole("option", { name: "feature/login" }));
    expect(onSelect).toHaveBeenCalledWith("feature/login", "branch");
  });

  it("closes on Escape and returns focus, and closes on outside clicks and Tab", async () => {
    mockGet(lists);
    mount();
    await openList();
    fireEvent.keyDown(search(), { key: "Escape" });
    expect(screen.queryByRole("combobox")).toBeNull();
    expect(document.activeElement).toBe(trigger());
    await openList();
    fireEvent.pointerDown(document.body);
    expect(screen.queryByRole("combobox")).toBeNull();
    await openList();
    // Tab moves focus out of the dropdown.
    fireEvent.focusOut(search(), {
      relatedTarget: screen.getByRole("button", { name: "Elsewhere" }),
    });
    expect(screen.queryByRole("combobox")).toBeNull();
  });

  it("shows an error with a retry that loads the list again", async () => {
    let fail = true;
    const get = mockGet((path) =>
      path.endsWith("/branches") && fail
        ? reply(null, undefined, 500)
        : lists(path),
    );
    mount();
    fireEvent.click(trigger());
    expect(await screen.findByRole("alert")).toBeDefined();
    fail = false;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("listbox")).toBeDefined();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(get.mock.calls.length).toBeGreaterThan(2);
  });

  it("loads the next page on scroll with one request per page", async () => {
    const cursors: (string | undefined)[] = [];
    mockGet((path, init) => {
      if (!path.endsWith("/branches")) return lists(path);
      cursors.push(init.params.query?.cursor);
      return init.params.query?.cursor
        ? reply([ref("zeta")])
        : reply(BRANCHES, "page-2");
    });
    mount();
    const list = await openList();
    expect(screen.getByRole("group", { name: "Branches (3+)" })).toBeDefined();
    fireEvent.scroll(list);
    expect(await screen.findByRole("option", { name: "zeta" })).toBeDefined();
    expect(cursors).toEqual([undefined, "page-2"]);
  });

  it("resolves a typed commit SHA through the commit endpoint", async () => {
    const sha = "0123456789abcdef0123456789abcdef01234567";
    mockGet((path, init) =>
      path.endsWith("/commits/{sha}") && init.params.path.sha === "0123456"
        ? reply({ id: sha, title: "Fix the build" })
        : lists(path),
    );
    const onSelect = mount({ commits: true });
    await openList();
    fireEvent.change(search(), { target: { value: "0123456" } });
    const group = await screen.findByRole("group", { name: "Commits (1)" });
    fireEvent.click(within(group).getByRole("option"));
    expect(onSelect).toHaveBeenCalledWith(sha, "commit");
  });

  it("submits its value with a form and offers only branches when asked", async () => {
    mockGet(lists);
    render(
      <QueryClientProvider client={new QueryClient()}>
        <form aria-label="New branch">
          <RefField
            project={project}
            label="Create from"
            name="ref_name"
            value="main"
            tags={false}
            hint="The branch to start from."
            onSelect={vi.fn()}
          />
        </form>
      </QueryClientProvider>,
    );
    const form = screen.getByRole<HTMLFormElement>("form");
    expect(new FormData(form).get("ref_name")).toBe("main");
    const button = screen.getByRole("button", { name: "main, Create from" });
    expect(button.getAttribute("aria-describedby")).toBeTruthy();
    fireEvent.click(button);
    await screen.findByRole("listbox");
    expect(screen.queryByRole("group", { name: /Tags/ })).toBeNull();
    expect(screen.queryByRole("link", { name: "View all tags" })).toBeNull();
  });
});

it("puts the default branch first among the matches", () => {
  expect(matchRefs(BRANCHES, "").map((r) => r.name)).toEqual([
    "main",
    "feature/login",
    "fix-typo",
  ]);
  expect(matchRefs(BRANCHES, "LOG").map((r) => r.name)).toEqual([
    "feature/login",
  ]);
});
