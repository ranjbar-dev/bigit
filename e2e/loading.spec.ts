import { expect, test, type Page } from "@playwright/test";
import { workspace, type Workspace } from "./m5-m6";

/**
 * Loading and transitions (docs/FRONTEND.md): a slow API shows one spinner
 * (`role=status`) inside the content region while the shell stays, pages do
 * not shift when their data arrives, and no shimmer skeleton is left. One
 * pooled account.
 */
test.describe.configure({ mode: "serial" });

let w: Workspace;

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  w = await workspace(browser, baseURL, "Loading");
  await w.page.addInitScript(trackShifts);
});

test.afterAll(() => {
  expect(w.errors, "Uncaught page errors").toEqual([]);
});

/**
 * Sums the layout shifts not caused by input, from the start of every page
 * load (an init script) or from the last `resetShift`.
 */
function trackShifts() {
  const store = window as unknown as { __shift: number };
  store.__shift = 0;
  new PerformanceObserver((list) => {
    for (const entry of list.getEntries() as (PerformanceEntry & {
      value: number;
      hadRecentInput: boolean;
    })[])
      if (!entry.hadRecentInput) store.__shift += entry.value;
  }).observe({ type: "layout-shift", buffered: true });
}

function resetShift(page: Page) {
  return page.evaluate(() => {
    (window as unknown as { __shift: number }).__shift = 0;
  });
}

function shift(page: Page) {
  return page.evaluate(
    () => (window as unknown as { __shift: number }).__shift,
  );
}

/** A sidebar link whose name starts with `name` (counts follow it). */
async function navLink(page: Page, name: string) {
  const nav = page.locator("aside").getByRole("navigation", { name: "Main" });
  const pattern = new RegExp("^" + name + "\\b");
  const any = nav
    .getByRole("link", { name: pattern, includeHidden: true })
    .first();
  if (!(await any.isVisible())) {
    const list = await any.evaluate(
      (element) => element.closest("ul[id]")?.id ?? "",
    );
    await nav.locator(`button[aria-controls="${list}"]`).click();
  }
  await expect(any).toBeVisible();
  return any;
}

async function settled(page: Page) {
  await expect(
    page.getByRole("status").filter({ hasText: /^Loading/ }),
  ).toHaveCount(0, { timeout: 30000 });
  await expect(page.locator('[aria-busy="true"]')).toHaveCount(0);
  // Let the fade and any late layout finish.
  await page.waitForTimeout(500);
}

test("a slow API shows a spinner in the content region; the shell stays", async () => {
  const { page, base } = w;
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(base);
  await settled(page);
  const header = page.locator("header").first();
  const sidebar = page.locator("aside").first();
  const headerBox = await header.boundingBox();
  let release: () => void = () => undefined;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route(/\/api\/v1\/projects\/\d+\/issues(\?|$)/, async (route) => {
    await held;
    await route.continue();
  });
  // A client-side route change (the sidebar link).
  await (await navLink(page, "Issues")).click();
  await page.waitForURL(base + "/-/issues");
  const status = page
    .locator("main")
    .getByRole("status")
    .filter({ hasText: /^Loading/ });
  await expect(status).toHaveCount(1);
  // The spinner shows after its short delay, inside the content region.
  await expect(status.locator("[data-shown]")).toBeVisible();
  await expect(status.locator("svg")).toBeVisible();
  await expect(header).toBeVisible();
  await expect(sidebar).toBeVisible();
  expect(await header.boundingBox()).toEqual(headerBox);
  release();
  await expect(status).toHaveCount(0);
  await page.unroute(/\/api\/v1\/projects\/\d+\/issues(\?|$)/);
});

test("under reduced motion the spinner stands still and says Loading", async () => {
  const { page, base } = w;
  await page.emulateMedia({ reducedMotion: "reduce" });
  let release: () => void = () => undefined;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  const route = /\/api\/v1\/projects\/\d+\/merge_requests(\?|$)/;
  await page.route(route, async (request) => {
    await held;
    await request.continue();
  });
  await page.goto(base + "/-/merge_requests");
  const status = page
    .locator("main")
    .getByRole("status")
    .filter({ hasText: /^Loading/ });
  await expect(status.getByText("Loading", { exact: true })).toBeVisible();
  // The spinner on screen has no animation, running or declared. Polled: the
  // route's loading region can be replaced by the page's own while this
  // runs, and a detached element has no computed style at all ("").
  await expect
    .poll(() =>
      status
        .locator("svg")
        .evaluate((svg) => {
          if (!svg.isConnected) return "detached";
          const style = getComputedStyle(svg);
          return [
            style.animationName,
            String(svg.getAnimations().length),
          ].join(" ");
        })
        .catch((error: unknown) => String(error)),
    )
    .toBe("none 0");
  release();
  await expect(status).toHaveCount(0);
  await page.unroute(route);
  await page.emulateMedia({ reducedMotion: "no-preference" });
});

for (const [name, path] of [
  ["project overview", ""],
  ["issues", "/-/issues"],
  ["merge requests", "/-/merge_requests"],
  ["pipelines", "/-/pipelines"],
] as const)
  test("no layout shift after loading: " + name, async () => {
    const { page, base } = w;
    await page.setViewportSize({ width: 1280, height: 800 });
    // A full page load: the shift is counted from the start (fonts, the
    // account, the page's data).
    await page.goto(base + path);
    await settled(page);
    expect(await shift(page), "cumulative layout shift").toBeLessThan(0.05);
    await expect(page.locator(".animate-pulse")).toHaveCount(0);
  });

test("a client-side route change does not shift the shell", async () => {
  const { page, base } = w;
  await page.goto(base + "/-/issues");
  await settled(page);
  await resetShift(page);
  await (await navLink(page, "Merge requests")).click();
  await page.waitForURL(base + "/-/merge_requests");
  await settled(page);
  expect(await shift(page), "cumulative layout shift").toBeLessThan(0.05);
  await expect(page.locator(".animate-pulse")).toHaveCount(0);
});
