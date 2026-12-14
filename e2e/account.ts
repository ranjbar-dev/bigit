import { spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { resolve } from "node:path";
import { expect, type Page } from "@playwright/test";

export function account(role: string) {
  const username = role + "_" + randomBytes(6).toString("hex");
  return {
    username,
    email: username + "@example.test",
    password: randomBytes(24).toString("base64url"),
  };
}
export type Account = ReturnType<typeof account>;

export function setupLink(body: string, origin: string) {
  const match = body.match(/https?:\/\/[^\s<>"]+\/invite\/[A-Za-z0-9_~-]+/);
  if (!match || !match[0].startsWith(origin + "/invite/")) {
    throw new Error("The invitation must point to this development instance");
  }
  return match[0];
}

const STACK = "http://localhost:3000";

/**
 * Whether `origin` is the local Compose stack, or (with `BIGIT_E2E_PROXY=1`)
 * a localhost proxy in front of it that serves a local web build.
 */
export function localStack(origin: string | undefined): origin is string {
  return (
    origin === STACK ||
    (process.env.BIGIT_E2E_PROXY === "1" &&
      /^http:\/\/localhost:\d+$/.test(origin ?? ""))
  );
}

export function provisionAdmin(admin: Account, origin: string | undefined) {
  if (!localStack(origin))
    throw new Error("Provision accounts only on the local Compose stack");
  const result = spawnSync(
    "docker",
    [
      "compose",
      "-f",
      resolve(__dirname, "../deploy/docker-compose.dev.yml"),
      "exec",
      "-T",
      "server",
      "/usr/local/bin/bigit-admin",
      "create-admin",
      "--username",
      admin.username,
      "--email",
      admin.email,
    ],
    { encoding: "utf8", timeout: 20000 },
  );
  if (result.status !== 0)
    throw new Error("Unable to provision a local BiGit administrator");
  // The stack's invitation links name its public origin; a proxy serves the same paths.
  return origin + setupLink(result.stdout, STACK).slice(STACK.length);
}

export const field = (page: Page, name: string) =>
  page.getByLabel(name, { exact: true });
export const submit = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true }).click();

/**
 * Waits until a form is hydrated (its submit button is enabled only then), so
 * typing never races hydration: a Suspense boundary that React re-renders on
 * the client replaces the server-rendered inputs and drops what was typed.
 */
export const interactive = (page: Page, name: string) =>
  expect(page.getByRole("button", { name, exact: true })).toBeEnabled({
    timeout: 30000,
  });

// Browser action diagnostics can include an invitation URL, a password or a one-time code.
export async function confidential<T>(
  name: string,
  run: () => Promise<T>,
): Promise<T> {
  try {
    return await run();
  } catch {
    throw new Error(name + " failed (sensitive details redacted)");
  }
}

export async function accept(page: Page, link: string, person: Account) {
  await confidential("Invitation acceptance", async () => {
    await page.goto(link);
    await interactive(page, "Accept invitation");
    await field(page, "New password").fill(person.password);
    await field(page, "Confirm password").fill(person.password);
    await submit(page, "Accept invitation");
    await page.waitForURL("/", { timeout: 10000 });
  });
  await expectSession(page);
}

export async function expectSession(page: Page) {
  const session = (await page.context().cookies()).find(
    (cookie) => cookie.name === "__Host-bigit_session",
  );
  expect(session?.httpOnly).toBe(true);
  expect(session?.secure).toBe(true);
  expect(session?.path).toBe("/");
  expect(session?.sameSite).toBe("Lax");
  return session?.value;
}

// Run probes in the browser so Secure cookies and the real Origin policy apply.
export async function status(
  page: Page,
  path: string,
  method: "GET" | "POST" = "GET",
) {
  return page.evaluate(
    async ({ path, method }) =>
      (await fetch(path, { method, redirect: "manual" })).status,
    { path, method },
  );
}

// Opens the avatar ("User menu for @…") dropdown in the top bar.
export async function openUserMenu(page: Page) {
  await page.getByRole("button", { name: /^User menu for @/ }).click();
  const menu = page.getByRole("menu");
  await expect(menu).toBeVisible();
  return menu;
}

export async function signOut(page: Page) {
  const menu = await openUserMenu(page);
  await menu.getByRole("menuitem", { name: "Sign out", exact: true }).click();
  await page.waitForURL("/login");
  expect(await status(page, "/api/v1/user")).toBe(401);
}

export async function beginSecondFactor(page: Page, person: Account) {
  await interactive(page, "Sign in");
  await field(page, "Username or email").fill(person.username);
  await confidential("Password sign-in", () =>
    field(page, "Password").fill(person.password),
  );
  await submit(page, "Sign in");
  await page.waitForURL((url) => url.pathname === "/login/2fa");
  expect(await status(page, "/api/v1/user")).toBe(401);
  return expectSession(page);
}

/**
 * True while the session is re-authenticated (sudo). The app hides its "Current password"
 * fields and opens administrator pages without a prompt during that time. Close to the
 * end of the window this waits it out, so the caller sees one definite state.
 */
export async function elevated(page: Page): Promise<boolean> {
  const left = await page.evaluate(async () => {
    const response = await fetch("/api/v1/user", { credentials: "include" });
    if (!response.ok) return 0;
    const account = (await response.json()) as { sudo_expires_at?: string };
    return account.sudo_expires_at
      ? Date.parse(account.sudo_expires_at) - Date.now()
      : 0;
  });
  if (left > 60_000) return true;
  if (left > 0) await page.waitForTimeout(left + 1000);
  return false;
}

/** Types the password into a form's sudo field, unless the session is already elevated. */
export async function reauthenticate(
  page: Page,
  name: string,
  password: string,
  proceed?: string,
) {
  if (await elevated(page)) return;
  await confidential(name, () =>
    page.getByLabel("Current password", { exact: true }).fill(password),
  );
  if (proceed)
    await page.getByRole("button", { name: proceed, exact: true }).click();
}

export async function authorizeForm(
  page: Page,
  action: string,
  password: string,
) {
  const form = page
    .locator("form")
    .filter({ has: page.getByRole("button", { name: action, exact: true }) });
  if (await elevated(page)) return;
  await confidential("Reauthentication", () =>
    form.getByLabel("Current password", { exact: true }).fill(password),
  );
}
