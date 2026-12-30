import { cleanup, render, screen, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api, ApiFailure, type Models } from "@/lib/api/client";
import { Overview, Dashboard } from "@/features/namespaces/resources";
import { buildNav } from "@/features/shell/nav";
import { makeUser } from "@/features/profile/testing";
import { ActivityList } from "./activity";
import { ContributionCalendar } from "./calendar";
import {
  level,
  peopleKeys,
  profileHref,
  profileUsername,
  weeks,
} from "./model";
import { UserProfile } from "./profile";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const project = { id: 3, name: "App", full_path: "team/app" };
const sha = (digit: string) => digit.repeat(40);
const push = (
  change: string,
  extra: Partial<Models["ActivityRef"]> = {},
): Models["ActivityEvent"] => ({
  id: 1,
  action: "pushed",
  target_type: "push",
  created_at: "2026-12-01T10:00:00Z",
  project,
  refs: [{ name: "main", kind: "branch", change, more: false, ...extra }],
});
const ada: Models["UserProfile"] = {
  id: 7,
  username: "ada",
  name: "Ada Lovelace",
  is_bot: false,
  state: "active",
  created_at: "2025-12-13T09:00:00Z",
};
const calendar: Models["ContributionCalendar"] = {
  from: "2025-12-29",
  to: "2026-12-29",
  total: 14,
  days: [
    { date: "2026-02-03", count: 12 },
    { date: "2026-12-29", count: 2 },
  ],
};
function client() {
  return new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
}
const pages = (data: unknown[]) => ({
  pages: [{ data, next: undefined }],
  pageParams: [0],
});

describe("addresses", () => {
  it("follows GitLab's URLs", () => {
    expect(profileHref("Ada")).toBe("/ada");
    expect(profileHref("ada", "projects")).toBe("/users/ada/projects");
    for (const [path, name] of [
      ["/ada", "ada"],
      ["/users/ada/activity", "ada"],
      ["/team/app", undefined],
      ["/-/profile", undefined],
      ["/", undefined],
    ])
      expect(profileUsername(path ?? "")).toBe(name);
  });
});

describe("the calendar", () => {
  it("lays days out in weeks from Sunday", () => {
    const grid = weeks(calendar);
    expect(grid).toHaveLength(53);
    // 29 December 2025 is a Monday: the Sunday before is not part of the year.
    expect(grid[0].days[0]).toBeUndefined();
    expect(grid[0].days[1]).toEqual({ date: "2025-12-29", count: 0 });
    const last = grid.at(-1)?.days.filter(Boolean).at(-1);
    expect(last).toEqual({ date: "2026-12-29", count: 2 });
    expect(grid.filter((week) => week.month)).toHaveLength(12);
  });
  it("shades like GitLab", () => {
    expect([0, 1, 9, 10, 29, 30, 500].map(level)).toEqual([
      0, 1, 1, 2, 3, 4, 4,
    ]);
  });
  it("shows a cell per day and the months as a table", () => {
    const { container } = render(
      <QueryClientProvider client={client()}>
        <ContributionCalendar calendar={calendar} />
      </QueryClientProvider>,
    );
    expect(container.querySelectorAll("[data-date]")).toHaveLength(366);
    const day = container.querySelector('[data-date="2026-02-03"]');
    expect(day?.getAttribute("data-level")).toBe("2");
    expect(day?.getAttribute("title")).toContain("12 contributions");
    const table = screen.getByRole("table", { name: "Contributions by month" });
    expect(within(table).getAllByRole("row")).toHaveLength(2);
  });
});

describe("the activity feed", () => {
  function show(...events: Models["ActivityEvent"][]) {
    render(
      <QueryClientProvider client={client()}>
        <ActivityList events={events} />
      </QueryClientProvider>,
    );
    return screen.getAllByRole("listitem");
  }
  it("describes pushes and links the comparison only for several commits", () => {
    const [several, single, removed] = show(
      push("pushed", {
        before: sha("a"),
        after: sha("b"),
        title: "feat: x",
        more: true,
      }),
      {
        ...push("created", {
          after: sha("c"),
          title: "fix: y",
          name: "feat/x",
        }),
        id: 2,
      },
      { ...push("removed", { before: sha("c"), name: "old" }), id: 3 },
    );
    expect(several.textContent).toContain("Pushed to branch main");
    expect(
      within(several)
        .getByRole("link", { name: /Compare/ })
        .getAttribute("href"),
    ).toBe("/team/app/-/compare/" + sha("a") + "..." + sha("b"));
    expect(single.textContent).toContain("Pushed new branch feat/x");
    expect(within(single).queryByRole("link", { name: /Compare/ })).toBeNull();
    expect(
      within(single).getByRole("link", { name: "feat/x" }).getAttribute("href"),
    ).toBe("/team/app/-/tree/feat%2Fx");
    expect(removed.textContent).toContain("Deleted branch old");
    expect(within(removed).queryByRole("link", { name: "old" })).toBeNull();
  });
  it("describes work on issues and merge requests", () => {
    const base = { ...push("pushed"), refs: [] };
    const [merged, comment] = show(
      {
        ...base,
        action: "merged",
        target_type: "merge_request",
        iid: 63,
        title: "Variants",
      },
      {
        ...base,
        id: 2,
        action: "commented",
        target_type: "issue",
        iid: 4,
        note_id: 9,
      },
    );
    expect(merged.textContent).toContain("Accepted merge request !63");
    expect(merged.textContent).toContain("Variants");
    expect(
      within(comment).getByRole("link", { name: "#4" }).getAttribute("href"),
    ).toBe("/team/app/-/issues/4#note_9");
  });
});

describe("the profile", () => {
  it("shows a person at /<username> when no group has the name", async () => {
    const cache = client();
    cache.setQueryData(["user"], makeUser({ id: 7 }));
    cache.setQueryData(peopleKeys.profile("ada"), ada);
    cache.setQueryData(peopleKeys.calendar("ada"), calendar);
    cache.setQueryData(peopleKeys.events("ada", 10), pages([]));
    vi.spyOn(api, "GET").mockResolvedValue({
      error: {},
      response: new Response(null, { status: 404 }),
    });
    render(
      <QueryClientProvider client={cache}>
        <Overview path="ada" members={false} />
      </QueryClientProvider>,
    );
    expect(
      await screen.findByRole("heading", { name: "Ada Lovelace" }),
    ).toBeTruthy();
    expect(screen.getByText(/14 contributions in/)).toBeTruthy();
    expect(screen.getByRole("link", { name: "Edit profile" })).toBeTruthy();
  });
  it("reads like a missing page for unknown names", async () => {
    vi.spyOn(api, "GET").mockRejectedValue(new ApiFailure(404));
    render(
      <QueryClientProvider client={client()}>
        <UserProfile username="nobody" />
      </QueryClientProvider>,
    );
    expect(await screen.findByText("Page not found")).toBeTruthy();
  });
  it("has a sidebar of its own", () => {
    const model = buildNav({
      pathname: "/ada",
      user: makeUser(),
      person: ada,
    });
    expect(model.pinned.map((item) => item.href)).toEqual([
      "/ada",
      "/users/ada/activity",
      "/users/ada/groups",
      "/users/ada/contributed",
      "/users/ada/projects",
      "/users/ada/snippets",
    ]);
  });
});

describe("the project list", () => {
  it("has a Personal tab with counts and one's own projects", () => {
    const cache = client();
    cache.setQueryData(["user"], makeUser({ namespace_id: 40 }));
    cache.setQueryData(["project", "list", "counts"], {
      all: 9,
      personal: 1,
      member: 8,
      inactive: 0,
    });
    cache.setQueryData(
      ["project", "list", "personal", ""],
      pages([
        {
          ...project,
          name: "Notes",
          full_path: "ada/notes",
          visibility: "private",
          access_level: 50,
        },
      ]),
    );
    render(
      <QueryClientProvider client={cache}>
        <Dashboard kind="project" tab="personal" />
      </QueryClientProvider>,
    );
    const tab = screen.getByRole("link", { name: /^Personal/ });
    expect(tab.getAttribute("aria-current")).toBe("page");
    expect(tab.textContent).toBe("Personal1");
    const link = screen.getByRole("link", { name: "Notes" });
    expect(link.closest("li")?.textContent).toContain("Owner");
    expect(
      screen.getByRole("link", { name: "New project" }).getAttribute("href"),
    ).toBe("/projects/new?namespace=40");
  });
});
