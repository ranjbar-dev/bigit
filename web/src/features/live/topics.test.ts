import { describe, expect, it } from "vitest";
import { areaTopic, parseArea, routeTopics, staleQueries } from "./topics";

const stale = (topic: string, key: unknown[]) =>
  staleQueries(topic)?.(key) ?? false;

describe("area topics", () => {
  it("parses and prints the server's topic names", () => {
    for (const topic of [
      "project:5",
      "project:5:repository",
      "project:5:merge_requests",
      "group:3",
      "group:3:issues",
      "user:7",
      "instance:admin",
      "instance:runners",
      "instance:explore",
    ]) {
      const area = parseArea(topic);
      expect(area, topic).toBeDefined();
      if (area) expect(areaTopic(area)).toBe(topic);
    }
    for (const bad of [
      "issue:5",
      "todos",
      "project:0",
      "project:x",
      "project:5:nope",
      "project:5:issues:1",
      "instance:5",
      "instance",
    ])
      expect(parseArea(bad), bad).toBeUndefined();
  });

  it("maps events to the queries of the same project only", () => {
    // A push refreshes the tree, the last commit and the branch list.
    expect(stale("project:5:repository", ["tree", 5, "main", "", false])).toBe(
      true,
    );
    expect(
      stale("project:5:repository", ["commits", 5, "main", "", true]),
    ).toBe(true);
    expect(stale("project:5:repository", ["refs", 5, false])).toBe(true);
    expect(stale("project:5:repository", ["tree", 6, "main", "", false])).toBe(
      false,
    );
    expect(stale("project:5:repository", ["issues", 5])).toBe(false);
    // Lists, counts and boards.
    expect(stale("project:5:issues", ["issues", 5, "statistics", {}])).toBe(
      true,
    );
    expect(stale("project:5:issues", ["boards", "project", 5])).toBe(true);
    expect(stale("project:5:issues", ["issue", 5, 1])).toBe(false);
    expect(
      stale("project:5:merge_requests", ["merge_requests", 5, "list"]),
    ).toBe(true);
    // The sidebar's open issue and merge request counts.
    expect(
      stale("project:5:merge_requests", [
        "merge_requests",
        5,
        "statistics",
        {},
      ]),
    ).toBe(true);
    // Pipelines but not job logs (those have their own topic).
    expect(stale("project:5:pipelines", ["ci", 5, "pipelines", {}])).toBe(true);
    expect(stale("project:5:pipelines", ["ci", 5, "job", 9, "raw"])).toBe(
      false,
    );
    // The pipeline icons of the project lists, but not the tabs' counts.
    for (const key of [
      ["project", "list", "all", ""],
      ["group", 3, "projects", "", "name_asc"],
      ["people", "ada", "contributed"],
    ])
      expect(stale("project:5:pipelines", key), key.join()).toBe(true);
    for (const key of [
      ["project", "list", "counts"],
      ["group", 3, "subgroups", ""],
      ["people", "ada", "calendar"],
    ])
      expect(stale("project:5:pipelines", key), key.join()).toBe(false);
    expect(stale("project:5:runners", ["ci", "runners", "project", 5])).toBe(
      true,
    );
    expect(stale("project:5:registry", ["registry", 5, 3, "tags"])).toBe(true);
    expect(stale("project:5:webhooks", ["hooks", "project", 5, 1])).toBe(true);
    expect(stale("project:5:webhooks", ["hooks", "group", 5, 1])).toBe(false);
    expect(stale("project:5", ["resource", "a/b"])).toBe(true);
    expect(
      stale("project:5", ["members", "/api/v1/projects/{id}/members", 5]),
    ).toBe(true);
  });

  it("maps group, user and instance events", () => {
    expect(stale("group:3:issues", ["group_issues", 3, {}])).toBe(true);
    expect(stale("group:3:issues", ["group_issues", 4, {}])).toBe(false);
    expect(stale("group:3:runners", ["ci", "runners", "group", 3])).toBe(true);
    expect(stale("group:3", ["labels", "group", 3])).toBe(true);
    // The group overview's subgroups and projects.
    expect(stale("group:3", ["group", 3, "subgroups", ""])).toBe(true);
    expect(stale("group:3", ["group", 3, "projects", "", "created_at"])).toBe(
      true,
    );
    expect(stale("group:3", ["group", 4, "projects", "", "created_at"])).toBe(
      false,
    );
    expect(stale("user:7", ["project", "list"])).toBe(true);
    expect(stale("user:7", ["sessions"])).toBe(true);
    expect(stale("instance:admin", ["admin", "users"])).toBe(true);
    expect(stale("instance:runners", ["ci", "runners", "project", 5])).toBe(
      true,
    );
    expect(stale("instance:explore", ["group", "list"])).toBe(true);
    expect(staleQueries("issue:3")).toBeUndefined();
    expect(staleQueries("todos")).toBeUndefined();
  });
});

describe("route topics", () => {
  const user = { id: 7 };
  it("needs a signed-in user", () => {
    expect(routeTopics("/a/b", undefined, { kind: "project", id: 5 })).toEqual(
      [],
    );
  });

  it("follows a project's repository on its tree pages", () => {
    const topics = routeTopics("/a/b/-/tree/main", user, {
      kind: "project",
      id: 5,
    });
    expect(topics).toEqual([
      "user:7",
      "project:5",
      "project:5:issues",
      "project:5:merge_requests",
      "project:5:repository",
      "project:5:pipelines",
      "project:5:releases",
    ]);
    expect(routeTopics("/a/b", user, { kind: "project", id: 5 })).toContain(
      "project:5:repository",
    );
  });

  it("picks the families of each project route", () => {
    const at = (path: string) =>
      routeTopics(path, user, { kind: "project", id: 5 });
    expect(at("/a/b/-/pipelines")).toContain("project:5:pipelines");
    expect(at("/a/b/-/settings/ci_cd")).toEqual(
      expect.arrayContaining(["project:5:runners", "instance:runners"]),
    );
    expect(at("/a/b/-/settings/webhooks/1")).toContain("project:5:webhooks");
    // The mirroring settings page shows each mirror's last update.
    expect(at("/a/b/-/settings/mirroring")).toContain("project:5:mirrors");
    expect(at("/a/b/-/container_registry/1")).toContain("project:5:registry");
    expect(at("/a/b/-/wikis/home")).toContain("project:5:wiki");
    expect(at("/a/b/-/ai/tasks")).toContain("project:5:ai_tasks");
    expect(at("/a/b/-/import")).toContain("project:5:import");
  });

  it("follows groups, dashboards and administration", () => {
    expect(
      routeTopics("/team/-/issues", user, { kind: "group", id: 3 }),
    ).toEqual(["user:7", "group:3", "group:3:issues"]);
    expect(routeTopics("/team", user, { kind: "group", id: 3 })).toEqual([
      "user:7",
      "group:3",
    ]);
    expect(routeTopics("/", user, undefined)).toEqual([
      "user:7",
      "instance:explore",
    ]);
    expect(routeTopics("/explore", user, undefined)).toContain(
      "instance:explore",
    );
    expect(routeTopics("/-/profile/sessions", user, undefined)).toEqual([
      "user:7",
    ]);
    expect(routeTopics("/-/admin/users", user, undefined)).toEqual(["user:7"]);
    expect(
      routeTopics("/-/admin/users", { id: 1, is_admin: true }, undefined),
    ).toEqual(["user:1", "instance:admin", "instance:runners"]);
  });
});
