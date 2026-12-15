import type { ReactNode } from "react";
import { act, cleanup, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { Command } from "cmdk";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { api, type Models } from "@/lib/api/client";
import { splitHighlights } from "./highlight";
import { lineChunks, parseSearch, resultLinks, searchHref } from "./model";
import { PaletteSearch, parseReference } from "./navigation";
import { HighlightedLine, SearchPage } from "./page";

const url = vi.hoisted(() => ({ query: "" }));
vi.mock("next/navigation", () => ({
  usePathname: () => "/search",
  useSearchParams: () => new URLSearchParams(url.query),
  useRouter: () => ({ push: vi.fn(), replace: vi.fn() }),
}));

beforeAll(() => {
  // cmdk scrolls the selected item into view; jsdom has no layout.
  Element.prototype.scrollIntoView = () => undefined;
  if (!("ResizeObserver" in globalThis))
    Object.assign(globalThis, {
      ResizeObserver: class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const text = (segments: { text: string; match: boolean }[]) =>
  segments.map((s) => (s.match ? "[" + s.text + "]" : s.text)).join("");

describe("highlight splitting (UTF-16, end exclusive)", () => {
  it("marks simple ranges", () => {
    expect(text(splitHighlights("let parseConfig = 1;", [[4, 15]]))).toBe(
      "let [parseConfig] = 1;",
    );
  });
  it("sorts, merges overlapping and touching ranges", () => {
    expect(
      text(
        splitHighlights("abcdefghij", [
          [6, 8],
          [1, 3],
          [2, 5],
          [5, 6],
        ]),
      ),
    ).toBe("a[bcdefgh]ij");
  });
  it("counts astral characters as two UTF-16 units", () => {
    // "😀" occupies offsets 2-3; "parse" starts at 5.
    const line = "a 😀 parse";
    expect(text(splitHighlights(line, [[5, 10]]))).toBe("a 😀 [parse]");
    expect(text(splitHighlights(line, [[2, 4]]))).toBe("a [😀] parse");
  });
  it("widens ranges that split a surrogate pair", () => {
    const line = "x😀y";
    expect(text(splitHighlights(line, [[2, 4]]))).toBe("x[😀y]");
    expect(text(splitHighlights(line, [[0, 2]]))).toBe("[x😀]y");
  });
  it("drops empty, inverted, negative and malformed ranges and clamps the end", () => {
    expect(
      text(
        splitHighlights("hello", [
          [3, 3],
          [4, 2],
          [-5, -1],
          [1],
          [1.5, 3],
          [3, 99],
        ]),
      ),
    ).toBe("hel[lo]");
    expect(splitHighlights("", [[0, 1]])).toEqual([{ text: "", match: false }]);
  });
  it("renders text nodes and <mark>, never HTML", () => {
    const hostile = '<img src=x onerror="alert(1)"> danger';
    const { container } = render(
      <HighlightedLine text={hostile} highlights={[[31, 37]]} />,
    );
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("mark")?.textContent).toBe("danger");
    expect(container.textContent).toBe(hostile);
  });
});

describe("search parameters and links", () => {
  it("parses GitLab's query names with safe defaults", () => {
    expect(
      parseSearch(
        new URLSearchParams("search=foo&scope=code&project_id=eng/web&page=3"),
      ),
    ).toEqual({
      search: "foo",
      scope: "blobs",
      project_id: "eng/web",
      group_id: undefined,
      page: 3,
    });
    expect(
      parseSearch(
        new URLSearchParams("search=x&scope=evil&page=-1&group_id=../x"),
      ),
    ).toEqual({
      search: "x",
      scope: "projects",
      project_id: undefined,
      group_id: undefined,
      page: 1,
    });
    expect(parseSearch(new URLSearchParams("project_id=eng/web")).scope).toBe(
      "blobs",
    );
    expect(parseSearch(new URLSearchParams("page=51")).page).toBe(1);
  });
  it("builds hrefs and in-app links", () => {
    expect(
      searchHref({ search: "a b", scope: "issues", group_id: "eng", page: 2 }),
    ).toBe("/search?search=a+b&scope=issues&group_id=eng&page=2");
    expect(
      resultLinks.blob(
        { project_path: "eng/web", ref: "main", path: "src/a b.ts" },
        12,
      ),
    ).toBe("/eng/web/-/blob/main/src/a%20b.ts#L12");
    expect(
      lineChunks([{ number: 1 }, { number: 2 }, { number: 9 }]).map(
        (c) => c.length,
      ),
    ).toEqual([2, 1]);
  });
});

function palette(children: ReactNode) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return (
    <QueryClientProvider client={client}>
      <Command label="Commands">
        <Command.Input />
        <Command.List>{children}</Command.List>
      </Command>
    </QueryClientProvider>
  );
}

const project = {
  id: 7,
  namespace_id: 2,
  access_level: 30,
  visibility: "private",
  archived: false,
  merge_method: "merge",
  squash_option: "default_off",
  only_allow_merge_if_all_discussions_are_resolved: false,
  reset_approvals_on_push: true,
  remove_source_branch_after_merge: false,
  default_branch: "main",
  full_path: "eng/web",
  name: "Web",
} as Models["Project"];

const results = (paths: string[]): Models["SearchResults"] => ({
  scope: "projects",
  projects: paths.map((path, id) => ({
    id: id + 1,
    name: path,
    path,
    path_with_namespace: path,
    description: "",
    visibility: "private",
    default_branch: "main",
    archived: false,
    web_url: "http://x/" + path,
  })),
  issues: [],
  merge_requests: [],
  users: [],
  blobs: [],
  page: 1,
  per_page: 5,
});

describe("command palette search", () => {
  it("offers scoped searches and debounced, cancellable project matches", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const signals: AbortSignal[] = [];
    const get = vi.spyOn(api, "GET").mockImplementation(((
      _path: string,
      init: { params: { query: { search: string } }; signal: AbortSignal },
    ) => {
      signals.push(init.signal);
      const search = init.params.query.search;
      return new Promise((resolve) => {
        setTimeout(
          () => {
            resolve({
              response: new Response(null),
              data: results(["eng/" + search]),
            });
          },
          search === "par" ? 5000 : 10,
        );
      });
    }) as never);
    const { rerender } = render(
      palette(<PaletteSearch query="p" project={project} />),
    );
    expect(screen.queryByText(/Search for/)).toBeNull();
    rerender(palette(<PaletteSearch query="pa" project={project} />));
    rerender(palette(<PaletteSearch query="par" project={project} />));
    expect(screen.getByText("Search for “par” in this project")).toBeTruthy();
    expect(screen.getByText("Search for “par” in all of BiGit")).toBeTruthy();
    expect(get).not.toHaveBeenCalled();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(get).toHaveBeenCalledTimes(1);
    expect(get.mock.calls[0][1]).toMatchObject({
      params: { query: { scope: "projects", search: "par", per_page: 5 } },
    });
    rerender(palette(<PaletteSearch query="parse" project={project} />));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(get).toHaveBeenCalledTimes(2);
    // The slow request for the older query is cancelled once nothing observes it.
    expect(signals[0].aborted).toBe(true);
    expect(await screen.findByText("eng/parse")).toBeTruthy();
    expect(screen.queryByText("eng/par")).toBeNull();
  });

  it("parses #issue and !merge request references", () => {
    expect(parseReference("#45")).toEqual({ kind: "issue", iid: 45 });
    expect(parseReference(" !123 ")).toEqual({ kind: "mr", iid: 123 });
    expect(parseReference("#4a")).toBeUndefined();
    expect(parseReference("45")).toBeUndefined();
  });

  it("jumps to the merge request with that number in the project", async () => {
    const get = vi.spyOn(api, "GET").mockImplementation(((path: string) =>
      Promise.resolve(
        path === "/api/v1/projects/{id}/merge_requests/{iid}"
          ? {
              response: new Response("{}"),
              data: { iid: 12, title: "Add login" },
            }
          : { response: new Response("{}"), data: { projects: [] } },
      )) as never);
    render(palette(<PaletteSearch query="!12" project={project} />));
    expect(
      await screen.findByText("Merge request !12: Add login"),
    ).toBeTruthy();
    expect(get).toHaveBeenCalledWith(
      "/api/v1/projects/{id}/merge_requests/{iid}",
      { params: { path: { id: String(project.id), iid: 12 } } },
    );
  });

  it("offers no jump when the issue is hidden or missing", async () => {
    vi.spyOn(api, "GET").mockResolvedValue({
      response: new Response(null, { status: 404 }),
      error: { status: 404 },
    });
    render(palette(<PaletteSearch query="#9" project={project} />));
    expect(
      await screen.findByText("Search for “#9” in this project"),
    ).toBeTruthy();
    expect(screen.queryByText(/Issue #9/)).toBeNull();
  });

  it("searches all of BiGit outside a project", () => {
    render(palette(<PaletteSearch query="widget" />));
    expect(
      screen.getByText("Search for “widget” in all of BiGit"),
    ).toBeTruthy();
    expect(screen.queryByText(/in this project/)).toBeNull();
  });
});

describe("tab title", () => {
  const client = () =>
    new QueryClient({ defaultOptions: { queries: { retry: false } } });
  it("names the search and the query", () => {
    vi.spyOn(api, "GET").mockReturnValue(new Promise(() => undefined));
    url.query = "";
    render(
      <QueryClientProvider client={client()}>
        <SearchPage />
      </QueryClientProvider>,
    );
    expect(document.title).toBe("Search · BiGit");
    cleanup();
    url.query = "search=widget";
    render(
      <QueryClientProvider client={client()}>
        <SearchPage />
      </QueryClientProvider>,
    );
    expect(document.title).toBe("widget · Search · BiGit");
    url.query = "";
  });
});
