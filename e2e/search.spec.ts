import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { gitClient, mutate } from "./git-client";
import { personalToken, shoot, until, workspace, type Workspace } from "./m5-m6";

type Schema = components["schemas"];

/**
 * M6 search against the dev stack: a project, an issue and a code symbol
 * pushed by this test are found through the search page, the header field
 * and the command palette. The index is asynchronous, so each lookup polls
 * with a deadline. One pooled account, no invitations.
 */
test.describe.configure({ mode: "serial" });

let w: Workspace;
let root: string;
let symbol: string;
let issueTitle: string;

/** Reloads `url` until `found` is visible or the deadline passes. */
async function eventually(page: Page, url: string, found: () => Promise<boolean>) {
  await until(
    async () => {
      await page.goto(url);
      await expect(
        page
          .getByText(/^Showing results/)
          .or(page.getByRole("heading", { name: /We couldn’t find any/ }))
          .or(page.getByText("Search is temporarily unavailable")),
      ).toBeVisible();
      return found();
    },
    Boolean,
    "indexed: " + url,
    90000,
  );
}

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(150000);
  w = await workspace(browser, baseURL, "Search");
  // Letters only: digits would split the identifier into several terms.
  const letters = w.suffix.replace(/[0-9]/g, (d) => "ghijklmnop"[Number(d)]);
  symbol = "zebra" + letters + "Parser";
  issueTitle = "Quasar " + w.suffix + " overflow";
  await mutate<Schema["Issue"]>(w.page, w.api + "/issues", {
    title: issueTitle,
    description: "Found while testing search.",
  });
  const pat = await personalToken(w.page, "Search e2e " + w.suffix, [
    "read_repository",
    "write_repository",
  ]);
  root = mkdtempSync(join(tmpdir(), "bigit-search-"));
  const git = gitClient(root, w.owner.username, pat);
  git("", ["clone", "https://localhost:8443/" + w.project.full_path + ".git", "https"]);
  writeFileSync(
    join(root, "https", "parser.ts"),
    [
      "// Parses 😀 emoji-safe input.",
      "export function " + symbol + "(input: string) {",
      "  return input.split(',');",
      "}",
      "",
    ].join("\n"),
  );
  git("https", ["add", "-A"]);
  git("https", [
    "-c",
    "user.name=" + w.owner.username,
    "-c",
    "user.email=" + w.owner.username + "@example.test",
    "commit",
    "-m",
    "Add the parser",
  ]);
  git("https", ["push", "origin", "HEAD:refs/heads/main"]);
});

test.afterAll(() => {
  if (root) rmSync(root, { recursive: true, force: true });
  expect(w.errors, "Uncaught page errors").toEqual([]);
});

test("find code with highlighted matches and line links", async () => {
  test.setTimeout(150000);
  const { page, project } = w;
  const url =
    "/search?search=" + symbol + "&scope=blobs&project_id=" +
    encodeURIComponent(project.full_path);
  const code = page.getByRole("list", { name: "Code" });
  await eventually(page, url, async () => (await code.count()) > 0);
  await expect(page.getByText("Project:")).toBeVisible();
  await expect(code.getByRole("link", { name: /parser\.ts/ })).toBeVisible();
  const mark = code.locator("mark").first();
  await expect(mark).toHaveText(new RegExp(symbol, "i"));
  const line = code.getByRole("link", { name: "Line 2" });
  await expect(line).toHaveAttribute(
    "href",
    "/" + project.full_path + "/-/blob/main/parser.ts#L2",
  );
  await page.getByText("Code search filters").click();
  await expect(page.getByText("extension:", { exact: false }).first()).toBeVisible();
  await shoot(page, "search-code");
  // Removing the project scope searches all of BiGit.
  await page.getByRole("link", { name: "Search all of BiGit instead" }).click();
  await expect(page).not.toHaveURL(/project_id=/);
});

test("find the issue and the project through the scope tabs", async () => {
  test.setTimeout(150000);
  const { page, project } = w;
  const issues = page.getByRole("list", { name: "Issues" });
  await eventually(
    page,
    "/search?search=" + encodeURIComponent("Quasar " + w.suffix) + "&scope=issues",
    async () => (await issues.getByRole("link", { name: issueTitle }).count()) > 0,
  );
  await expect(
    page.getByRole("navigation", { name: "Search scopes" }).getByRole("link", { name: "Issues" }),
  ).toHaveAttribute("aria-current", "page");
  await shoot(page, "search-issues");
  await page
    .getByRole("navigation", { name: "Search scopes" })
    .getByRole("link", { name: "Projects" })
    .click();
  await expect(page).toHaveURL(/scope=projects/);
  await page.getByRole("searchbox", { name: "Search for" }).fill(w.suffix);
  await page
    .getByRole("search", { name: "Search BiGit" })
    .getByRole("button", { name: "Search" })
    .click();
  const projects = page.getByRole("list", { name: "Projects" });
  await eventually(
    page,
    "/search?search=" + w.suffix + "&scope=projects",
    async () => (await projects.getByRole("link", { name: project.full_path }).count()) > 0,
  );
  await expect(page.getByRole("heading", { name: "Search" })).toBeVisible();
});

test("empty state, header field and command palette", async () => {
  const { page, base, project } = w;
  await page.goto("/search?search=nothing" + w.suffix + "matches&scope=issues");
  await expect(
    page.getByRole("heading", { name: /We couldn’t find any issues matching/ }),
  ).toBeVisible();
  await page.goto(base);
  const header = page.getByRole("searchbox", { name: "Search this project" });
  await header.fill(symbol);
  await header.press("Enter");
  await expect(page).toHaveURL(/\/search\?/);
  expect(new URL(page.url()).searchParams.get("project_id")).toBe(project.full_path);
  await page.goto(base);
  await page.getByRole("button", { name: "Open command palette" }).click();
  const palette = page.getByRole("dialog");
  await palette.getByRole("combobox").fill(w.suffix);
  await expect(
    palette.getByRole("option", { name: "Search for “" + w.suffix + "” in this project" }),
  ).toBeVisible();
  const all = palette.getByRole("option", {
    name: "Search for “" + w.suffix + "” in all of BiGit",
  });
  await expect(all).toBeVisible();
  // Top project matches arrive after a short debounce.
  await expect(palette.getByRole("option", { name: project.full_path })).toBeVisible();
  await shoot(page, "search-palette");
  await all.click();
  await expect(page).toHaveURL(new RegExp("/search\\?search=" + w.suffix));
});
