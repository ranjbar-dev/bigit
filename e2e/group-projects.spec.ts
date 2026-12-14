import { expect, test, type Page } from "@playwright/test";
import { mutate } from "./git-client";
import { workspace, type Workspace } from "./m5-m6";
import { pool, signedIn } from "./pool";
import type { components } from "../web/src/lib/api/schema";

type Schema = components["schemas"];

/**
 * The group overview's "Subgroups and projects": a subgroup and the group's
 * projects are listed, search narrows the list, and the second pooled account
 * (not a member) sees neither the group nor its private project.
 */
test.describe.configure({ mode: "serial" });

let w: Workspace;
let outsider: Page;
let groupPath: string;

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  w = await workspace(browser, baseURL, "Overview");
  groupPath = "/" + w.group.full_path;
  await mutate<Schema["Group"]>(w.page, "/groups", {
    name: "Platform",
    path: "platform",
    parent_id: w.group.id,
  } satisfies Schema["CreateGroup"]);
  await mutate<Schema["Project"]>(w.page, "/projects", {
    name: "Website",
    path: "website",
    visibility: "internal",
    namespace_id: w.group.namespace_id,
  } satisfies Schema["CreateProject"]);
  outsider = await signedIn(browser, String(baseURL), pool()[1]);
});

test.afterAll(() => {
  expect(w.errors, "Uncaught page errors").toEqual([]);
});

test("lists subgroups, then projects, and search narrows the list", async () => {
  const { page } = w;
  await page.goto(groupPath);
  const list = page.getByRole("list", { name: "Subgroups and projects" });
  await expect(list.getByRole("link")).toHaveText([
    "Platform",
    "App",
    "Website",
  ]);
  await expect(list.getByRole("link", { name: "Website" })).toHaveAttribute(
    "href",
    groupPath + "/website",
  );
  await expect(list.getByText("internal")).toBeVisible();
  await expect(list.getByText("private")).toBeVisible();
  await page.getByLabel("Search by name").fill("web");
  await expect(list.getByRole("link")).toHaveText(["Website"]);
  await page.getByLabel("Search by name").fill("nothing-matches");
  await expect(page.getByText("No results found")).toBeVisible();
  await page.getByLabel("Search by name").fill("");
  await page.getByLabel("Sort projects by").selectOption("name_desc");
  await expect(list.getByRole("link")).toHaveText([
    "Platform",
    "Website",
    "App",
  ]);
  await list.getByRole("link", { name: "Platform" }).click();
  await page.waitForURL(groupPath + "/platform");
  await expect(page.getByText("This group has no projects yet")).toBeVisible();
  await expect(page.getByRole("link", { name: "New project" })).toHaveCount(2);
});

test("a non-member sees neither the group nor its private project", async () => {
  const response = await outsider.goto(groupPath);
  expect(response?.status()).toBeLessThan(500);
  await expect(outsider.locator("main")).toBeVisible();
  await expect(
    outsider.getByRole("list", { name: "Subgroups and projects" }),
  ).toHaveCount(0);
  await expect(outsider.getByRole("link", { name: "App" })).toHaveCount(0);
  const api = await outsider.request.get(
    "/api/v1/groups/" + String(w.group.id) + "/projects",
  );
  expect(api.status()).toBe(404);
});
