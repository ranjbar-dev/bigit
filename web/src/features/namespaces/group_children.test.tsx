import {
  render,
  screen,
  cleanup,
  fireEvent,
  waitFor,
} from "@testing-library/react";
import { afterEach, it, expect, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { api, type Models } from "@/lib/api/client";
import { GroupChildren } from "./group_children";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const group = (access_level: number): Models["Group"] => ({
  id: 7,
  namespace_id: 70,
  name: "Team",
  full_path: "team",
  access_level,
  require_2fa: false,
  grace_days: 0,
});
const subgroup: Models["Group"] = {
  ...group(10),
  id: 8,
  namespace_id: 80,
  name: "Platform",
  full_path: "team/platform",
  parent_id: 7,
  description: "Shared services",
};
function project(
  id: number,
  name: string,
  extra: Partial<Models["Project"]> = {},
): Models["Project"] {
  return {
    id,
    name,
    namespace_id: 70,
    full_path: "team/" + name.toLowerCase(),
    visibility: "private",
    access_level: 10,
    archived: false,
    default_branch: "main",
    merge_method: "merge",
    squash_option: "default_off",
    only_allow_merge_if_all_discussions_are_resolved: true,
    reset_approvals_on_push: true,
    remove_source_branch_after_merge: false,
    description: "",
    ...extra,
  };
}

type Query = {
  search?: string;
  cursor?: number;
  order_by?: string;
  sort?: string;
};
type Reply = { data: unknown[]; next?: number } | "error";

/** Answers the two list endpoints from `reply`, recording each query. */
function serve(reply: (kind: "subgroups" | "projects", query: Query) => Reply) {
  const calls: { kind: string; query: Query }[] = [];
  vi.spyOn(api, "GET").mockImplementation(((
    path: string,
    init: { params: { query: Query } },
  ) => {
    const kind = path.endsWith("/subgroups") ? "subgroups" : "projects";
    calls.push({ kind, query: init.params.query });
    const answer = reply(kind, init.params.query);
    if (answer === "error")
      return Promise.resolve({
        response: new Response(null, { status: 500 }),
        data: undefined,
      });
    return Promise.resolve({
      response: new Response(null, {
        headers: answer.next ? { "X-Next-Cursor": String(answer.next) } : {},
      }),
      data: answer.data,
    });
  }) as never);
  return calls;
}

function show(access_level = 10) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  render(
    <QueryClientProvider client={client}>
      <GroupChildren group={group(access_level)} />
    </QueryClientProvider>,
  );
}

it("shows a loading skeleton first", () => {
  vi.spyOn(api, "GET").mockReturnValue(new Promise(() => undefined));
  show();
  expect(screen.getByRole("status").textContent).toContain("Loading");
});

it("lists subgroups first, then projects, with badges and descriptions", async () => {
  serve((kind) =>
    kind === "subgroups"
      ? { data: [subgroup] }
      : {
          data: [
            project(1, "Api", { description: "The public API" }),
            project(2, "Web", { visibility: "internal", archived: true }),
          ],
        },
  );
  show();
  const list = await screen.findByRole("list", {
    name: "Subgroups and projects",
  });
  const links = Array.from(list.querySelectorAll("a")).map((a) => [
    a.textContent,
    a.getAttribute("href"),
  ]);
  expect(links).toEqual([
    ["Platform", "/team/platform"],
    ["Api", "/team/api"],
    ["Web", "/team/web"],
  ]);
  expect(screen.getByText("Shared services")).toBeDefined();
  expect(screen.getByText("The public API")).toBeDefined();
  expect(screen.getByText("Subgroup")).toBeDefined();
  expect(screen.getByText("private")).toBeDefined();
  expect(screen.getByText("internal")).toBeDefined();
  expect(screen.getByText("Archived")).toBeDefined();
  expect(screen.queryByRole("button", { name: "Load more" })).toBeNull();
});

it.each([
  [10, false],
  [30, false],
  [40, true],
  [50, true],
])(
  "shows the empty state; New project for access level %i: %s",
  async (level, allowed) => {
    serve(() => ({ data: [] }));
    show(level);
    expect(
      await screen.findByText("This group has no projects yet"),
    ).toBeDefined();
    const link = screen.queryByRole("link", { name: "New project" });
    expect(Boolean(link)).toBe(allowed);
    if (link)
      expect(link.getAttribute("href")).toBe("/projects/new?namespace=70");
  },
);

it("searches with the debounced text and sorts by the chosen order", async () => {
  const calls = serve((kind, query) =>
    kind === "subgroups"
      ? { data: [] }
      : { data: query.search ? [project(2, "Web")] : [project(1, "Api")] },
  );
  show();
  await screen.findByRole("link", { name: "Api" });
  fireEvent.change(screen.getByLabelText("Search by name"), {
    target: { value: " we " },
  });
  await screen.findByRole("link", { name: "Web" });
  expect(screen.queryByRole("link", { name: "Api" })).toBeNull();
  expect(
    calls.filter((c) => c.query.search === "we").map((c) => c.kind),
  ).toEqual(["subgroups", "projects"]);
  fireEvent.change(screen.getByLabelText("Sort projects by"), {
    target: { value: "created_desc" },
  });
  await waitFor(() => {
    expect(calls.at(-1)?.query).toMatchObject({
      order_by: "created_at",
      sort: "desc",
      search: "we",
    });
  });
  expect(calls[0]?.query).not.toHaveProperty("order_by");
  expect(calls[1]?.query).toMatchObject({ order_by: "name", sort: "asc" });
});

it("tells a search without matches from an empty group", async () => {
  serve((kind, query) => ({
    data: kind === "projects" && !query.search ? [project(1, "Api")] : [],
  }));
  show(50);
  await screen.findByRole("link", { name: "Api" });
  fireEvent.change(screen.getByLabelText("Search by name"), {
    target: { value: "zzz" },
  });
  expect(await screen.findByText("No results found")).toBeDefined();
  expect(screen.queryByRole("link", { name: "New project" })).toBeNull();
});

it("loads more subgroups before projects, then more projects", async () => {
  const calls = serve((kind, query) => {
    if (kind === "subgroups")
      return query.cursor
        ? {
            data: [
              { ...subgroup, id: 9, name: "Zeta", full_path: "team/zeta" },
            ],
          }
        : { data: [subgroup], next: 8 };
    return query.cursor
      ? { data: [project(3, "Zoo")] }
      : { data: [project(1, "Api")], next: 1 };
  });
  show();
  await screen.findByRole("link", { name: "Platform" });
  // Projects wait until every subgroup is listed.
  expect(screen.queryByRole("link", { name: "Api" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Load more" }));
  await screen.findByRole("link", { name: "Zeta" });
  expect(screen.getByRole("link", { name: "Api" })).toBeDefined();
  fireEvent.click(screen.getByRole("button", { name: "Load more" }));
  await screen.findByRole("link", { name: "Zoo" });
  expect(screen.queryByRole("button", { name: "Load more" })).toBeNull();
  expect(
    calls.filter((c) => c.query.cursor).map((c) => [c.kind, c.query.cursor]),
  ).toEqual([
    ["subgroups", 8],
    ["projects", 1],
  ]);
});

it("shows the error with Try again, which refetches", async () => {
  let fail = true;
  serve((kind) => (fail && kind === "projects" ? "error" : { data: [] }));
  show();
  const retry = await screen.findByRole("button", { name: "Try again" });
  fail = false;
  fireEvent.click(retry);
  expect(
    await screen.findByText("This group has no projects yet"),
  ).toBeDefined();
});
