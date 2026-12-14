import { expect, test } from "@playwright/test";
import { workspace, type Workspace } from "./m5-m6";
import { mainNav, sidebarLink } from "./sidebar";

/**
 * The grouped sidebar: the current page's section is open, the others are
 * closed until opened, a section opened by the viewer stays open on the next
 * page (localStorage, per context), and the icon-only sidebar opens a
 * section's pages in a menu. One pooled account.
 */
test.describe.configure({ mode: "serial" });

let w: Workspace;

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  w = await workspace(browser, baseURL, "Sidebar");
});

test.afterAll(() => {
  expect(w.errors, "Uncaught page errors").toEqual([]);
});

test("a closed section opens, navigates, and stays open", async () => {
  const { page, base } = w;
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(base + "/-/issues");
  const nav = mainNav(page);
  const plan = nav.getByRole("button", { name: "Plan", exact: true });
  const build = nav.getByRole("button", { name: "Build", exact: true });
  await expect(plan).toHaveAttribute("aria-expanded", "true");
  await expect(build).toHaveAttribute("aria-expanded", "false");
  await expect(nav.getByRole("link", { name: "Pipelines" })).toHaveCount(0);
  // Keyboard: the section header is a real button.
  await build.focus();
  await page.keyboard.press("Enter");
  await expect(build).toHaveAttribute("aria-expanded", "true");
  await nav.getByRole("link", { name: "Pipelines", exact: true }).click();
  await page.waitForURL(base + "/-/pipelines");
  await expect(
    nav.getByRole("link", { name: "Pipelines", exact: true }),
  ).toHaveAttribute("aria-current", "page");
  // Opened by the viewer: still open after a reload on another section's page.
  await page.goto(base + "/-/labels");
  await expect(build).toHaveAttribute("aria-expanded", "true");
  await expect(plan).toHaveAttribute("aria-expanded", "false");
  // The helper opens closed sections for other specs.
  await (await sidebarLink(page, "Tags")).click();
  await page.waitForURL(base + "/-/tags");
});

test("the icon-only sidebar opens a section's pages in a menu", async () => {
  const { page, base } = w;
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(base);
  await page.getByRole("button", { name: "Toggle sidebar" }).click();
  const deploy = mainNav(page).getByRole("button", { name: "Deploy" });
  await deploy.click();
  const menu = page.getByRole("menu");
  await menu.getByRole("menuitem", { name: "Releases" }).click();
  await page.waitForURL(base + "/-/releases");
});
