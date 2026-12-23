import { act } from "react";
import { hydrateRoot } from "react-dom/client";
import { renderToString } from "react-dom/server";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import type { Models } from "@/lib/api/client";
import { makeUser } from "@/features/profile/testing";
import { activeSection, buildNav, navLinks, type NavInput } from "./nav";
import { Sidebar } from "./sidebar";

/** In-memory Web Storage (Node's own `localStorage` shadows jsdom's). */
class MemoryStorage implements Storage {
  #items = new Map<string, string>();
  get length() {
    return this.#items.size;
  }
  clear() {
    this.#items.clear();
  }
  getItem(key: string) {
    return this.#items.get(key) ?? null;
  }
  key(index: number) {
    return [...this.#items.keys()][index] ?? null;
  }
  removeItem(key: string) {
    this.#items.delete(key);
  }
  setItem(key: string, value: string) {
    this.#items.set(key, value);
  }
}

beforeAll(() => {
  vi.stubGlobal("localStorage", new MemoryStorage());
  // Radix positions menus with ResizeObserver, which jsdom lacks.
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
});
afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.clearAllMocks();
  vi.restoreAllMocks();
});

const project: Models["Project"] = {
  id: 7,
  namespace_id: 12,
  name: "Release",
  full_path: "team/release",
  archived: false,
  merge_method: "merge",
  squash_option: "default_off",
  only_allow_merge_if_all_discussions_are_resolved: true,
  reset_approvals_on_push: true,
  remove_source_branch_after_merge: false,
  default_branch: "main",
  access_level: 50,
  visibility: "private",
};
const group: Models["Group"] = {
  id: 3,
  namespace_id: 9,
  name: "Team",
  full_path: "team",
  access_level: 50,
  grace_days: 1,
  require_2fa: false,
};
const admin = makeUser({ is_admin: true });

/** Destinations (and command palette labels) of the flat sidebar before grouping. */
const P = "/team/release";
const YOUR_WORK = [
  ["/", "Projects"],
  ["/explore", "Groups"],
  ["/dashboard/todos", "To-Do List"],
];
const ADMIN = [
  ["/-/admin/users", "Admin · Users"],
  ["/-/admin/settings", "Admin · Settings"],
  ["/-/admin/audit", "Audit events"],
  ["/-/admin/runners", "Admin · Runners"],
  ["/-/admin/pipelines", "Admin · Pipelines"],
  ["/-/admin/jobs", "Admin · Jobs"],
  ["/-/admin/ci_cd", "Admin · CI/CD variables"],
  ["/-/admin/ai", "Admin · AI"],
  ["/-/admin/telegram", "Admin · Telegram"],
  ["/-/admin/registry", "Admin · Registry"],
  ["/-/admin/settings/network", "Admin · Network"],
];
const PREVIOUS_PROJECT_OWNER = [
  [P, "Project overview"],
  [P + "/-/settings/members", "Project members"],
  [P + "/-/labels", "Labels"],
  [P + "/-/issues", "Issues"],
  [P + "/-/milestones", "Milestones"],
  [P + "/-/boards", "Issue boards"],
  [P + "/-/wikis", "Wiki"],
  [P + "/-/merge_requests", "Merge requests"],
  [P + "/-/tree/main", "Code repository"],
  [P + "/-/pipelines", "Pipelines"],
  [P + "/-/snippets", "Snippets"],
  [P + "/-/releases", "Releases"],
  [P + "/-/ai/tasks", "AI tasks"],
  [P + "/-/ci/editor", "Pipeline editor"],
  [P + "/-/pipeline_schedules", "Pipeline schedules"],
  [P + "/-/container_registry", "Container registry"],
  [P + "/-/packages", "Package registry"],
  [P + "/-/settings/repository", "Repository settings"],
  [P + "/-/settings/merge_requests", "Merge request settings"],
  [P + "/-/settings/ci_cd", "CI/CD settings"],
  [P + "/-/settings/ai", "AI settings"],
  [P + "/-/settings/mirroring", "Mirroring repositories"],
  [P + "/-/settings/webhooks", "Webhooks"],
  [P + "/-/settings/registry", "Packages and registries"],
  [P + "/-/settings/general", "Project settings"],
  [P + "/-/settings/access_tokens", "Project tokens"],
  ...YOUR_WORK,
  ...ADMIN,
];
const PREVIOUS_PROJECT_GUEST = [
  [P, "Project overview"],
  [P + "/-/settings/members", "Project members"],
  [P + "/-/labels", "Labels"],
  [P + "/-/issues", "Issues"],
  [P + "/-/milestones", "Milestones"],
  [P + "/-/boards", "Issue boards"],
  [P + "/-/wikis", "Wiki"],
  ...YOUR_WORK,
];
const PREVIOUS_GROUP_OWNER = [
  ["/team", "Group overview"],
  ["/team/-/settings/members", "Group members"],
  ["/team/-/issues", "Issues"],
  ["/team/-/merge_requests", "Merge requests"],
  ["/team/-/labels", "Labels"],
  ["/team/-/milestones", "Milestones"],
  ["/team/-/boards", "Issue boards"],
  ["/team/-/settings/ci_cd", "CI/CD settings"],
  ["/team/-/settings/webhooks", "Webhooks"],
  ["/team/-/settings/registry", "Packages and registries"],
  ...YOUR_WORK,
  ...ADMIN,
];

function destinations(input: NavInput) {
  return new Map(
    navLinks(buildNav(input)).map((item) => [
      item.href,
      item.command ?? item.label,
    ]),
  );
}

describe("every destination of the flat sidebar stays reachable", () => {
  it.each([
    [
      "project owner (admin)",
      { pathname: P, user: admin, project, aiEnabled: true },
      PREVIOUS_PROJECT_OWNER,
    ],
    [
      "project guest",
      {
        pathname: P,
        user: makeUser(),
        project: { ...project, access_level: 10 },
        mrsHidden: true,
      },
      PREVIOUS_PROJECT_GUEST,
    ],
    [
      "group owner (admin)",
      { pathname: "/team", user: admin, group },
      PREVIOUS_GROUP_OWNER,
    ],
    [
      "dashboard (admin)",
      { pathname: "/", user: admin },
      [...YOUR_WORK, ...ADMIN],
    ],
    [
      "admin area",
      { pathname: "/-/admin/users", user: admin },
      [...YOUR_WORK, ...ADMIN],
    ],
    [
      "user settings (admin)",
      { pathname: "/-/profile", user: admin },
      [...YOUR_WORK, ...ADMIN],
    ],
  ] as [string, NavInput, string[][]][])("%s", (_, input, previous) => {
    const now = destinations(input);
    for (const [href, label] of previous) expect(now.get(href)).toBe(label);
  });

  it("gives a limited group viewer read-only destinations only", () => {
    const now = destinations({
      pathname: "/team",
      user: makeUser(),
      group: { ...group, access_level: 0, limited: true },
    });
    for (const [href, label] of [
      ["/team", "Group overview"],
      ["/team/-/settings/members", "Group members"],
      ["/team/-/issues", "Issues"],
      ["/team/-/merge_requests", "Merge requests"],
      ["/team/-/labels", "Labels"],
      ["/team/-/milestones", "Milestones"],
      ["/team/-/boards", "Issue boards"],
    ])
      expect(now.get(href)).toBe(label);
    for (const href of [
      "/team/-/settings/general",
      "/team/-/settings/ci_cd",
      "/team/-/settings/webhooks",
      "/team/-/settings/registry",
    ])
      expect(now.has(href)).toBe(false);
  });

  it("lists each destination once", () => {
    const links = navLinks(
      buildNav({ pathname: P, user: admin, project, aiEnabled: true }),
    );
    expect(new Set(links.map((item) => item.href)).size).toBe(links.length);
  });

  it("groups the project sidebar like GitLab", () => {
    const model = buildNav({
      pathname: P,
      user: admin,
      project,
      aiEnabled: true,
    });
    expect(model.pinned.map((item) => item.label)).toEqual([
      "Project overview",
      "AI chat",
    ]);
    expect(model.sections.map((section) => section.label)).toEqual([
      "Manage",
      "Plan",
      "Code",
      "Build",
      "Deploy",
      "Settings",
      "Your work",
      "Admin area",
    ]);
    expect(
      model.sections
        .find((section) => section.id === "code")
        ?.items.map((item) => item.label),
    ).toEqual([
      "Merge requests",
      "Repository",
      "Branches",
      "Commits",
      "Tags",
      "Compare revisions",
      "Snippets",
    ]);
  });

  it("keeps only the security page while 2FA enrollment is required", () => {
    const model = buildNav({
      pathname: "/-/profile/security",
      user: makeUser({ enrollment_required: true }),
    });
    expect(navLinks(model).map((item) => item.href)).toEqual([
      "/-/profile/security",
    ]);
  });
});

describe("the section of the current page", () => {
  const model = (pathname: string) =>
    buildNav({ pathname, user: admin, project, aiEnabled: true });
  it.each([
    [P + "/-/issues/5", "plan"],
    [P + "/-/tree/main/src/lib", "code"],
    [P + "/-/blob/main/README.md", "code"],
    [P + "/-/merge_requests/3/diffs", "code"],
    [P + "/-/jobs/12", "build"],
    [P + "/-/packages/4", "deploy"],
    [P + "/-/settings/general", "settings"],
    [P + "/-/settings/members", "manage"],
    [P, undefined],
  ])("%s opens %s", (pathname, id) => {
    expect(activeSection(model(pathname), pathname)).toBe(id);
  });
  it("finds admin and user settings pages", () => {
    const path = "/-/admin/settings/network";
    expect(activeSection(buildNav({ pathname: path, user: admin }), path)).toBe(
      "settings",
    );
    const profile = "/-/profile/ssh-keys";
    expect(
      activeSection(buildNav({ pathname: profile, user: admin }), profile),
    ).toBe("access");
  });
});

function renderSidebar(pathname: string, iconOnly = false) {
  const model = buildNav({
    pathname,
    user: admin,
    project,
    aiEnabled: true,
    issueCount: "3",
  });
  return render(
    <Sidebar model={model} pathname={pathname} iconOnly={iconOnly} />,
  );
}
const section = (name: string) => screen.getByRole("button", { name });

describe("Sidebar", () => {
  it("opens the current page's section and keeps the others closed", () => {
    renderSidebar(P + "/-/issues/5");
    const plan = section("Plan");
    expect(plan.getAttribute("aria-expanded")).toBe("true");
    const list = document.getElementById(
      plan.getAttribute("aria-controls") ?? "",
    );
    expect(list?.hidden).toBe(false);
    const issues = within(list as HTMLElement).getByRole("link", {
      name: "Issues 3 open",
    });
    expect(issues.getAttribute("aria-current")).toBe("page");
    // Closed sections still render the list their button controls.
    const code = section("Code");
    expect(code.getAttribute("aria-expanded")).toBe("false");
    const closed = document.getElementById(
      code.getAttribute("aria-controls") ?? "",
    );
    expect(closed?.hidden).toBe(true);
    expect(screen.queryByRole("link", { name: "Merge requests" })).toBeNull();
    // Pinned entries are always shown.
    expect(
      screen.getByRole("link", { name: "Project overview" }),
    ).toBeDefined();
  });

  it("names duplicate labels by their visible text plus hidden context", () => {
    renderSidebar(P + "/-/settings/repository");
    expect(
      screen
        .getByRole("link", { name: "Repository settings" })
        .getAttribute("aria-label"),
    ).toBeNull();
  });

  it("remembers opened sections per context", () => {
    const { unmount } = renderSidebar(P + "/-/issues");
    fireEvent.click(section("Code"));
    expect(section("Code").getAttribute("aria-expanded")).toBe("true");
    expect(
      screen.getByRole("link", { name: "Merge requests" }).getAttribute("href"),
    ).toBe(P + "/-/merge_requests");
    expect(
      JSON.parse(localStorage.getItem("bigit:sidebar:project") ?? ""),
    ).toEqual({ code: true });
    unmount();
    renderSidebar(P + "/-/labels");
    expect(section("Code").getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(section("Code"));
    expect(section("Code").getAttribute("aria-expanded")).toBe("false");
    expect(
      JSON.parse(localStorage.getItem("bigit:sidebar:project") ?? ""),
    ).toEqual({ code: false });
  });

  it("closes the current section until the next page", () => {
    const { rerender } = renderSidebar(P + "/-/issues");
    fireEvent.click(section("Plan"));
    expect(section("Plan").getAttribute("aria-expanded")).toBe("false");
    expect(localStorage.getItem("bigit:sidebar:project")).toBeNull();
    const model = buildNav({
      pathname: P + "/-/milestones",
      user: admin,
      project,
    });
    rerender(<Sidebar model={model} pathname={P + "/-/milestones"} />);
    expect(section("Plan").getAttribute("aria-expanded")).toBe("true");
  });

  it("ignores malformed stored state", () => {
    localStorage.setItem("bigit:sidebar:project", "[1,");
    renderSidebar(P);
    expect(section("Code").getAttribute("aria-expanded")).toBe("false");
  });

  it("opens a section's pages in a menu when collapsed to icons", () => {
    renderSidebar(P + "/-/issues", true);
    expect(
      screen
        .getByRole("link", { name: "Project overview" })
        .getAttribute("title"),
    ).toBe("Project overview");
    const trigger = section("Deploy");
    trigger.focus();
    fireEvent.keyDown(trigger, { key: "Enter" });
    const menu = screen.getByRole("menu");
    expect(
      within(menu)
        .getAllByRole("menuitem")
        .map((item) => item.getAttribute("href")),
    ).toEqual([
      P + "/-/releases",
      P + "/-/container_registry",
      P + "/-/packages",
    ]);
  });

  it("hydrates the server HTML without a mismatch, then applies stored state", async () => {
    localStorage.setItem(
      "bigit:sidebar:project",
      JSON.stringify({ code: true }),
    );
    const pathname = P + "/-/issues";
    const model = buildNav({ pathname, user: admin, project });
    const element = <Sidebar model={model} pathname={pathname} />;
    const html = renderToString(element);
    expect(html).toContain('aria-expanded="false"');
    const container = document.createElement("div");
    container.innerHTML = html;
    document.body.append(container);
    (
      globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
    ).IS_REACT_ACT_ENVIRONMENT = true;
    const errors = vi.spyOn(console, "error");
    const recoverable = vi.fn();
    await act(async () => {
      hydrateRoot(container, element, { onRecoverableError: recoverable });
      await Promise.resolve();
    });
    expect(errors.mock.calls).toEqual([]);
    expect(recoverable).not.toHaveBeenCalled();
    expect(
      within(container)
        .getByRole("button", { name: "Code" })
        .getAttribute("aria-expanded"),
    ).toBe("true");
    container.remove();
  });
});
