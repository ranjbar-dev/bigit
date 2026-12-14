import { randomBytes } from "node:crypto";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { expect, type Browser, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import type { Account } from "./account";
import { mutate, origin } from "./git-client";
import { pool, signedIn } from "./pool";

type Schema = components["schemas"];

/**
 * Shared setup for the M5/M6 specs (registry, packages, webhooks, search):
 * the first pooled account (an administrator, no new invitations) signs in
 * and creates a fresh group and private project with a README.
 */
export async function workspace(
  browser: Browser,
  baseURL: string | undefined,
  label: string,
  own = false,
) {
  if (baseURL !== origin)
    throw new Error(label + " tests need the local Compose stack");
  const [owner] = pool();
  const page = await signedIn(browser, baseURL, owner, "light", own);
  const errors: string[] = [];
  page.on("pageerror", (error) =>
    errors.push(page.url() + " " + error.message),
  );
  const suffix = randomBytes(5).toString("hex");
  const group = await mutate<Schema["Group"]>(page, "/groups", {
    name: label + " " + suffix,
    path: label.toLowerCase() + "-" + suffix,
  } satisfies Schema["CreateGroup"]);
  const project = await mutate<Schema["Project"]>(page, "/projects", {
    name: "App",
    path: "app",
    visibility: "private",
    namespace_id: group.namespace_id,
    initialize_with_readme: true,
  } satisfies Schema["CreateProject"]);
  return {
    owner,
    page,
    errors,
    suffix,
    group,
    project,
    base: "/" + project.full_path,
    api: "/projects/" + String(project.id),
  };
}

/** A personal access token for non-browser clients, valid for an hour. */
export async function personalToken(
  page: Page,
  name: string,
  scopes: string[],
): Promise<string> {
  const issued = await mutate<Schema["IssuedToken"]>(page, "/user/tokens", {
    name,
    scopes,
    expires_at: new Date(Date.now() + 3600000).toISOString(),
  } satisfies Schema["CreateToken"]);
  return issued.token;
}

/** Polls `read` until `done` holds or the deadline passes. */
export async function until<T>(
  read: () => Promise<T>,
  done: (value: T) => boolean,
  message: string,
  timeout = 60000,
): Promise<T> {
  const deadline = Date.now() + timeout;
  for (;;) {
    const value = await read();
    if (done(value)) return value;
    if (Date.now() > deadline) throw new Error("Timed out: " + message);
    await new Promise((resolve) => setTimeout(resolve, 1000));
  }
}

/**
 * Checks the page fits 375 px, and with FE_A_SHOTS=<directory> also saves
 * light and dark screenshots at 1280 and 375 px.
 */
export async function shoot(page: Page, name: string) {
  const shots = process.env.FE_A_SHOTS;
  const size = page.viewportSize() ?? { width: 1280, height: 720 };
  // Let toasts (fixed, outside the layout) time out before measuring.
  await expect(page.locator("[data-sonner-toast]")).toHaveCount(0, {
    timeout: 15000,
  });
  if (!shots) {
    await page.setViewportSize({ width: 375, height: 800 });
    await expect
      .poll(() => page.evaluate(() => document.documentElement.scrollWidth), {
        message: name + " fits 375 px; wider: " + (await wider(page)),
      })
      .toBeLessThanOrEqual(375);
    await page.setViewportSize(size);
    return;
  }
  mkdirSync(shots, { recursive: true });
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await page.evaluate((dark) => {
      document.documentElement.classList.toggle("dark", dark);
    }, scheme === "dark");
    for (const width of [1280, 375]) {
      await page.setViewportSize({ width, height: 900 });
      await page.waitForTimeout(200);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
        name + " fits " + String(width) + " px",
      ).toBeLessThanOrEqual(width);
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

/** The innermost elements that stick out of the viewport (for failure messages). */
async function wider(page: Page) {
  await page.waitForTimeout(300);
  return page.evaluate(() => {
    const width = document.documentElement.clientWidth;
    return Array.from(document.querySelectorAll("body *"))
      .filter((element) => {
        // The outermost elements that stick out past the viewport.
        if (element.getBoundingClientRect().right <= width + 1) return false;
        const parent = element.parentElement;
        return !parent || parent.getBoundingClientRect().right <= width + 1;
      })
      .slice(0, 4)
      .map(
        (element) =>
          element.tagName.toLowerCase() +
          "." +
          String(element.getAttribute("class")).slice(0, 60),
      )
      .join(" | ");
  });
}

export type Workspace = Awaited<ReturnType<typeof workspace>>;
export type { Account };
