import { expect, test, type Page } from "@playwright/test";
import { mutate } from "./git-client";
import { workspace, type Workspace } from "./m5-m6";
import { pool, signedIn } from "./pool";
import type { components } from "../web/src/lib/api/schema";

type Schema = components["schemas"];

/**
 * Limited group visibility (docs/SECURITY.md §3): the second pooled account is a
 * Developer of one project only. It opens the private group's URL and sees the group
 * read-only with only its own project; a sibling project stays hidden, members are
 * listed without management controls, and settings answer "Page not found".
 */
test.describe.configure({ mode: "serial" });

let w: Workspace;
let member: Page;
let groupPath: string;

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  w = await workspace(browser, baseURL, "Limited");
  groupPath = "/" + w.group.full_path;
  await mutate<Schema["Project"]>(w.page, "/projects", {
    name: "Hiddensib",
    path: "hiddensib",
    visibility: "private",
    namespace_id: w.group.namespace_id,
  } satisfies Schema["CreateProject"]);
  member = await signedIn(browser, String(baseURL), pool()[1]);
  const me = (await (
    await member.request.get("/api/v1/user")
  ).json()) as Schema["User"];
  await mutate<Schema["Member"]>(w.page, w.api + "/members", {
    user_id: me.id,
    access_level: 30,
  } satisfies Schema["AddMember"]);
});

test.afterAll(() => {
  expect(w.errors, "Uncaught page errors").toEqual([]);
});

test("a project-only member sees the group with only their project", async () => {
  await member.goto(w.base);
  await member
    .getByRole("navigation", { name: "Breadcrumb" })
    .getByRole("link", { name: w.group.full_path })
    .click();
  await member.waitForURL(groupPath);
  await expect(
    member.getByText(/You are not a member of this group/),
  ).toBeVisible();
  const list = member.getByRole("list", { name: "Subgroups and projects" });
  await expect(list.getByRole("link")).toHaveText(["App"]);
  await expect(member.getByText("Hiddensib")).toHaveCount(0);
  await expect(member.getByRole("link", { name: "New project" })).toHaveCount(
    0,
  );
  await expect(member.getByRole("link", { name: "Settings" })).toHaveCount(0);
  const api = await member.request.get("/api/v1/groups/" + String(w.group.id));
  expect(api.status()).toBe(200);
  expect(((await api.json()) as Schema["Group"]).limited).toBe(true);
});

test("members are read-only and settings stay hidden", async () => {
  await member.goto(groupPath + "/-/settings/members");
  await expect(
    member.getByText("Who has access, directly or through a group."),
  ).toBeVisible();
  await expect(member.getByRole("button", { name: "Add member" })).toHaveCount(
    0,
  );
  await member.goto(groupPath + "/-/settings/general");
  await expect(member.getByText(/not found/i).first()).toBeVisible();
  for (const path of ["/runners", "/variables", "/hooks"]) {
    const response = await member.request.get(
      "/api/v1/groups/" + String(w.group.id) + path,
    );
    expect(response.status(), path).toBe(404);
  }
});
