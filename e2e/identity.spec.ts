import { randomBytes } from "node:crypto";
import {
  expect,
  test,
  type APIRequestContext,
  type Page,
} from "@playwright/test";
import { TOTP } from "otpauth";
import {
  account,
  type Account,
  accept,
  setupLink,
  provisionAdmin,
  confidential,
  reauthenticate,
  field,
  submit,
  expectSession,
  status,
  signOut,
  beginSecondFactor,
  authorizeForm,
} from "./account";
import type { components } from "../web/src/lib/api/schema";
import { chooseUser } from "./user-picker";

type User = components["schemas"]["User"];
type Project = components["schemas"]["Project"];

async function invitation(
  request: APIRequestContext,
  email: string,
  origin: string,
) {
  const mailpit = "http://127.0.0.1:8025/api/v1";
  let id: string | undefined;
  await expect
    .poll(
      async () => {
        const result = await request.get(mailpit + "/search", {
          params: { query: "to:" + email },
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
            m.Subject === "Your BiGit invitation" &&
            m.To.some((to) => to.Address === email),
        )?.ID;
        return Boolean(id);
      },
      { timeout: 30000, message: "SMTP invitation arrived for " + email },
    )
    .toBe(true);
  const result = await request.get(
    mailpit + "/message/" + encodeURIComponent(String(id)),
  );
  expect(result.ok()).toBe(true);
  const message: { Text: string } = await result.json();
  return setupLink(message.Text, origin);
}

const choose = (page: Page, name: string, label: string) =>
  page.getByRole("combobox", { name, exact: true }).selectOption({ label });

async function invite(page: Page, admin: Account, person: Account) {
  await page.goto("/-/admin/users/new");
  await field(page, "Username").fill(person.username);
  await field(page, "Name").fill(person.username);
  await field(page, "Email").fill(person.email);
  await reauthenticate(page, "Admin reauthentication", admin.password);
  const [result] = await Promise.all([
    page.waitForResponse(
      (r) =>
        r.url().endsWith("/api/v1/admin/users") &&
        r.request().method() === "POST",
    ),
    submit(page, "Send invitation"),
  ]);
  expect(result.status()).toBe(200);
  const created: User = await result.json();
  expect(created.username).toBe(person.username);
  expect(created.is_admin).toBe(false);
  return created.id;
}

async function enroll(page: Page, password: string) {
  await page.goto("/-/profile/security");
  return confidential("TOTP enrollment", async () => {
    await authorizeForm(page, "Set up two-factor authentication", password);
    await submit(page, "Set up two-factor authentication");
    const secret = (await field(page, "Setup key").innerText()).replace(
      /\s/g,
      "",
    );
    const otp = new TOTP({ secret, algorithm: "SHA1", period: 30, digits: 6 });
    const enrolled = Date.now();
    await field(page, "Authentication code").fill(
      otp.generate({ timestamp: enrolled }),
    );
    await submit(page, "Enable two-factor authentication");
    const codes = page
      .getByRole("list", { name: "Recovery codes" })
      .getByRole("listitem");
    await expect(codes).toHaveCount(10);
    expect(new Set(await codes.allTextContents()).size).toBe(10);
    await submit(page, "Done");
    return { otp, enrolled };
  });
}

async function signInWithTotp(
  page: Page,
  person: Account,
  otp: TOTP,
  enrolled: number,
) {
  await signOut(page);
  const before = await beginSecondFactor(page, person);
  // The enrollment step is already consumed. Use the next accepted step if still in that period.
  const timestamp = Math.max(Date.now(), enrolled + 30000);
  await confidential("TOTP verification", () =>
    field(page, "Authentication code").fill(otp.generate({ timestamp })),
  );
  await submit(page, "Verify");
  await page.waitForURL("/");
  expect((await expectSession(page)) !== before).toBe(true);
  expect(await status(page, "/api/v1/auth/logout", "POST")).toBe(403);
  expect(await status(page, "/api/v1/user")).toBe(200);
}

async function group(page: Page, path: string, parent?: string) {
  await page.goto("/groups/new");
  await field(page, "Group name").fill(path);
  await field(page, "Group path").fill(path);
  if (parent) await choose(page, "Parent group", parent);
  await submit(page, "Create group");
  const fullPath = parent ? parent + "/" + path : path;
  await page.waitForURL("/" + fullPath);
  return fullPath;
}

async function project(page: Page, namespace: string) {
  await page.goto("/projects/new");
  await field(page, "Project name").fill("Release tools");
  await field(page, "Project path").fill("release-tools");
  await choose(page, "Project namespace", namespace);
  await choose(page, "Visibility", "Private");
  const [response] = await Promise.all([
    page.waitForResponse(
      (r) =>
        r.url().endsWith("/api/v1/projects") && r.request().method() === "POST",
    ),
    submit(page, "Create project"),
  ]);
  expect(response.status()).toBe(200);
  const fullPath = namespace + "/release-tools";
  await page.waitForURL("/" + fullPath);
  // Navigation can discard the POST body. Fetch the saved project as its owner.
  const saved = await page.request.get(
    "/api/v1/projects/" + encodeURIComponent(fullPath),
  );
  expect(saved.status()).toBe(200);
  const created: Project = await saved.json();
  expect(created.full_path).toBe(fullPath);
  expect(created.visibility).toBe("private");
  return created;
}

test("invite, secure an account and grant access to a private nested project", async ({
  browser,
  baseURL,
  page,
  request,
}) => {
  test.setTimeout(150000);
  if (baseURL !== "http://localhost:3000")
    throw new Error("Provision accounts only on the local Compose stack");
  const admin = account("admin"),
    owner = account("owner"),
    member = account("member");
  const ownerPage = await browser.newPage({ baseURL });
  const memberPage = await browser.newPage({ baseURL });
  try {
    await test.step("Provision admin and deliver both invitations through SMTP", async () => {
      await accept(page, provisionAdmin(admin, baseURL), admin);
      await invite(page, admin, owner);
      await accept(
        ownerPage,
        await invitation(request, owner.email, baseURL),
        owner,
      );
    });
    const memberId = await invite(page, admin, member);
    await accept(
      memberPage,
      await invitation(request, member.email, baseURL),
      member,
    );
    await test.step("Enroll a real authenticator and verify the MFA boundary", async () => {
      const { otp, enrolled } = await enroll(ownerPage, owner.password);
      await signInWithTotp(ownerPage, owner, otp, enrolled);
    });
    const created =
      await test.step("Create a group, subgroup and private project", async () => {
        const root = await group(
          ownerPage,
          "team-" + randomBytes(6).toString("hex"),
        );
        const subgroup = await group(ownerPage, "platform", root);
        return project(ownerPage, subgroup);
      });
    const resource = "/api/v1/projects/" + created.id;
    await test.step("Hide the project from anonymous and unrelated users", async () => {
      expect((await request.get(resource)).status()).toBe(404);
      expect(await status(memberPage, resource)).toBe(404);
    });
    await test.step("Grant Developer access in the member editor", async () => {
      await ownerPage
        .getByRole("link", { name: "Members", exact: true })
        .click();
      await ownerPage.waitForURL(
        "/" + created.full_path + "/-/settings/members",
      );
      // The list of users is shown before typing; the search narrows it.
      await chooseUser(ownerPage, "User", member.username);
      await expect(
        ownerPage.getByRole("list", { name: "Selected: User" }),
      ).toContainText("@" + member.username);
      await choose(ownerPage, "Access level", "Developer");
      await submit(ownerPage, "Add member");
      await expect(
        ownerPage.getByText("@" + member.username, { exact: true }),
      ).toBeVisible();
      // Every member row shows the person's avatar (here the initials fallback).
      const row = ownerPage
        .getByRole("list", { name: "Members" })
        .getByRole("listitem")
        .filter({ hasText: "@" + member.username });
      await expect(row.locator("[data-avatar]")).toHaveCount(1);
      expect(await status(memberPage, resource)).toBe(200);
      expect((await request.get(resource)).status()).toBe(404);
      await memberPage.goto("/" + created.full_path);
      await expect(
        memberPage.getByRole("heading", { name: created.name, exact: true }),
      ).toBeVisible();
    });
    await test.step("Audit read-only administrator access and end the session", async () => {
      const csrf = await page.request.get("/api/v1/csrf");
      expect(csrf.status()).toBe(200);
      const { token }: components["schemas"]["Csrf"] = await csrf.json();
      const result = await page.request.post(
        "/api/v1/admin/users/" + memberId + "/impersonate",
        { headers: { Origin: baseURL, "X-CSRF-Token": token } },
      );
      expect(result.status()).toBe(204);
      await page.goto("/");
      const banner = page.getByRole("button", {
        name: "Sign out and end impersonation",
      });
      await expect(banner).toBeVisible();
      const me: User = await (await page.request.get("/api/v1/user")).json();
      expect(me.id).toBe(memberId);
      expect(me.impersonator_id).toBeGreaterThan(0);
      await banner.click();
      await page.waitForURL("/login");
      expect(await status(page, "/api/v1/user")).toBe(401);
      expect(await status(memberPage, "/api/v1/user")).toBe(200);
    });
  } finally {
    await ownerPage.close();
    await memberPage.close();
  }
});
