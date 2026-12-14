import { randomBytes } from "node:crypto";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import type { Account } from "./account";
import { mutate, origin } from "./git-client";
import { pool, signedIn } from "./pool";

type Schema = components["schemas"];

/**
 * M9 keyboard shortcuts and the help pages: `?` opens the shortcuts dialog for
 * the page, `g i` navigates, keys typed into a comment never trigger
 * shortcuts, and /-/help renders the user guide with working internal links,
 * at 1280 and 375 px. One pooled account, no invitations.
 *
 * Set HELP_SHOTS=<directory> to save light/dark screenshots.
 */
test.describe.configure({ mode: "serial" });

let owner: Account;
let page: Page;
let base: string;
let issue: Schema["Issue"];
const errors: string[] = [];
const shots = process.env.HELP_SHOTS;

async function fits(width: number) {
  await page.setViewportSize({ width, height: 800 });
  await expect
    .poll(() => page.evaluate(() => document.documentElement.scrollWidth), {
      message: page.url() + " fits " + String(width) + " px",
    })
    .toBeLessThanOrEqual(width);
}

async function shoot(name: string) {
  if (!shots) return;
  mkdirSync(shots, { recursive: true });
  const size = page.viewportSize() ?? { width: 1280, height: 800 };
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await page.evaluate((dark) => {
      document.documentElement.classList.toggle("dark", dark);
    }, scheme === "dark");
    for (const width of [1280, 375]) {
      await page.setViewportSize({ width, height: 900 });
      await page.waitForTimeout(150);
      await page.screenshot({
        path: join(shots, name + "-" + scheme + "-" + String(width) + ".png"),
        fullPage: true,
      });
    }
  }
  await page.setViewportSize(size);
  await page.emulateMedia({ colorScheme: "light" });
  await page.evaluate(() => {
    document.documentElement.classList.remove("dark");
  });
}

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(90000);
  if (baseURL !== origin) throw new Error("Shortcut tests need local Compose");
  [owner] = pool();
  page = await signedIn(browser, baseURL, owner, "light");
  page.on("pageerror", (error) =>
    errors.push(page.url() + " " + error.message),
  );
  const suffix = randomBytes(5).toString("hex");
  const group = await mutate<Schema["Group"]>(page, "/groups", {
    name: "Keys " + suffix,
    path: "keys-" + suffix,
  } satisfies Schema["CreateGroup"]);
  const project = await mutate<Schema["Project"]>(page, "/projects", {
    name: "Keys",
    path: "keys",
    visibility: "private",
    namespace_id: group.namespace_id,
    initialize_with_readme: true,
  } satisfies Schema["CreateProject"]);
  base = "/" + project.full_path;
  issue = await mutate<Schema["Issue"]>(
    page,
    "/projects/" + String(project.id) + "/issues",
    { title: "Shortcut target" } satisfies Schema["CreateIssue"],
  );
});

test.afterAll(async () => {
  await page?.context().close();
});

test.afterEach(() => {
  expect(errors, "uncaught page errors").toEqual([]);
});

test("? shows the page's shortcuts and g i goes to the issues", async () => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(base);
  await expect(
    page.getByRole("heading", { name: "Keys" }).first(),
  ).toBeVisible();
  await page.evaluate(() => {
    (document.activeElement as HTMLElement | null)?.blur();
  });
  await page.keyboard.press("?");
  const dialog = page.getByRole("dialog", { name: "Keyboard shortcuts" });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole("region", { name: "Project" })).toContainText(
    "Go to the project’s issues",
  );
  await expect(dialog.getByRole("region", { name: "Global" })).toContainText(
    "Show keyboard shortcuts",
  );
  await shoot("shortcuts-dialog");
  await fits(375);
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await page.setViewportSize({ width: 1280, height: 800 });

  await page.keyboard.press("g");
  await page.keyboard.press("i");
  await expect(page).toHaveURL(new RegExp(base + "/-/issues$"));
  await expect(
    page.getByRole("heading", { name: "Issues" }).first(),
  ).toBeVisible();
});

test("keys typed in a comment never trigger shortcuts", async () => {
  await page.goto(base + "/-/issues/" + String(issue.iid));
  const box = page
    .getByRole("form", { name: "Add a comment" })
    .getByLabel("Comment", { exact: true });
  await box.click();
  await box.pressSequentially("Why? g i");
  await expect(box).toHaveValue("Why? g i");
  await expect(
    page.getByRole("dialog", { name: "Keyboard shortcuts" }),
  ).toHaveCount(0);
  await expect(page).toHaveURL(
    new RegExp("/-/issues/" + String(issue.iid) + "$"),
  );
  await box.fill("");
  // Outside the editor, `r` jumps into it.
  await page.getByRole("heading", { name: "Shortcut target" }).click();
  await page.keyboard.press("r");
  await expect(box).toBeFocused();
});

test("the avatar menu opens help and the shortcuts dialog", async () => {
  await page.goto(base);
  await page
    .getByRole("button", { name: "User menu for @" + owner.username })
    .click();
  await page.getByRole("menuitem", { name: "Keyboard shortcuts" }).click();
  await expect(
    page.getByRole("dialog", { name: "Keyboard shortcuts" }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await page
    .getByRole("button", { name: "User menu for @" + owner.username })
    .click();
  await page.getByRole("menuitem", { name: "Help" }).click();
  await expect(page).toHaveURL(/\/-\/help$/);
});

for (const width of [1280, 375]) {
  test(
    "help renders the guide with working links at " + String(width),
    async () => {
      await page.setViewportSize({ width, height: 800 });
      await page.goto("/-/help");
      await expect(
        page.getByRole("heading", { level: 1, name: "BiGit help" }),
      ).toBeVisible();
      await fits(width);
      if (width === 1280) await shoot("help-index");
      await page
        .getByRole("link", { name: "Keyboard shortcuts" })
        .first()
        .click();
      await expect(page).toHaveURL(/\/-\/help\/keyboard-shortcuts$/);
      await expect(
        page.getByRole("heading", { level: 1, name: "Keyboard shortcuts" }),
      ).toBeVisible();
      await fits(width);
      // An internal link with an anchor, rewritten from search.md#command-palette.
      await page
        .getByRole("link", { name: "Search", exact: true })
        .first()
        .click();
      await expect(page).toHaveURL(/\/-\/help\/search#command-palette$/);
      await expect(
        page.getByRole("heading", { level: 2, name: /Command palette/ }),
      ).toBeInViewport();
      await page.goto("/-/help/ci-cd");
      await expect(
        page.getByRole("button", { name: "Copy code" }).first(),
      ).toBeVisible();
      await fits(width);
      if (width === 1280) await shoot("help-ci-cd");
      // Unknown pages are not found, whatever the name (the streamed shell
      // answers 200 before the page decides, so check what is shown).
      for (const name of ["..%2Fadmin%2FBACKUP", "constructor", "index"]) {
        await page.goto("/-/help/" + name);
        await expect(
          page.getByText("This page could not be found."),
        ).toBeVisible();
      }
    },
  );
}
