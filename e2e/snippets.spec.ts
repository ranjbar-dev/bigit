import { expect as baseExpect, test, type Page } from "@playwright/test";
import { setup, shots } from "./m7";

// The whole suite runs these beside other specs on one stack: allow for load.
const expect = baseExpect.configure({ timeout: 15000 });

test.describe.configure({ mode: "serial", timeout: 90000 });

let page: Page;
let base: string;
let snippetUrl: string;
const errors: string[] = [];

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  ({ page, base } = await setup(browser, baseURL, "Snippets"));
  page.on("pageerror", (error) => errors.push(error.message));
});

test.afterAll(async () => {
  await page?.context().close();
});

const form = () => page.getByRole("form", { name: /^(New|Edit) snippet$/ });
async function type(name: string, text: string) {
  const editor = form().getByRole("textbox", { name });
  await editor.click();
  await page.keyboard.press("Control+A");
  await page.keyboard.press("Delete");
  await editor.pressSequentially(text);
}

test("a personal snippet with two files is created", async () => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/-/snippets");
  await expect(
    page.getByRole("heading", {
      name: "Store, share, and embed small pieces of code and text",
    }),
  ).toBeVisible();
  await page.getByRole("link", { name: "New snippet" }).first().click();
  await page.waitForURL("/-/snippets/new");
  await expect(
    form().getByRole("button", { name: "Create snippet" }),
  ).toBeEnabled();
  await form().getByLabel("Title").fill("Deploy notes");
  await form().getByLabel("Description (optional)").fill("How we **deploy**.");
  await form().getByLabel("File name 1").fill("deploy.sh");
  await type("Content of deploy.sh", "echo deploying");
  await form().getByRole("button", { name: "Add another file" }).click();
  await form().getByLabel("File name 2").fill("notes.md");
  await type("Content of notes.md", "# Notes");
  await form().getByLabel(/^Internal/).check();
  await shots(page, "snippet-form");
  await form().getByRole("button", { name: "Create snippet" }).click();
  await page.waitForURL(/\/-\/snippets\/\d+$/);
  snippetUrl = new URL(page.url()).pathname;
  await expect(page.getByRole("heading", { name: "Deploy notes" })).toBeVisible();
  await expect(page.locator("strong", { hasText: "deploy" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "deploy.sh" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "notes.md" })).toBeVisible();
  await expect(page.getByText("echo deploying")).toBeVisible();
  await expect(page.getByText("Internal").first()).toBeVisible();
  // The raw link serves the file as text.
  const raw = await page
    .getByRole("link", { name: "Open raw deploy.sh" })
    .getAttribute("href");
  expect(raw).toBeTruthy();
  const response = await page.request.get(raw ?? "");
  expect(response.status()).toBe(200);
  expect(await response.text()).toContain("echo deploying");
  // The clone URLs are the API's, built from the configured external URL and
  // SSH host (the dev stack's external URL is plain http://localhost:3000).
  const id = snippetUrl.split("/").at(-1) ?? "";
  const snippet = await page.request.get("/api/v1/snippets/" + id);
  expect(snippet.status()).toBe(200);
  const urls = (await snippet.json()) as {
    http_url_to_repo: string;
    ssh_url_to_repo: string;
  };
  expect(urls.http_url_to_repo).toMatch(
    new RegExp("^https?://[^/]+/snippets/" + id + "\\.git$"),
  );
  expect(urls.ssh_url_to_repo).toMatch(
    new RegExp("^(git@[^:]+:|ssh://git@[^/]+/)snippets/" + id + "\\.git$"),
  );
  await page.getByText("Clone", { exact: true }).click();
  await expect(page.getByLabel("Clone with HTTPS", { exact: true })).toHaveValue(
    urls.http_url_to_repo,
  );
  await expect(page.getByLabel("Clone with SSH", { exact: true })).toHaveValue(
    urls.ssh_url_to_repo,
  );
  await shots(page, "snippet-view");
});

test("the snippet is edited with a rename, a change and a removal", async () => {
  await page.getByRole("link", { name: "Edit", exact: true }).click();
  await page.waitForURL(snippetUrl + "/edit");
  await expect(form().getByRole("button", { name: "Save changes" })).toBeEnabled();
  await expect(form().getByLabel("File name 1")).toHaveValue("deploy.sh");
  await type("Content of deploy.sh", "echo deployed");
  await form().getByLabel("File name 2").fill("README.md");
  await form().getByRole("button", { name: "Add another file" }).click();
  await form().getByLabel("File name 3").fill("extra.txt");
  await type("Content of extra.txt", "temporary");
  await form().getByRole("button", { name: "Delete file extra.txt" }).click();
  await form().getByRole("button", { name: "Save changes" }).click();
  await page.waitForURL(snippetUrl);
  await expect(page.getByText("echo deployed")).toBeVisible();
  await expect(page.getByRole("heading", { name: "README.md" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "notes.md" })).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "extra.txt" })).toHaveCount(0);
  await page.goto("/-/snippets");
  await expect(
    page.getByRole("list", { name: "Snippets" }).getByRole("link", {
      name: "Deploy notes",
    }),
  ).toBeVisible();
  await shots(page, "snippet-list");
});

test("a project snippet is created and deleted", async () => {
  await page.goto(base + "/-/snippets");
  await page.getByRole("link", { name: "New snippet" }).first().click();
  await page.waitForURL(base + "/-/snippets/new");
  await expect(
    form().getByRole("button", { name: "Create snippet" }),
  ).toBeEnabled();
  await form().getByLabel("Title").fill("Query helper");
  await form().getByLabel("File name 1").fill("query.sql");
  await type("Content of query.sql", "select 1;");
  await form().getByRole("button", { name: "Create snippet" }).click();
  await page.waitForURL(new RegExp(base + "/-/snippets/\\d+$"));
  await expect(page.getByText("select 1;")).toBeVisible();
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await page
    .getByRole("dialog", { name: "Delete snippet?" })
    .getByRole("button", { name: "Delete snippet" })
    .click();
  await page.waitForURL(base + "/-/snippets");
  await expect(page.getByRole("link", { name: "Query helper" })).toHaveCount(0);
  await page.goto("/explore/snippets");
  await expect(
    page.getByRole("link", { name: "Explore snippets" }),
  ).toHaveAttribute("aria-current", "page");
  expect(errors).toEqual([]);
});
