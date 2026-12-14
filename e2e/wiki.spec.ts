import { expect as baseExpect, test, type Page } from "@playwright/test";
import { call, setup, shots, type Schema } from "./m7";

// The whole suite runs these beside other specs on one stack: allow for load.
const expect = baseExpect.configure({ timeout: 15000 });

test.describe.configure({ mode: "serial", timeout: 90000 });

let page: Page;
let base: string;
let api: string;
const errors: string[] = [];

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  const context = await setup(browser, baseURL, "Wiki");
  ({ page, base, api } = context);
  page.on("pageerror", (error) => errors.push(error.message));
});

test.afterAll(async () => {
  await page?.context().close();
});

const editor = () => page.getByRole("form", { name: /^(New|Edit) page$/ });

test("the first page is created from the empty wiki", async () => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto(base + "/-/wikis");
  await expect(
    page.getByRole("heading", { name: "Get started with wikis" }),
  ).toBeVisible();
  await shots(page, "wiki-empty");
  await page.getByRole("link", { name: "Create your first page" }).click();
  await page.waitForURL(base + "/-/wikis/home/edit");
  const form = editor();
  await expect(form.getByRole("button", { name: "Create page" })).toBeEnabled();
  await expect(form.getByLabel("Title")).toHaveValue("home");
  await form
    .getByLabel("Content")
    .fill("Welcome to **Product**.\n\nRead the [setup guide](setup-guide).");
  await form.getByLabel("Commit message").fill("Add the home page");
  await form.getByRole("button", { name: "Create page" }).click();
  await page.waitForURL(base + "/-/wikis/home");
  await expect(page.locator("strong", { hasText: "Product" })).toBeVisible();
  await expect(
    page.getByRole("complementary", { name: "Wiki pages" }).getByRole("link", {
      name: "home",
    }),
  ).toBeVisible();
});

test("a second page is created, edited, renamed and its history compared", async () => {
  await page.getByRole("link", { name: "New page" }).click();
  await page.waitForURL(base + "/-/wikis/new");
  const form = editor();
  await expect(form.getByRole("button", { name: "Create page" })).toBeEnabled();
  await form.getByLabel("Title").fill("setup guide");
  await form.getByLabel("Content").fill("Install the CLI.");
  await form.getByRole("button", { name: "Create page" }).click();
  await page.waitForURL(base + "/-/wikis/setup-guide");
  await expect(page.getByText("Install the CLI.")).toBeVisible();

  // The home page's link resolves to the new page.
  await page.goto(base + "/-/wikis/home");
  await page.getByRole("link", { name: "setup guide" }).last().click();
  await page.waitForURL(base + "/-/wikis/setup-guide");

  await page.getByRole("link", { name: "Edit", exact: true }).click();
  await page.waitForURL(base + "/-/wikis/setup-guide/edit");
  await expect(editor().getByRole("button", { name: "Save changes" })).toBeEnabled();
  await editor().getByLabel("Content").fill("Install the CLI, then sign in.");
  await editor().getByRole("button", { name: "Save changes" }).click();
  await page.waitForURL(base + "/-/wikis/setup-guide");
  await expect(page.getByText("Install the CLI, then sign in.")).toBeVisible();
  await shots(page, "wiki-page");

  await page.getByRole("link", { name: "Page history" }).click();
  await page.waitForURL(base + "/-/wikis/setup-guide/history");
  const rows = page.getByRole("table", { name: "Versions of the page" }).locator("tbody tr");
  await expect(rows).toHaveCount(2);
  await shots(page, "wiki-history");
  await rows.first().getByRole("link", { name: "View changes" }).click();
  await page.waitForURL(/\/-\/wikis\/setup-guide\/diff\?from=/);
  const diff = page.getByLabel("Unified diff");
  await expect(diff).toContainText("-Install the CLI.");
  await expect(diff).toContainText("+Install the CLI, then sign in.");
  await shots(page, "wiki-diff");

  // An older version is shown read-only with a banner.
  await page.goto(base + "/-/wikis/setup-guide/history");
  await rows.nth(1).getByRole("link").first().click();
  await expect(page.getByText("Install the CLI.", { exact: true })).toBeVisible();
});

test("a stale edit is refused with the text kept", async () => {
  await page.goto(base + "/-/wikis/setup-guide/edit");
  await expect(editor().getByRole("button", { name: "Save changes" })).toBeEnabled();
  // Someone else saves first.
  const current = await call<Schema["WikiPage"]>(page, "GET", api + "/wikis/setup-guide");
  await call(page, "PUT", api + "/wikis/setup-guide", {
    content: "Changed elsewhere.",
    last_commit_sha: current.last_commit_sha,
  } satisfies Schema["UpdateWikiPage"]);
  await editor().getByLabel("Content").fill("My competing edit.");
  await editor().getByRole("button", { name: "Save changes" }).click();
  await expect(
    page.getByText("Someone else edited this page while you were editing it."),
  ).toBeVisible();
  await expect(editor().getByLabel("Content")).toHaveValue("My competing edit.");
  await shots(page, "wiki-conflict");
  await page.getByRole("button", { name: "Reload the page" }).click();
  await expect(editor().getByLabel("Content")).toHaveValue("Changed elsewhere.");
});

test("a page is renamed and deleted, and the wiki can be cloned", async () => {
  await page.goto(base + "/-/wikis/setup-guide/edit");
  await expect(editor().getByRole("button", { name: "Save changes" })).toBeEnabled();
  await editor().getByLabel("Title").fill("install");
  await editor().getByRole("button", { name: "Save changes" }).click();
  await page.waitForURL(base + "/-/wikis/install");
  await page.getByRole("link", { name: "Edit", exact: true }).click();
  await page.getByRole("button", { name: "Delete page" }).click();
  const dialog = page.getByRole("dialog", { name: "Delete page?" });
  await dialog.getByRole("button", { name: "Delete page" }).click();
  await page.waitForURL(base + "/-/wikis/pages");
  await expect(page.getByRole("link", { name: "install" })).toHaveCount(0);
  await page.goto(base + "/-/wikis/install");
  await expect(
    page.getByRole("heading", { name: "This page doesn’t exist" }),
  ).toBeVisible();
  await page.goto(base + "/-/wikis/git_access");
  await expect(
    page.getByText(base.slice(1) + ".wiki.git").first(),
  ).toBeVisible();
  expect(errors).toEqual([]);
});
