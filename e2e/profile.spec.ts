import { deflateSync, crc32 } from "node:zlib";
import {
  expect,
  test,
  type APIRequestContext,
  type Browser,
  type BrowserContext,
  type Page,
} from "@playwright/test";
import {
  accept,
  account,
  type Account,
  confidential,
  reauthenticate,
  field,
  openUserMenu,
  provisionAdmin,
  status,
  submit,
  interactive,
} from "./account";
import type { components } from "../web/src/lib/api/schema";

type User = components["schemas"]["User"];

/** A real, minimal truecolor PNG with one solid color. */
function png(width: number, height: number, rgb: [number, number, number]) {
  const chunk = (type: string, data: Buffer) => {
    const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
    const out = Buffer.alloc(body.length + 8);
    out.writeUInt32BE(data.length, 0);
    body.copy(out, 4);
    out.writeUInt32BE(crc32(body), body.length + 4);
    return out;
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header.set([8, 2, 0, 0, 0], 8);
  const row = Buffer.concat([
    Buffer.from([0]),
    Buffer.from(Array.from({ length: width }, () => rgb).flat()),
  ]);
  const pixels = Buffer.concat(Array.from({ length: height }, () => row));
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(pixels)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

/**
 * A real looping GIF: `frames` solid frames of `size` × `size` from a 4-colour
 * palette. LZW data is written with a clear code before every two pixels so
 * the code size stays at 3 bits (valid, just not compressed).
 */
function gif(size: number, frames: number[], delayCs: number) {
  const bytes: number[] = [...Buffer.from("GIF89a", "latin1")];
  bytes.push(size & 255, size >> 8, size & 255, size >> 8, 0x81, 0, 0);
  bytes.push(...[220, 38, 38], ...[37, 99, 235], ...[22, 163, 74], ...[0, 0, 0]);
  bytes.push(0x21, 0xff, 11, ...Buffer.from("NETSCAPE2.0", "latin1"), 3, 1, 0, 0, 0);
  for (const colour of frames) {
    bytes.push(0x21, 0xf9, 4, 0, delayCs & 255, delayCs >> 8, 0, 0);
    bytes.push(0x2c, 0, 0, 0, 0, size & 255, size >> 8, size & 255, size >> 8, 0);
    const codes: number[] = [];
    for (let i = 0; i < size * size; i += 2) codes.push(4, colour, colour);
    codes.push(5);
    const data: number[] = [];
    let buffer = 0;
    let bits = 0;
    for (const code of codes) {
      buffer |= code << bits;
      bits += 3;
      while (bits >= 8) {
        data.push(buffer & 255);
        buffer >>= 8;
        bits -= 8;
      }
    }
    if (bits) data.push(buffer & 255);
    bytes.push(2);
    for (let i = 0; i < data.length; i += 255) {
      const block = data.slice(i, i + 255);
      bytes.push(block.length, ...block);
    }
    bytes.push(0);
  }
  bytes.push(0x3b);
  return Buffer.from(bytes);
}

const escape = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

const MAILPIT = "http://127.0.0.1:8025/api/v1";
/** Waits for a message with this subject to this address and returns its text. */
async function mail(request: APIRequestContext, to: string, subject: string) {
  let id: string | undefined;
  await expect
    .poll(
      async () => {
        const result = await request.get(MAILPIT + "/search", {
          params: { query: "to:" + to },
        });
        if (!result.ok())
          throw new Error("Cannot search the development mailbox");
        const {
          messages,
        }: {
          messages: Array<{
            ID: string;
            Subject: string;
            To: Array<{ Address: string }>;
          }>;
        } = await result.json();
        id = messages.find(
          (m) =>
            m.Subject === subject && m.To.some((rcpt) => rcpt.Address === to),
        )?.ID;
        return Boolean(id);
      },
      { timeout: 30000, message: subject + " arrived for " + to },
    )
    .toBe(true);
  const result = await request.get(
    MAILPIT + "/message/" + encodeURIComponent(String(id)),
  );
  expect(result.ok()).toBe(true);
  const message: { Text: string } = await result.json();
  return message.Text;
}

async function me(page: Page): Promise<User | null> {
  return page.evaluate(async () => {
    const response = await fetch("/api/v1/user", { cache: "no-store" });
    return response.ok ? ((await response.json()) as User) : null;
  });
}

async function signIn(page: Page, login: string, password: string) {
  await page.goto("/login");
  await interactive(page, "Sign in");
  await field(page, "Username or email").fill(login);
  await confidential("Password sign-in", () =>
    field(page, "Password").fill(password),
  );
  await submit(page, "Sign in");
}

/** A new browser profile (another device) signed in as `person`. */
async function device(
  browser: Browser,
  baseURL: string,
  person: Account,
  options: Parameters<Browser["newContext"]>[0] = {},
) {
  const context = await browser.newContext({ baseURL, ...options });
  const page = await context.newPage();
  await signIn(page, person.username, person.password);
  await page.waitForURL("/");
  return { context, page };
}

async function heading(page: Page, name: string) {
  await expect(
    page.getByRole("heading", { level: 1, name, exact: true }),
  ).toBeVisible();
}

test.describe.configure({ mode: "serial" });

let owner: Account;
let other: Account;
let ownerContext: BrowserContext;
let otherContext: BrowserContext;
let page: Page;
let otherPage: Page;
const errors: string[] = [];
const extra: BrowserContext[] = [];

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(90000);
  if (baseURL !== "http://localhost:3000")
    throw new Error("Provision accounts only on the local Compose stack");
  owner = account("profile");
  other = account("bystander");
  ownerContext = await browser.newContext({ baseURL, colorScheme: "light" });
  otherContext = await browser.newContext({ baseURL });
  page = await ownerContext.newPage();
  page.on("pageerror", (error) => errors.push(error.message));
  otherPage = await otherContext.newPage();
  await accept(page, provisionAdmin(owner, baseURL), owner);
  await accept(otherPage, provisionAdmin(other, baseURL), other);
});

test.afterAll(async () => {
  for (const context of [ownerContext, otherContext, ...extra])
    await context?.close();
});

test("the avatar menu opens by click and keyboard and every entry navigates", async () => {
  // Twelve navigations plus the keyboard pass: more than the default budget on a slow runner.
  test.slow();
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/");
  const trigger = page.getByRole("button", {
    name: "User menu for @" + owner.username,
  });
  const menu = await openUserMenu(page);
  await expect(menu.getByText("@" + owner.username)).toBeVisible();
  const entries = [
    ["Edit profile", "/-/profile", "Edit profile"],
    ["Account", "/-/profile/account", "Account"],
    ["Password", "/-/profile/password", "Password"],
    ["Preferences", "/-/profile/appearance", "Preferences"],
    ["Notifications", "/-/profile/notifications", "Notifications"],
    ["Telegram", "/-/profile/telegram", "Telegram"],
    ["Access tokens", "/-/profile/tokens", null],
    ["MCP server", "/-/profile/mcp", "MCP server"],
    ["SSH keys", "/-/profile/ssh-keys", null],
    ["GPG keys", "/-/profile/gpg-keys", null],
    ["Security", "/-/profile/security", "Security"],
    ["Active sessions", "/-/profile/sessions", "Active sessions"],
    ["Admin area", "/-/admin/users", null],
    ["Help", "/-/help", null],
  ] as const;
  await expect(menu.getByRole("menuitem")).toHaveText([
    ...entries.map(([label]) => label),
    // Opens the shortcuts dialog (shortcuts-help.spec.ts), no navigation.
    "Keyboard shortcuts",
    "Sign out",
  ]);
  await page.keyboard.press("Escape");
  await expect(menu).toBeHidden();
  for (const [label, href, title] of entries) {
    const opened = await openUserMenu(page);
    await opened.getByRole("menuitem", { name: label, exact: true }).click();
    await page.waitForURL(href);
    await expect(opened).toBeHidden();
    if (title) await heading(page, title);
  }
  // Keyboard: Enter opens with focus on the first entry, arrows move, Escape returns focus.
  await trigger.focus();
  await page.keyboard.press("Enter");
  const keyboardMenu = page.getByRole("menu");
  await expect(keyboardMenu).toBeVisible();
  await expect(
    keyboardMenu.getByRole("menuitem", { name: "Edit profile" }),
  ).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(
    keyboardMenu.getByRole("menuitem", { name: "Account" }),
  ).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(keyboardMenu).toBeHidden();
  await expect(trigger).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(keyboardMenu).toBeVisible();
  await expect(
    keyboardMenu.getByRole("menuitem", { name: "Edit profile" }),
  ).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(
    keyboardMenu.getByRole("menuitem", { name: "Account" }),
  ).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(
    keyboardMenu.getByRole("menuitem", { name: "Password" }),
  ).toBeFocused();
  await page.keyboard.press("Enter");
  await page.waitForURL("/-/profile/password");
  await heading(page, "Password");
});

test("the display name persists after a reload", async () => {
  await page.goto("/-/profile");
  const name = "Ada Profile " + owner.username.slice(-6);
  await field(page, "Full name").fill(name);
  await submit(page, "Update profile settings");
  await expect(page.getByText("Profile updated")).toBeVisible();
  await page.reload();
  await expect(field(page, "Full name")).toHaveValue(name);
  expect((await me(page))?.name).toBe(name);
  const menu = await openUserMenu(page);
  await expect(menu.getByText(name, { exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
});

test("an avatar is previewed, saved, served, shown in the top bar and removed", async ({
  request,
}) => {
  await page.goto("/-/profile");
  const trigger = page.getByRole("button", {
    name: "User menu for @" + owner.username,
  });
  await expect(trigger.locator("img")).toHaveCount(0);
  await field(page, "Upload avatar").setInputFiles({
    name: "avatar.png",
    mimeType: "image/png",
    buffer: png(96, 64, [220, 38, 38]),
  });
  await expect(
    page.getByRole("img", { name: "New avatar preview" }),
  ).toBeVisible();
  await expect(page.getByText("Preview at 64 × 64 pixels")).toBeVisible();
  await submit(page, "Save avatar");
  await expect(page.getByText("Avatar updated")).toBeVisible();
  const user = await me(page);
  const path = user?.avatar_path ?? "";
  expect(path).toMatch(
    new RegExp("^/-/avatars/" + String(user?.id) + "\\?v=[0-9a-f]{16}$"),
  );
  const served = await page.evaluate(async (src) => {
    const response = await fetch(src);
    const bytes = new Uint8Array(await response.arrayBuffer());
    return {
      status: response.status,
      type: response.headers.get("content-type"),
      csp: response.headers.get("content-security-policy"),
      signature: Array.from(bytes.slice(0, 4)),
    };
  }, path);
  expect(served).toEqual({
    status: 200,
    type: "image/png",
    csp: "default-src 'none'; sandbox",
    signature: [0x89, 0x50, 0x4e, 0x47],
  });
  // The top bar shows the uploaded image, loaded and decoded by the browser.
  const avatar = trigger.locator("img");
  await expect(avatar).toHaveAttribute(
    "src",
    new RegExp("^(http://localhost:3000)?" + escape(path) + "$"),
  );
  await expect
    .poll(() => avatar.evaluate((img: HTMLImageElement) => img.naturalWidth))
    .toBe(64);
  await page.reload();
  await expect(avatar).toHaveAttribute(
    "src",
    new RegExp("^(http://localhost:3000)?" + escape(path) + "$"),
  );
  // Anonymous requests cannot read it.
  expect((await request.get(path)).status()).toBe(401);
  await submit(page, "Remove avatar");
  await expect(page.getByText("Avatar removed")).toBeVisible();
  expect((await me(page))?.avatar_path).toBeNull();
  // The server no longer serves it (bypassing this browser's private cache).
  expect(
    await page.evaluate(
      async (src) => (await fetch(src, { cache: "no-store" })).status,
      path,
    ),
  ).toBe(404);
  await expect(avatar).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Remove avatar" })).toHaveCount(
    0,
  );
});

test("an animated GIF avatar stays animated and has a still frame", async () => {
  await page.goto("/-/profile");
  await field(page, "Upload avatar").setInputFiles({
    name: "wave.gif",
    mimeType: "image/gif",
    buffer: gif(16, [0, 1, 2], 1),
  });
  await expect(
    page.getByText("Animated preview at 16 × 16 pixels"),
  ).toBeVisible();
  await submit(page, "Save avatar");
  await expect(page.getByText("Avatar updated")).toBeVisible();
  const path = (await me(page))?.avatar_path ?? "";
  const fetched = (src: string) =>
    page.evaluate(async (url) => {
      const response = await fetch(url, { cache: "no-store" });
      const bytes = new Uint8Array(await response.arrayBuffer());
      return {
        status: response.status,
        type: response.headers.get("content-type"),
        nosniff: response.headers.get("x-content-type-options"),
        head: Array.from(bytes.slice(0, 4)),
        size: bytes.length,
      };
    }, src);
  const animated = await fetched(path);
  expect(animated).toMatchObject({
    status: 200,
    type: "image/gif",
    nosniff: "nosniff",
    head: [0x47, 0x49, 0x46, 0x38],
  });
  const still = await fetched(path + "&still=1");
  expect(still).toMatchObject({
    status: 200,
    type: "image/png",
    head: [0x89, 0x50, 0x4e, 0x47],
  });
  // The top bar (32 px) plays the animation; reduced motion gets the still.
  const trigger = page.getByRole("button", {
    name: "User menu for @" + owner.username,
  });
  await expect(trigger.locator("img")).toHaveAttribute(
    "src",
    new RegExp(escape(path) + "$"),
  );
  await expect(trigger.locator("source")).toHaveAttribute(
    "media",
    "(prefers-reduced-motion: reduce)",
  );
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.reload();
  await expect
    .poll(() =>
      trigger
        .locator("img")
        .evaluate((img: HTMLImageElement) => img.currentSrc),
    )
    .toMatch(/still=1$/);
  await page.emulateMedia({ reducedMotion: null });
  // Each limit is explained before anything is sent.
  await field(page, "Replace avatar").setInputFiles({
    name: "long.gif",
    mimeType: "image/gif",
    buffer: gif(4, Array<number>(121).fill(0), 2),
  });
  await expect(page.getByRole("alert")).toContainText("120 frames");
  await submit(page, "Remove avatar");
  await expect(page.getByText("Avatar removed")).toBeVisible();
});

test("the notification level persists after a reload", async () => {
  await page.goto("/-/profile/notifications");
  await expect(page.getByRole("radio", { name: /^Participate/ })).toBeChecked();
  await page.getByRole("radio", { name: /^Watch/ }).check();
  await submit(page, "Save notification level");
  await expect(page.getByText("Notification level saved")).toBeVisible();
  await page.reload();
  await expect(page.getByRole("radio", { name: /^Watch/ })).toBeChecked();
  const level = await page.evaluate(async () => {
    const response = await fetch("/api/v1/user/notification_settings");
    return ((await response.json()) as { level: string }).level;
  });
  expect(level).toBe("watch");
});

test("MCP project and group access defaults to all and persists independently", async () => {
  await page.goto("/-/profile/mcp");
  await submit(page, "Add new token");
  await interactive(page, "Create token");
  const projects = field(page, "All projects");
  const groups = field(page, "All groups");
  await expect(projects).toBeChecked();
  await expect(groups).toBeChecked();
  await projects.uncheck();
  await field(page, "Token name").fill("Scoped client");
  await reauthenticate(page, "MCP token setup", owner.password);
  await confidential("MCP token creation", async () => {
    await submit(page, "Create token");
    await submit(page, "Done");
  });
  await expect(page.getByText("0 projects · All groups")).toBeVisible();
  await submit(page, "Edit Scoped client");
  await projects.check();
  await groups.uncheck();
  await submit(page, "Save changes");
  await expect(page.getByText("All projects · 0 groups")).toBeVisible();
  await page.reload();
  await submit(page, "Edit Scoped client");
  await expect(projects).toBeChecked();
  await expect(groups).not.toBeChecked();
  await submit(page, "Revoke Scoped client");
  await submit(page, "Revoke token");
  await expect(page.getByText("No MCP tokens yet.")).toBeVisible();
});

let laptop: { context: BrowserContext; page: Page };

test("a dark theme is stored and painted first on a new device", async ({
  browser,
  baseURL,
}) => {
  await page.goto("/-/profile/appearance");
  await expect(page.locator("html")).toHaveClass(/light/);
  await page.getByRole("radio", { name: "Dark" }).check();
  await submit(page, "Save changes");
  await expect(page.getByText("Preferences saved")).toBeVisible();
  await expect(page.locator("html")).toHaveClass(/dark/);
  expect((await me(page))?.theme).toBe("dark");
  // A new browser profile with a light system preference and no local theme.
  const context = await browser.newContext({ baseURL, colorScheme: "light" });
  extra.push(context);
  await context.addInitScript(() => {
    const seen: string[] = [];
    Object.defineProperty(window, "__themeClasses", { value: seen });
    new MutationObserver(() => {
      const value = document.documentElement.className;
      if (value && seen.at(-1) !== value) seen.push(value);
    }).observe(document, {
      attributes: true,
      attributeFilter: ["class"],
      subtree: true,
    });
  });
  const fresh = await context.newPage();
  await signIn(fresh, owner.username, owner.password);
  await fresh.waitForURL("/");
  await expect(fresh.locator("html")).toHaveClass(/dark/);
  const painted = await fresh.evaluate(() => ({
    classes: (window as unknown as { __themeClasses: string[] }).__themeClasses,
    stored: localStorage.getItem("theme"),
  }));
  // The very first class applied to this document is the stored dark theme.
  expect(painted.stored).toBeNull();
  expect(painted.classes[0]).toMatch(/\bdark\b/);
  expect(painted.classes.some((value) => /\blight\b/.test(value))).toBe(false);
  laptop = { context, page: fresh };
});

test("the locale preference changes how dates are rendered", async () => {
  await page.goto("/-/profile/sessions");
  const lastActive = page.getByText(/^Last active /).first();
  await expect(lastActive).toBeVisible();
  const before = (await lastActive.textContent()) ?? "";
  expect(before).not.toMatch(/\d{2}\.\d{2}\.\d{4}/);
  await page.goto("/-/profile/appearance");
  await page
    .getByLabel("Date and number format", { exact: true })
    .selectOption("de-DE");
  await expect(page.getByLabel("Format preview")).toContainText("14.03.2026");
  await submit(page, "Save changes");
  await expect(page.getByText("Preferences saved")).toBeVisible();
  expect((await me(page))?.locale).toBe("de-DE");
  await page.goto("/-/profile/sessions");
  await expect(lastActive).toHaveText(
    /^Last active \d{2}\.\d{2}\.\d{4}, \d{2}:\d{2}$/,
  );
  expect(await lastActive.textContent()).not.toBe(before);
});

test("the sessions page lists and revokes another session", async () => {
  await page.goto("/-/profile/sessions");
  const rows = page.getByRole("listitem").filter({ hasText: /Last active/ });
  await expect(rows).toHaveCount(2);
  await expect(rows.filter({ hasText: "Current device" })).toHaveCount(1);
  expect(await status(laptop.page, "/api/v1/user")).toBe(200);
  await rows
    .filter({ hasNotText: "Current device" })
    .getByRole("button", { name: "Revoke" })
    .click();
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText("Current device");
  expect(await status(laptop.page, "/api/v1/user")).toBe(401);
  expect(await status(page, "/api/v1/user")).toBe(200);
});

test("a confirmed email change signs out other sessions and notifies the old address", async ({
  browser,
  baseURL,
  request,
}) => {
  test.setTimeout(90000);
  const second = await device(browser, String(baseURL), owner);
  extra.push(second.context);
  const previous = owner.email;
  const next = "renamed_" + owner.username + "@example.test";
  await page.goto("/-/profile/account");
  await expect(page.getByRole("definition")).toHaveText(previous);
  await field(page, "New email").fill(next);
  // The request is a sudo action: it re-authenticates with the current password.
  await reauthenticate(page, "Email change reauthentication", owner.password);
  await submit(page, "Send confirmation link");
  await expect(page.getByText("Check your new inbox")).toBeVisible();
  const text = await mail(request, next, "Confirm your BGit email address");
  const link = await confidential("Confirmation link", async () => {
    const match =
      /http:\/\/localhost:3000\/-\/profile\/account#confirm_email=[A-Za-z0-9_-]{43}/.exec(
        text,
      );
    if (!match) throw new Error("No confirmation link");
    return match[0];
  });
  // Opened by a different signed-in user, the link does nothing.
  await confidential("Foreign confirmation", () => otherPage.goto(link));
  await expect(
    otherPage.getByRole("alert").filter({ hasText: "invalid or has expired" }),
  ).toBeVisible();
  expect(new URL(otherPage.url()).hash).toBe("");
  expect((await me(otherPage))?.email).toBe(other.email);
  expect((await me(page))?.email).toBe(previous);
  // Opened by the requesting user, it switches the address.
  await confidential("Confirmation", () => page.goto(link));
  await expect(
    page.getByText("Your email address has been updated."),
  ).toBeVisible();
  expect(new URL(page.url()).hash).toBe("");
  await expect(page.getByRole("definition")).toHaveText(next);
  await expect(page.getByText("Check your new inbox")).toHaveCount(0);
  expect((await me(page))?.email).toBe(next);
  // Through the context: the signed-out page itself may already be leaving
  // for the sign-in page (live updates notice the ended session).
  expect((await second.context.request.get("/api/v1/user")).status()).toBe(
    401,
  );
  const notice = await mail(request, previous, "BGit email address changed");
  expect(notice).toContain("Your primary email address was changed.");
  owner.email = next;
});

test("a password change replaces the old password and signs out other sessions", async ({
  browser,
  baseURL,
  request,
}) => {
  test.setTimeout(120000);
  const second = await device(browser, String(baseURL), owner);
  extra.push(second.context);
  await page.goto("/-/profile/account");
  await page
    .getByRole("link", { name: "Change password", exact: true })
    .click();
  await page.waitForURL("/-/profile/password");
  await heading(page, "Password");
  const replacement = account("replacement").password;
  // A wrong current password is rejected on its field and nothing changes.
  await confidential("Wrong current password", async () => {
    await field(page, "Current password").fill(owner.password + "x");
    await field(page, "New password").fill(replacement);
    await field(page, "Password confirmation").fill(replacement);
  });
  await submit(page, "Save password");
  await expect(
    page.getByText("Your current password is incorrect."),
  ).toBeVisible();
  await expect(field(page, "Current password")).toHaveValue("");
  expect(await status(second.page, "/api/v1/user")).toBe(200);
  await confidential("Password change", async () => {
    await field(page, "Current password").fill(owner.password);
    await field(page, "New password").fill(replacement);
    await field(page, "Password confirmation").fill(replacement);
  });
  const [response] = await Promise.all([
    page.waitForResponse(
      (r) =>
        r.url().endsWith("/api/v1/user/password") &&
        r.request().method() === "PUT",
    ),
    submit(page, "Save password"),
  ]);
  expect(response.status()).toBe(204);
  await expect(
    page.getByText(
      "Your password was updated. Other sessions were signed out.",
    ),
  ).toBeVisible();
  for (const label of [
    "Current password",
    "New password",
    "Password confirmation",
  ])
    await expect(field(page, label)).toHaveValue("");
  // This session was rotated and keeps working; the other device is signed out.
  expect(await status(page, "/api/v1/user")).toBe(200);
  await page.reload();
  await heading(page, "Password");
  expect((await second.context.request.get("/api/v1/user")).status()).toBe(
    401,
  );
  await mail(request, owner.email, "BGit password changed");
  const old = owner.password;
  owner.password = replacement;
  // The old password is refused, the new one signs in.
  const context = await browser.newContext({ baseURL });
  extra.push(context);
  const fresh = await context.newPage();
  await signIn(fresh, owner.username, old);
  await expect(
    fresh
      .getByRole("alert")
      .filter({ hasText: "credentials or session could not be verified" }),
  ).toBeVisible();
  expect(new URL(fresh.url()).pathname).toBe("/login");
  await signIn(fresh, owner.username, owner.password);
  await fresh.waitForURL("/");
  expect((await me(fresh))?.username).toBe(owner.username);
});

test("the avatar menu and settings navigation work at 375 px", async () => {
  await page.setViewportSize({ width: 375, height: 800 });
  await page.goto("/-/profile");
  await heading(page, "Edit profile");
  const menu = await openUserMenu(page);
  const box = await menu.boundingBox();
  expect(box).not.toBeNull();
  expect(box?.x ?? -1).toBeGreaterThanOrEqual(0);
  expect((box?.x ?? 0) + (box?.width ?? 0)).toBeLessThanOrEqual(375);
  await menu.getByRole("menuitem", { name: "Preferences" }).click();
  await page.waitForURL("/-/profile/appearance");
  await heading(page, "Preferences");
  const nav = page.getByRole("navigation", { name: "User settings" });
  await expect(nav).toBeVisible();
  for (const [label, href, title] of [
    ["Active sessions", "/-/profile/sessions", "Active sessions"],
    ["Password", "/-/profile/password", "Password"],
    ["Notifications", "/-/profile/notifications", "Notifications"],
  ] as const) {
    await nav.getByRole("link", { name: label, exact: true }).click();
    await page.waitForURL(href);
    await heading(page, title);
    await expect(
      nav.getByRole("link", { name: label, exact: true }),
    ).toHaveAttribute("aria-current", "page");
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(375);
  }
  expect(errors).toEqual([]);
});
