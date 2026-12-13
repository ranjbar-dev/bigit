import { expect, it } from "vitest";
import {
  filterQuery,
  filterSearch,
  hexColor,
  labelScope,
  listQuery,
  parseFilters,
  permissions,
  planningRoute,
  readableText,
  toggleLabel,
  type Project,
} from "./model";

const project: Project = {
  id: 7,
  namespace_id: 2,
  access_level: 10,
  visibility: "private",
  archived: false,
  merge_method: "merge",
  squash_option: "default_off",
  only_allow_merge_if_all_discussions_are_resolved: true,
  reset_approvals_on_push: true,
  remove_source_branch_after_merge: false,
  default_branch: "main",
  full_path: "eng/web",
  name: "Web",
};

it("round-trips GitLab-style issue list URLs", () => {
  const search =
    "?state=all&search=login+bug&author_username=ada&assignee_id=None&label_name%5B%5D=bug&label_name%5B%5D=priority%3A%3Ahigh&milestone_title=v1.0&confidential=yes&sort=updated_asc&cursor=abc";
  const filters = parseFilters(new URLSearchParams(search));
  expect(filters).toEqual({
    state: "all",
    sort: "updated_asc",
    search: "login bug",
    author: "ada",
    assignee: "None",
    labels: ["bug", "priority::high"],
    milestone: "v1.0",
    confidential: true,
    cursor: "abc",
  });
  expect(filterSearch(filters)).toBe(search);
  expect(listQuery(filters)).toEqual({
    search: "login bug",
    author_username: "ada",
    assignee_id: "None",
    assignee_username: undefined,
    labels: "bug,priority::high",
    milestone: "v1.0",
    confidential: true,
    state: "all",
    order_by: "updated_at",
    sort: "asc",
    cursor: "abc",
    per_page: 20,
  });
});

it("falls back to defaults and drops invalid values", () => {
  const filters = parseFilters(
    new URLSearchParams(
      "state=bogus&sort=nope&label_name[]=a,b&label_name[]=ok&label_name[]=ok&assignee_username=grace&confidential=maybe",
    ),
  );
  expect(filters).toMatchObject({
    state: "opened",
    sort: "created_date",
    labels: ["ok"],
    assignee: "grace",
    confidential: undefined,
  });
  expect(filterSearch(filters)).toBe(
    "?assignee_username=grace&label_name%5B%5D=ok",
  );
  expect(filterQuery(filters)).toMatchObject({
    assignee_username: "grace",
    assignee_id: undefined,
  });
  expect(
    parseFilters(new URLSearchParams("label_name[]=Any&label_name[]=x")).labels,
  ).toEqual(["Any"]);
});

it("keeps one label per scope, like the server", () => {
  expect(labelScope("priority::high")).toEqual({
    scope: "priority",
    value: "high",
  });
  expect(labelScope("a::b::c")).toEqual({ scope: "a::b", value: "c" });
  expect(labelScope("::x")).toBeUndefined();
  expect(labelScope("plain")).toBeUndefined();
  expect(toggleLabel(["bug", "priority::low"], "priority::high")).toEqual([
    "bug",
    "priority::high",
  ]);
  expect(toggleLabel(["bug", "priority::high"], "priority::high")).toEqual([
    "bug",
  ]);
  expect(toggleLabel(["bug"], "feature")).toEqual(["bug", "feature"]);
});

it("chooses a readable text colour for a label background", () => {
  expect(hexColor("#ABC")).toBe("#aabbcc");
  expect(hexColor("red")).toBeUndefined();
  expect(readableText("#ffffff")).toBe("#333238");
  expect(readableText("#eee600")).toBe("#333238");
  expect(readableText("#330066")).toBe("#ffffff");
  expect(readableText("#dc143c")).toBe("#ffffff");
});

it("accepts only known planning routes", () => {
  for (const route of [
    ["issues"],
    ["issues", "new"],
    ["issues", "12"],
    ["labels"],
    ["milestones"],
    ["milestones", "new"],
    ["milestones", "3"],
    ["milestones", "3", "edit"],
  ])
    expect(planningRoute(route)).toBe(true);
  for (const route of [
    ["issues", "0"],
    ["issues", "12", "edit"],
    ["issues", "x"],
    ["labels", "1"],
    ["milestones", "new", "edit"],
    ["boards"],
  ])
    expect(planningRoute(route)).toBe(false);
  // Groups list the issues of their projects, but issues live in projects.
  expect(planningRoute(["issues"], true)).toBe(true);
  expect(planningRoute(["issues", "new"], true)).toBe(false);
  expect(planningRoute(["issues", "1"], true)).toBe(false);
  expect(planningRoute(["labels"], true)).toBe(true);
});

it("mirrors the server's issue permissions", () => {
  const issue = {
    author: { id: 1, username: "a", name: "A" },
    assignees: [{ id: 2, username: "b", name: "B" }],
  };
  const guest = permissions(project, 9, issue);
  expect(guest).toMatchObject({
    metadata: false,
    update: false,
    comment: true,
  });
  expect(guest.moderate(9)).toBe(true);
  expect(guest.moderate(1)).toBe(false);
  expect(permissions(project, 2, issue).update).toBe(true);
  const reporter = permissions({ ...project, access_level: 20 }, 9, issue);
  expect(reporter).toMatchObject({ metadata: true, update: true });
  expect(reporter.moderate(1)).toBe(false);
  expect(permissions({ ...project, access_level: 40 }, 9).moderate(1)).toBe(
    true,
  );
  expect(
    permissions({ ...project, access_level: 50, archived: true }, 9),
  ).toMatchObject({
    metadata: false,
    update: false,
    comment: false,
  });
});
