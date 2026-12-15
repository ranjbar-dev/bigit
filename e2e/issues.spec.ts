import { randomBytes } from "node:crypto";
import { expect, test, type BrowserContext, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { type Account, confidential } from "./account";
import { pool, signedIn } from "./pool";
import { sidebarLink } from "./sidebar";
import { chooseUser, openUserPicker, userOption } from "./user-picker";

type Schema = components["schemas"];
const origin = "http://localhost:3000";

/** A JSON API call from the signed-in browser context (cookies and CSRF). */
async function call<T>(
  page: Page,
  method: string,
  endpoint: string,
  data?: object,
): Promise<T> {
  const response = await confidential(method + " " + endpoint, async () => {
    const csrf = await page.request.get("/api/v1/csrf");
    expect(csrf.status()).toBe(200);
    const { token }: Schema["Csrf"] = await csrf.json();
    return page.request.fetch("/api/v1" + endpoint, {
      method,
      data,
      headers: { Origin: origin, "X-CSRF-Token": token },
      maxRedirects: 0,
    });
  });
  expect(response.status(), method + " " + endpoint).toBe(200);
  return response.json();
}

async function noHorizontalOverflow(page: Page) {
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(page.viewportSize()?.width ?? 0);
}

test.describe.configure({ mode: "serial" });

let owner: Account;
let guest: Account;
let ownerContext: BrowserContext;
let guestContext: BrowserContext;
let page: Page;
let guestPage: Page;
let project: Schema["Project"];
let base: string;
let groupBase: string;
let secret: Schema["Issue"];
const errors: string[] = [];

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  if (baseURL !== origin)
    throw new Error("Provision accounts only on the local Compose stack");
  [owner, guest] = pool();
  page = await signedIn(browser, baseURL, owner, "light");
  guestPage = await signedIn(browser, baseURL, guest, "dark");
  ownerContext = page.context();
  guestContext = guestPage.context();
  for (const p of [page, guestPage])
    p.on("pageerror", (error) => errors.push(error.message));
  const suffix = randomBytes(5).toString("hex");
  const group = await call<Schema["Group"]>(page, "POST", "/groups", {
    name: "Plan " + suffix,
    path: "plan-" + suffix,
  } satisfies Schema["CreateGroup"]);
  project = await call<Schema["Project"]>(page, "POST", "/projects", {
    name: "Roadmap",
    path: "roadmap",
    visibility: "private",
    namespace_id: group.namespace_id,
  } satisfies Schema["CreateProject"]);
  base = "/" + project.full_path;
  groupBase = "/" + group.full_path;
  const me = await call<Schema["User"]>(guestPage, "GET", "/user");
  await call(page, "POST", "/projects/" + String(project.id) + "/members", {
    user_id: me.id,
    access_level: 10,
  } satisfies Schema["AddMember"]);
});

test.afterAll(async () => {
  await ownerContext?.close();
  await guestContext?.close();
});

test("labels and a milestone are managed from their pages", async () => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto(base + "/-/labels");
  await expect(
    page.getByRole("heading", { name: "Use labels to organize issues" }),
  ).toBeVisible();
  for (const [title, color] of [
    ["bug", "#dc143c"],
    ["priority::high", "#ed9121"],
    ["priority::low", "#009966"],
  ]) {
    await page
      .getByRole("button", { name: "New label", exact: true })
      .first()
      .click();
    const form = page.getByRole("form", { name: "New label" });
    await form.getByLabel("Title").fill(title);
    await form.getByRole("button", { name: "Use color " + color }).click();
    await expect(form.getByLabel("Background color")).toHaveValue(color);
    await form.getByRole("button", { name: "Create label" }).click();
    await expect(form).toBeHidden();
  }
  const labels = page.getByRole("list").filter({ hasText: "bug" });
  await expect(labels.getByText("high", { exact: true })).toBeVisible();
  await expect(labels.getByText("low", { exact: true })).toBeVisible();

  await page.goto(base + "/-/milestones");
  await page.getByRole("link", { name: "New milestone" }).first().click();
  await page.waitForURL(base + "/-/milestones/new");
  await page.getByLabel("Title").fill("Release 1.0");
  await page.getByLabel("Due date").fill("2099-01-31");
  await page.getByLabel("Description").fill("Ship the **first** release.");
  await page.getByRole("button", { name: "Create milestone" }).click();
  await page.waitForURL(/\/-\/milestones\/\d+$/);
  await expect(
    page.getByRole("heading", { level: 1, name: "Release 1.0" }),
  ).toBeVisible();
  await expect(page.locator("strong", { hasText: "first" })).toBeVisible();
  await expect(page.getByRole("progressbar")).toHaveAttribute(
    "aria-valuenow",
    "0",
  );
});

test("an issue is created with Markdown, labels, a milestone and an assignee", async () => {
  await page.goto(base + "/-/issues");
  await expect(
    page.getByRole("heading", { name: /Use issues to collaborate/ }),
  ).toBeVisible();
  await page.getByRole("link", { name: "New issue" }).first().click();
  await page.waitForURL(base + "/-/issues/new");
  await page.getByLabel("Title (required)").fill("Login page breaks on Safari");
  const description = page.getByLabel("Description", { exact: true });
  await description.fill("The login button");
  await description.press("Control+a");
  await page.getByRole("button", { name: /^Add bold text/ }).click();
  await expect(description).toHaveValue("**The login button**");
  await description.press("End");
  await description.pressSequentially(
    " fails.\n\n- [ ] reproduce\n- [x] report\n\ncc @" + guest.username,
  );
  await page.getByRole("button", { name: "Edit labels" }).click();
  await page.getByRole("checkbox", { name: /bug/ }).check();
  await page.getByRole("checkbox", { name: /priority::high/ }).check();
  await page.getByRole("button", { name: "Close labels" }).click();
  await page.getByRole("button", { name: "Edit milestone" }).click();
  await page.getByRole("radio", { name: "Release 1.0" }).click();
  await expect(page.getByRole("region", { name: "Milestone" })).toContainText(
    "Release 1.0",
  );
  await page.getByRole("button", { name: "Edit assignees" }).click();
  const assignees = await chooseUser(page, "Search assignees", guest.username);
  await expect(userOption(assignees, guest.username)).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await page.getByRole("button", { name: "Create issue" }).click();
  await page.waitForURL(base + "/-/issues/1");
  await expect(
    page.getByRole("heading", {
      level: 1,
      name: "Login page breaks on Safari",
    }),
  ).toBeVisible();
  const body = page.locator("header .md");
  await expect(body.locator("strong")).toHaveText("The login button");
  await expect(body.locator("input[type=checkbox]")).toHaveCount(2);
  await expect(body).toContainText("cc @" + guest.username);
  // Mentions of members are rendered as links to the user.
  const mention = body.locator("a.gfm-project_member", {
    hasText: "@" + guest.username,
  });
  await expect(mention).toHaveCount(1);
  await expect(mention).toHaveAttribute(
    "href",
    new RegExp("/" + guest.username + "$"),
  );
  const sidebar = page.getByRole("complementary", { name: "Issue details" });
  await expect(
    sidebar.getByRole("list", { name: "Applied labels" }),
  ).toContainText("bug");
  await expect(
    sidebar.getByRole("link", { name: "Release 1.0" }),
  ).toBeVisible();
  await expect(sidebar.getByText(guest.username).first()).toBeVisible();

  const id = String(project.id);
  await call(page, "POST", "/projects/" + id + "/issues", {
    title: "Second issue about search",
    labels: ["priority::low"],
  } satisfies Schema["CreateIssue"]);
  secret = await call<Schema["Issue"]>(
    page,
    "POST",
    "/projects/" + id + "/issues",
    {
      title: "Confidential security report",
      confidential: true,
    } satisfies Schema["CreateIssue"],
  );
});

test("the issue list filters, sorts and keeps its state in the URL", async () => {
  await page.goto(base + "/-/issues");
  const tabs = page.getByRole("navigation", { name: "Issue state" });
  await expect(tabs.getByRole("link", { name: /Open\s*3/ })).toBeVisible();
  const list = page.getByRole("list", { name: "Issues" });
  const rows = list.locator(":scope > li");
  await expect(rows).toHaveCount(3);
  await expect(list.getByText("Confidential", { exact: true })).toHaveCount(1);

  await page.getByLabel("Search issues").fill("search");
  await page.getByLabel("Search issues").press("Enter");
  await page.waitForURL(/search=search/);
  await expect(rows).toHaveCount(1);
  await expect(list).toContainText("Second issue about search");

  await page
    .getByRole("button", { name: "Remove filter Search: search" })
    .click();
  await page.waitForURL(base + "/-/issues");
  await expect(rows).toHaveCount(3);

  await page.getByRole("button", { name: "Filters" }).click();
  // The author filter lists the project's people before anything is typed.
  const authors = await openUserPicker(page, "Author");
  await expect(authors.list.getByRole("option").first()).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(authors.field).toHaveAttribute("aria-expanded", "false");
  await page.getByRole("checkbox", { name: /priority::high/ }).check();
  await page.getByRole("button", { name: "Apply filters" }).click();
  await page.waitForURL(/label_name%5B%5D=priority%3A%3Ahigh/);
  await expect(rows).toHaveCount(1);
  await expect(
    page.getByRole("list", { name: "Active filters" }),
  ).toContainText("high");

  await page.goBack();
  await page.waitForURL(base + "/-/issues");
  await expect(rows).toHaveCount(3);
  await page.goForward();
  await expect(rows).toHaveCount(1);

  await page.goto(base + "/-/issues?sort=created_asc");
  await expect(page.getByLabel("Sort by")).toHaveValue("created_asc");
  await expect(rows.first()).toContainText("Login page breaks on Safari");
  await page.getByLabel("Sort by").selectOption("created_date");
  await page.waitForURL(base + "/-/issues");
  await expect(rows.first()).toContainText("Confidential security report");

  await page.getByRole("button", { name: "Bulk edit" }).click();
  await page.getByRole("checkbox", { name: "Select issue #2" }).check();
  const bulk = page.getByRole("form", { name: "Bulk edit issues" });
  await expect(bulk).toContainText("1 issue selected");
  await bulk.getByLabel("Add label").selectOption("bug");
  await bulk.getByRole("button", { name: "Update selected" }).click();
  await expect(bulk).toBeHidden();
  await expect(
    rows.filter({ hasText: "Second issue about search" }),
  ).toContainText("bug");

  await page.goto(base + "/-/issues?search=nothing-matches-this");
  await expect(
    page.getByRole("heading", { name: "No results found" }),
  ).toBeVisible();
});

test("the group lists the issues and merge requests of its projects", async () => {
  await page.goto(groupBase);
  // In the group sidebar's Plan section, closed on the overview.
  await (await sidebarLink(page, "Issues")).click();
  await page.waitForURL(groupBase + "/-/issues");
  await expect(
    page.getByRole("heading", { level: 1, name: "Issues" }),
  ).toBeVisible();
  const list = page.getByRole("list", { name: "Issues" });
  const rows = list.locator(":scope > li");
  await expect(rows).toHaveCount(3);
  // Group lists show the full reference and link into the project.
  await expect(list).toContainText(project.full_path + "#2");
  await page.getByLabel("Search issues").fill("search");
  await page.getByLabel("Search issues").press("Enter");
  await page.waitForURL(/search=search/);
  await expect(rows).toHaveCount(1);
  await rows.getByRole("link", { name: "Second issue about search" }).click();
  await page.waitForURL(base + "/-/issues/2");

  await page.goto(groupBase + "/-/merge_requests");
  await expect(
    page.getByRole("heading", { name: "There are no open merge requests" }),
  ).toBeVisible();
  // The project guest is not a group member: the group stays hidden.
  const hidden = await guestPage.request.get(
    "/api/v1/groups/" + encodeURIComponent(groupBase.slice(1)) + "/issues",
  );
  expect(hidden.status()).toBe(404);
});

test("sidebar edits, comments, threads, reactions and state changes", async () => {
  await page.goto(base + "/-/issues/1");
  const sidebar = page.getByRole("complementary", { name: "Issue details" });
  await sidebar.getByRole("button", { name: "Edit labels" }).click();
  await sidebar.getByRole("checkbox", { name: /priority::low/ }).check();
  await expect(
    sidebar.getByRole("checkbox", { name: /priority::high/ }),
  ).not.toBeChecked();
  await sidebar.getByRole("button", { name: "Close labels" }).click();
  const applied = sidebar.getByRole("list", { name: "Applied labels" });
  await expect(applied).toContainText("low");
  await expect(applied).not.toContainText("high");
  await sidebar.getByRole("button", { name: "Edit due date" }).click();
  await sidebar.locator("input[type=date]").fill("2099-02-15");
  await sidebar.getByRole("button", { name: "Save", exact: true }).click();
  await expect(sidebar.getByText("2099")).toBeVisible();

  const activity = page.getByRole("list", { name: "Activity" });
  await expect(activity).toContainText("priority::low");

  const composer = page.getByRole("form", { name: "Add a comment" });
  await composer
    .getByLabel("Comment", { exact: true })
    .fill("Looks reproducible on **macOS**.");
  await composer.getByRole("button", { name: "Comment", exact: true }).click();
  const comment = page
    .getByRole("article")
    .filter({ hasText: "Looks reproducible on macOS." });
  await expect(comment).toHaveCount(1);

  await composer.getByRole("button", { name: "Choose comment type" }).click();
  await page.getByRole("menuitem", { name: /Start thread/ }).click();
  await composer
    .getByLabel("Comment", { exact: true })
    .fill("Should we block the release?");
  await composer.getByRole("button", { name: "Start thread" }).click();
  const thread = page.getByRole("list", { name: "Thread" });
  await expect(thread).toContainText("Should we block the release?");
  await thread.getByRole("button", { name: "Reply…" }).click();
  await thread
    .getByLabel("Reply", { exact: true })
    .fill("Yes, until it is fixed.");
  await thread.getByRole("button", { name: "Reply", exact: true }).click();
  await expect(thread).toContainText("Yes, until it is fixed.");
  await thread.getByRole("button", { name: "Resolve thread" }).click();
  await expect(
    page.getByRole("button", { name: /Thread resolved/ }),
  ).toBeVisible();

  const reactions = page.getByRole("group", { name: "Reactions" }).first();
  await reactions.getByRole("button", { name: "Add reaction" }).click();
  await page.getByRole("menuitem", { name: "React with thumbsup" }).click();
  const thumbs = reactions.getByRole("button", { name: /👍 1 reaction/ });
  await expect(thumbs).toHaveAttribute("aria-pressed", "true");

  // Deep-linked note anchors resolve after the timeline loads.
  const anchor = await comment.getAttribute("id");
  expect(anchor).toMatch(/^note_\d+$/);
  await page.goto(base + "/-/issues/1#" + String(anchor));
  await expect(page.locator("#" + String(anchor))).toBeInViewport();

  await composer
    .getByLabel("Comment", { exact: true })
    .fill("Closing as a duplicate.");
  await composer.getByRole("button", { name: "Comment & close issue" }).click();
  await expect(page.getByText("Closed", { exact: true }).first()).toBeVisible();
  await expect(activity).toContainText("Closing as a duplicate.");
  await page.getByRole("button", { name: "Reopen issue" }).first().click();
  await expect(page.getByText("Open", { exact: true }).first()).toBeVisible();
});

test("a guest gets to-dos, cannot edit metadata and cannot see confidential issues", async () => {
  await guestPage.setViewportSize({ width: 1280, height: 900 });
  await guestPage.goto("/dashboard/todos");
  // Assignment and the mention each create a to-do.
  const todos = guestPage.getByRole("list", { name: "To-do items" });
  const items = todos.getByRole("listitem");
  await expect(items.first()).toContainText("Login page breaks on Safari");
  await expect(todos).toContainText("assigned you");
  const pending = await items.count();
  await items
    .first()
    .getByRole("button", { name: /^Mark as done/ })
    .click();
  await expect(items).toHaveCount(pending - 1);
  if (pending > 1)
    await guestPage.getByRole("button", { name: "Mark all as done" }).click();
  await expect(
    guestPage.getByRole("heading", { name: "Your to-do list is empty" }),
  ).toBeVisible();
  await guestPage.getByRole("link", { name: "Done", exact: true }).click();
  await expect(todos).toContainText("Login page breaks on Safari");

  await guestPage.goto(base + "/-/issues/1");
  const sidebar = guestPage.getByRole("complementary", {
    name: "Issue details",
  });
  await expect(sidebar).toBeVisible();
  await expect(
    sidebar.getByRole("button", { name: "Edit labels" }),
  ).toHaveCount(0);
  await expect(sidebar).toContainText("at least the Reporter role");

  await guestPage.goto(base + "/-/issues/" + String(secret.iid));
  await expect(
    guestPage.getByRole("heading", { name: "Page not found" }),
  ).toBeVisible();
  expect(
    await guestPage.evaluate(
      async (path) => (await fetch(path)).status,
      "/api/v1/projects/" +
        String(project.id) +
        "/issues/" +
        String(secret.iid),
    ),
  ).toBe(404);
  await guestPage.goto(base + "/-/issues");
  await expect(
    guestPage.getByRole("list", { name: "Issues" }),
  ).not.toContainText("Confidential security report");
});

test("issue list and detail fit a 375 px screen", async () => {
  await page.setViewportSize({ width: 375, height: 800 });
  for (const path of [
    "/-/issues",
    "/-/issues/1",
    "/-/labels",
    "/-/milestones",
  ]) {
    await page.goto(base + path);
    await expect(page.getByRole("heading", { level: 1 }).first()).toBeVisible();
    await noHorizontalOverflow(page);
  }
  expect(errors).toEqual([]);
});
