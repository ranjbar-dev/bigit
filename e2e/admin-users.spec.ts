import { randomBytes } from "node:crypto";
import { expect, test, type Browser, type Page } from "@playwright/test";
import {
  accept,
  account,
  type Account,
  provisionAdmin,
  reauthenticate,
} from "./account";
import { call, setup, type Schema } from "./m7";
import { pool, signedIn } from "./pool";
import { sidebarLink } from "./sidebar";

/**
 * Admin area → Users (ADM-1): the list is the default view, the access level is
 * changed like GitLab's (Regular / Administrator), self-demotion is refused,
 * block and unblock, search and filters, and deleting a user keeps their issue
 * under the Ghost User. Every person changed here is created by this spec; the
 * pooled accounts are only used as the acting administrator and project owner.
 */
test.describe.configure({ mode: "serial", timeout: 240000 });

/** A new administrator account of this spec, signed in in its own context. */
async function person(browser: Browser, baseURL: string, role: string) {
  const who: Account = account(role);
  const context = await browser.newContext({ baseURL });
  const page = await context.newPage();
  await accept(page, provisionAdmin(who, baseURL), who);
  const me = await call<Schema["User"]>(page, "GET", "/user");
  return { who, page, id: me.id };
}

/** The pooled owner in a session of its own, in sudo mode (asked once). */
async function administrator(browser: Browser, baseURL: string) {
  const [owner] = pool();
  const page = await signedIn(browser, baseURL, owner, "light", true);
  await page.goto("/-/admin/users");
  await reauthenticate(
    page,
    "Admin reauthentication",
    owner.password,
    "Continue",
  );
  await expect(page.getByRole("list", { name: "Users" })).toBeVisible();
  return { owner, page };
}

async function setAccessLevel(page: Page, username: string, level: string) {
  await page.goto("/-/admin/users/" + username + "/edit");
  await page.getByRole("radio", { name: new RegExp("^" + level) }).check();
  await page.getByRole("button", { name: "Save changes", exact: true }).click();
  await page.waitForURL("**/-/admin/users/" + username);
}

test("the user list is the default view; inviting is a secondary page", async ({
  browser,
  baseURL,
}) => {
  const { page } = await administrator(browser, String(baseURL));
  for (const width of [1280, 375]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto("/-/admin/users");
    const main = page.locator("main");
    await expect(main.getByRole("list", { name: "Users" })).toBeVisible();
    await expect(
      main.getByRole("searchbox", { name: "Search users" }),
    ).toBeVisible();
    await expect(
      main.getByRole("button", { name: "Send invitation" }),
    ).toHaveCount(0);
    await expect(main.getByLabel("Username", { exact: true })).toHaveCount(0);
  }
  await page.setViewportSize({ width: 1280, height: 900 });
  await (await sidebarLink(page, "Users")).click();
  await expect(page).toHaveURL(/\/-\/admin\/users$/);
  await page.getByRole("link", { name: "New user", exact: true }).click();
  await expect(page).toHaveURL(/\/-\/admin\/users\/new$/);
  await expect(
    page.getByRole("button", { name: "Send invitation" }),
  ).toBeVisible();
  await page.context().close();
});

test("promote, demote, self-demotion, block and unblock, search and filters", async ({
  browser,
  baseURL,
}) => {
  const origin = String(baseURL);
  const subject = await person(browser, origin, "subject");
  const { owner, page } = await administrator(browser, origin);
  const name = subject.who.username;

  // Search finds the new account; it starts as an administrator.
  await page.goto("/-/admin/users");
  await page.getByRole("searchbox", { name: "Search users" }).fill(name);
  await page.getByRole("button", { name: "Search", exact: true }).click();
  const row = page.getByRole("list", { name: "Users" }).getByRole("listitem");
  await expect(row).toHaveCount(1);
  await expect(row.getByText("Administrator", { exact: true })).toBeVisible();

  // Demote to Regular: the badge goes and the admin area is hidden from them.
  await setAccessLevel(page, name, "Regular");
  await expect(
    page.locator("main").getByText("Regular", { exact: true }),
  ).toBeVisible();
  await subject.page.goto("/-/admin/users");
  await expect(
    subject.page.getByRole("heading", { name: "Page not found" }),
  ).toBeVisible();

  // Promote back: the badge shows, and they can open the admin area (it asks for
  // their password, like every admin page outside the sudo window).
  await setAccessLevel(page, name, "Administrator");
  await expect(
    page.locator("main").getByText("Administrator", { exact: true }).first(),
  ).toBeVisible();
  await subject.page.goto("/-/admin/users");
  await expect(
    subject.page.getByRole("heading", { name: "Users" }),
  ).toBeVisible();
  await expect(
    subject.page.getByRole("heading", { name: "Page not found" }),
  ).toHaveCount(0);

  // The Admins tab lists them; the Blocked tab does not.
  await page.goto("/-/admin/users");
  await page.getByRole("button", { name: "Admins", exact: true }).click();
  await expect(
    page.getByText("@" + name, { exact: true }).first(),
  ).toBeVisible();

  // Your own access level can't be changed, and the form says why.
  await page.goto("/-/admin/users/" + owner.username + "/edit");
  await expect(page.getByRole("radio", { name: /^Regular/ })).toBeDisabled();
  await expect(
    page.getByText("You can’t remove your own administrator access", {
      exact: false,
    }),
  ).toBeVisible();

  // Demote again, then block and unblock from the user page.
  await setAccessLevel(page, name, "Regular");
  await page.getByRole("button", { name: "Block", exact: true }).click();
  await page
    .getByRole("button", { name: "Confirm block", exact: true })
    .click();
  await expect(
    page.getByRole("status").filter({ hasText: "blocked" }),
  ).toBeVisible();
  await expect(
    page.locator("main").getByText("Blocked", { exact: true }).first(),
  ).toBeVisible();
  await page.goto("/-/admin/users");
  await page.getByRole("button", { name: "Blocked", exact: true }).click();
  await expect(
    page.getByText("@" + name, { exact: true }).first(),
  ).toBeVisible();
  await page.goto("/-/admin/users/" + name);
  await page.getByRole("button", { name: "Unblock", exact: true }).click();
  await page
    .getByRole("button", { name: "Confirm unblock", exact: true })
    .click();
  await expect(
    page.getByRole("status").filter({ hasText: "unblocked" }),
  ).toBeVisible();
  await subject.page.context().close();
  await page.context().close();
});

test("deleting a user keeps their issue under the Ghost User", async ({
  browser,
  baseURL,
}) => {
  const origin = String(baseURL);
  const s = await setup(
    browser,
    baseURL,
    "Ghost " + randomBytes(2).toString("hex"),
  );
  const author = await person(browser, origin, "author");
  const { page } = await administrator(browser, origin);
  const name = author.who.username;
  await setAccessLevel(page, name, "Regular");
  await call(s.page, "POST", s.api + "/members", {
    user_id: author.id,
    access_level: 30,
  } satisfies Schema["AddMember"]);
  const issue = await call<Schema["Issue"]>(
    author.page,
    "POST",
    s.api + "/issues",
    {
      title: "Written by a departing user",
    } satisfies Schema["CreateIssue"],
  );
  await author.page.context().close();

  await page.goto("/-/admin/users/" + name);
  await expect(page.getByText(s.project.full_path)).toBeVisible();
  await page.getByRole("button", { name: "Delete user", exact: true }).click();
  const dialog = page.getByRole("alertdialog", {
    name: "Delete user @" + name,
  });
  const confirm = dialog.getByRole("button", {
    name: "Delete user",
    exact: true,
  });
  await expect(confirm).toBeDisabled();
  await dialog.getByRole("textbox", { name: /to confirm/ }).fill(name);
  await confirm.click();
  await page.waitForURL(/\/-\/admin\/users$/);
  await page.getByRole("searchbox", { name: "Search users" }).fill(name);
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("No users match your search.")).toBeVisible();

  await s.page.goto(s.base + "/-/issues/" + String(issue.iid));
  await expect(
    s.page.getByRole("heading", { name: "Written by a departing user" }),
  ).toBeVisible();
  await expect(
    s.page.locator("main").getByText("Ghost User").first(),
  ).toBeVisible();
  await s.page.context().close();
  await page.context().close();
});
