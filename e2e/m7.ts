import { randomBytes } from "node:crypto";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { expect, type Browser, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { confidential, localStack } from "./account";
import { pool, signedIn } from "./pool";

export type Schema = components["schemas"];

/** A JSON API call from the signed-in browser context (cookies and CSRF). */
export async function call<T>(
  page: Page,
  method: string,
  endpoint: string,
  data?: object,
  expected = 200,
): Promise<T> {
  const response = await confidential(method + " " + endpoint, async () => {
    const csrf = await page.request.get("/api/v1/csrf");
    expect(csrf.status()).toBe(200);
    const { token }: Schema["Csrf"] = await csrf.json();
    return page.request.fetch("/api/v1" + endpoint, {
      method,
      data,
      headers: { Origin: "http://localhost:3000", "X-CSRF-Token": token },
      maxRedirects: 0,
    });
  });
  expect(response.status(), method + " " + endpoint).toBe(expected);
  const text = await response.text();
  return (text ? JSON.parse(text) : undefined) as T;
}

/** The pool owner, signed in, with a new group and a project with a README. */
export async function setup(
  browser: Browser,
  baseURL: string | undefined,
  name: string,
) {
  if (!localStack(baseURL))
    throw new Error("Run the M7 specs only against the local Compose stack");
  const [owner, other] = pool();
  const page = await signedIn(browser, baseURL, owner, "light");
  const suffix = randomBytes(5).toString("hex");
  const group = await call<Schema["Group"]>(page, "POST", "/groups", {
    name: name + " " + suffix,
    path: name.toLowerCase() + "-" + suffix,
  } satisfies Schema["CreateGroup"]);
  const project = await call<Schema["Project"]>(page, "POST", "/projects", {
    name: "Product",
    path: "product",
    visibility: "private",
    namespace_id: group.namespace_id,
    initialize_with_readme: true,
  } satisfies Schema["CreateProject"]);
  return {
    owner,
    other,
    page,
    group,
    project,
    suffix,
    base: "/" + project.full_path,
    api: "/projects/" + String(project.id),
  };
}

export async function noHorizontalOverflow(page: Page) {
  const width = page.viewportSize()?.width ?? 0;
  // Names the outermost elements that stick out, to make a failure actionable.
  const wide = await page.evaluate((limit) => {
    const out: string[] = [];
    for (const node of document.body.querySelectorAll("*")) {
      const box = node.getBoundingClientRect();
      const parent = node.parentElement?.getBoundingClientRect();
      if (box.right > limit + 1 && (!parent || parent.right <= limit + 1))
        out.push(
          node.tagName.toLowerCase() +
            "." +
            String(node.getAttribute("class")).slice(0, 80),
        );
    }
    return out.slice(0, 5);
  }, width);
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
    "Wider than the viewport: " + wide.join(" | "),
  ).toBeLessThanOrEqual(width);
}

/**
 * With `BIGIT_E2E_SHOTS=<dir>`, saves the page in light and dark at 375 and
 * 1280 px wide (for visual review), and checks that it never scrolls sideways.
 */
export async function shots(page: Page, name: string, dialog = false) {
  const dir = process.env.BIGIT_E2E_SHOTS;
  const size = page.viewportSize() ?? { width: 1280, height: 900 };
  // Toasts and open menus are transient: capture the page itself.
  if (!dialog) await page.keyboard.press("Escape");
  await expect(page.locator("[data-sonner-toast]")).toHaveCount(0, {
    timeout: 15000,
  });
  for (const width of [375, 1280]) {
    await page.setViewportSize({ width, height: 900 });
    for (const scheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme: scheme });
      await page.waitForTimeout(150);
      if (width === 375) await noHorizontalOverflow(page);
      if (dir) {
        mkdirSync(dir, { recursive: true });
        await page.screenshot({
          path: join(dir, name + "-" + scheme + "-" + String(width) + ".png"),
          fullPage: true,
        });
      }
    }
  }
  await page.emulateMedia({ colorScheme: "light" });
  await page.setViewportSize(size);
}
