import { expect as baseExpect, test, type Locator, type Page } from "@playwright/test";
import { call, setup, shots, type Schema } from "./m7";

// The whole suite runs these beside other specs on one stack: allow for load.
const expect = baseExpect.configure({ timeout: 15000 });

test.describe.configure({ mode: "serial", timeout: 90000 });

let page: Page;
let base: string;
let api: string;
let groupPath: string;
const errors: string[] = [];

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  const context = await setup(browser, baseURL, "Boards");
  page = context.page;
  base = context.base;
  api = context.api;
  groupPath = "/" + context.group.full_path;
  page.on("pageerror", (error) => errors.push(error.message));
  for (const [name, color] of [
    ["Doing", "#1f75cb"],
    ["Review", "#9e5400"],
  ])
    await call(page, "POST", api + "/labels", {
      name,
      color,
    } satisfies Schema["CreateLabel"]);
  for (const [title, labels] of [
    ["Write the spec", []],
    ["Build the parser", ["Doing"]],
    ["Fix the crash", ["Doing"]],
    ["Ship the docs", []],
  ] as const)
    await call(page, "POST", api + "/issues", {
      title,
      labels: [...labels],
    } satisfies Schema["CreateIssue"]);
});

test.afterAll(async () => {
  await page?.context().close();
});

const list = (name: string) =>
  page.getByRole("listitem").filter({
    has: page.getByRole("heading", { name: name + " list" }),
  });
const cards = (column: Locator) => column.getByTestId("board-card");
const card = (column: Locator, title: string) =>
  cards(column).filter({ hasText: title });

async function drag(from: Locator, to: Locator) {
  const start = await from.boundingBox();
  const end = await to.boundingBox();
  if (!start || !end) throw new Error("The card or list is not visible");
  await page.mouse.move(start.x + start.width / 3, start.y + start.height / 2);
  await page.mouse.down();
  // Past the 6 px activation distance, then over the target in steps.
  await page.mouse.move(start.x + start.width / 3 + 12, start.y + start.height / 2 + 12, { steps: 4 });
  await page.mouse.move(end.x + end.width / 2, end.y + end.height / 2, {
    steps: 12,
  });
  await page.mouse.up();
}

test("a board is created and label lists are added", async () => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto(base + "/-/boards");
  await expect(
    page.getByRole("heading", { name: "Plan and track work on an issue board" }),
  ).toBeVisible();
  const form = page.getByRole("form", { name: "Create board" });
  await expect(form.getByRole("button", { name: "Create board" })).toBeEnabled();
  await form.getByLabel("Board name").fill("Development");
  await form.getByRole("button", { name: "Create board" }).click();
  await page.waitForURL(new RegExp(base + "/-/boards/\\d+$"));
  await expect(list("Open")).toBeVisible();
  await expect(list("Closed")).toBeVisible();
  for (const name of ["Doing", "Review"]) {
    await page.getByRole("button", { name: "Add list" }).click();
    await page
      .getByRole("button", { name: "Add list for label " + name })
      .click();
    await expect(list(name)).toBeVisible();
    await page.keyboard.press("Escape");
  }
  await expect(cards(list("Doing"))).toHaveCount(2);
  await expect(cards(list("Open"))).toHaveCount(2);
  await expect(list("Doing").getByText("2 issues")).toBeAttached();
  await shots(page, "board");
});

test("cards move between lists with a real pointer drag", async () => {
  const source = card(list("Doing"), "Build the parser");
  const moved = page.waitForResponse(
    (r) => r.url().endsWith("/move") && r.request().method() === "POST",
  );
  await drag(source, list("Review"));
  expect((await moved).status()).toBe(200);
  await expect(card(list("Review"), "Build the parser")).toBeVisible();
  await expect(card(list("Doing"), "Build the parser")).toHaveCount(0);
  // The server swapped the label: the move survives a reload.
  await page.reload();
  await expect(card(list("Review"), "Build the parser")).toBeVisible();
  await expect(cards(list("Doing"))).toHaveCount(1);
  const [issue] = await call<Schema["Issue"][]>(
    page,
    "GET",
    api + "/issues?search=parser",
  );
  expect(JSON.stringify(issue.labels)).toContain("Review");

  // Dragging into Closed closes the issue.
  const closed = page.waitForResponse(
    (r) => r.url().endsWith("/move") && r.request().method() === "POST",
  );
  await drag(card(list("Open"), "Ship the docs"), list("Closed"));
  expect((await closed).status()).toBe(200);
  await expect(card(list("Closed"), "Ship the docs")).toBeVisible();
  await page.reload();
  await expect(card(list("Closed"), "Ship the docs")).toBeVisible();
});

test("cards move with the keyboard Move menu", async () => {
  const trigger = page.getByRole("button", {
    name: /^Move issue .*#\d+$/,
  });
  const doing = list("Doing");
  const crash = card(doing, "Fix the crash");
  await crash.getByRole("button", { name: /^Move issue / }).focus();
  await page.keyboard.press("Enter");
  const menu = page.getByRole("menu");
  await expect(menu).toBeVisible();
  await menu.getByRole("menuitem", { name: "Review" }).focus();
  await page.keyboard.press("Enter");
  await expect(card(list("Review"), "Fix the crash")).toBeVisible();
  await expect(page.getByRole("status").filter({ hasText: "Moved" })).toContainText(
    "to Review, position 1",
  );
  // Within the list: Fix the crash is first, move it down.
  const review = list("Review");
  await expect(cards(review).first()).toContainText("Fix the crash");
  await card(review, "Fix the crash").getByRole("button", { name: /^Move issue / }).focus();
  await page.keyboard.press("Enter");
  await page.getByRole("menuitem", { name: "Move down" }).focus();
  await page.keyboard.press("Enter");
  await expect(cards(review).first()).toContainText("Build the parser");
  await page.reload();
  await expect(cards(list("Review")).first()).toContainText("Build the parser");
  await expect(cards(list("Review")).nth(1)).toContainText("Fix the crash");
  expect(await trigger.count()).toBeGreaterThan(0);
});

test("a new issue is created from a list and the group board shows paths", async () => {
  await list("Doing").getByRole("button", { name: "New issue in Doing" }).click();
  const form = page.getByRole("form", { name: "New issue in Doing" });
  await form.getByLabel("Title").fill("Plan the launch");
  await form.getByRole("button", { name: "Create issue" }).click();
  await expect(card(list("Doing"), "Plan the launch")).toBeVisible();

  await page.goto(groupPath + "/-/boards");
  const create = page.getByRole("form", { name: "Create board" });
  await expect(create.getByRole("button", { name: "Create board" })).toBeEnabled();
  await create.getByRole("button", { name: "Create board" }).click();
  await page.waitForURL(new RegExp(groupPath + "/-/boards/\\d+$"));
  await expect(cards(list("Open")).first()).toContainText(base.slice(1));
});

test("the board works at 375 px", async () => {
  await page.goto(base + "/-/boards");
  await page.waitForURL(new RegExp(base + "/-/boards/\\d+$"));
  await page.setViewportSize({ width: 375, height: 800 });
  await expect(list("Open")).toBeVisible();
  const scroller = page.getByRole("list", { name: "Development lists" });
  expect(
    await scroller.evaluate((node) => node.scrollWidth > node.clientWidth),
  ).toBe(true);
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(375);
  await page.setViewportSize({ width: 1280, height: 900 });
  expect(errors).toEqual([]);
});
