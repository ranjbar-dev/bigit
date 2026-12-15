import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { randomBytes } from "node:crypto";
import { expect as baseExpect, test, type Page } from "@playwright/test";
import { gitClient } from "./git-client";
import { call, setup, shots, type Schema } from "./m7";

// The whole suite runs these beside other specs on one stack: allow for load.
const expect = baseExpect.configure({ timeout: 15000 });

test.describe.configure({ mode: "serial", timeout: 90000 });

/**
 * The dev server reaches itself as `server:8080` on the Compose network. That
 * address is private, so mirrors and imports need it on the outbound
 * allowlist; this spec adds it and removes only its own entry afterwards.
 */
const SELF = "server:8080";

let page: Page;
let base: string;
let api: string;
let owner: { username: string };
let group: Schema["Group"];
let project: Schema["Project"];
let token: string;
let root: string;
let addedAllowlist = false;
const errors: string[] = [];

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(180000);
  const context = await setup(browser, baseURL, "Mirrors");
  ({ page, base, api, group, project } = context);
  owner = context.owner;
  page.on("pageerror", (error) => errors.push(error.message));
  const issued = await call<Schema["IssuedToken"]>(page, "POST", "/user/tokens", {
    name: "Mirror e2e " + context.suffix,
    scopes: ["read_repository", "write_repository"],
    expires_at: new Date(Date.now() + 3600000).toISOString(),
  } satisfies Schema["CreateToken"]);
  token = issued.token;
  const settings = await call<Schema["OutboundRequests"]>(
    page,
    "GET",
    "/admin/settings/outbound_requests",
  );
  if (!settings.outbound_local_requests_allowlist.includes(SELF)) {
    await call(page, "PUT", "/admin/settings/outbound_requests", {
      outbound_local_requests_allowlist: [
        ...settings.outbound_local_requests_allowlist,
        SELF,
      ],
    } satisfies Schema["OutboundRequests"]);
    addedAllowlist = true;
  }
  root = mkdtempSync(join(tmpdir(), "bigit-m7-"));
});

test.afterAll(async () => {
  if (addedAllowlist && page) {
    const settings = await call<Schema["OutboundRequests"]>(
      page,
      "GET",
      "/admin/settings/outbound_requests",
    );
    await call(page, "PUT", "/admin/settings/outbound_requests", {
      outbound_local_requests_allowlist:
        settings.outbound_local_requests_allowlist.filter((entry) => entry !== SELF),
    } satisfies Schema["OutboundRequests"]);
  }
  if (root) rmSync(root, { recursive: true, force: true });
  await page?.context().close();
});

test("Git LFS objects are pushed and pulled with the real client", async () => {
  test.setTimeout(240000);
  const git = gitClient(root, owner.username, token);
  const url = "https://localhost:8443/" + project.full_path + ".git";
  const who = ["-c", "user.name=" + owner.username, "-c", "user.email=" + owner.username + "@example.test"];
  // Installs the LFS filters into this run's own (temporary) global config.
  git("", ["lfs", "install"]);
  git("", ["clone", url, "https"]);
  git("https", ["lfs", "track", "*.bin"]);
  const payload = randomBytes(64 * 1024);
  writeFileSync(join(root, "https", "model.bin"), payload);
  git("https", ["add", ".gitattributes", "model.bin"]);
  git("https", [...who, "commit", "-m", "Add a model with Git LFS"]);
  git("https", ["push", "origin", "main"]);

  // A fresh clone downloads the object, not the pointer.
  git("", ["clone", url, "fresh"]);
  expect(readFileSync(join(root, "fresh", "model.bin")).equals(payload)).toBe(true);

  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto(base + "/-/blob/main/model.bin");
  await expect(page.getByText("Stored with Git LFS")).toBeVisible();
  await expect(page.getByText(/65,536-byte object/)).toBeVisible();
  await shots(page, "lfs-blob");

  await page.goto(base + "/-/settings/repository");
  const panel = page.getByRole("heading", { name: "Git Large File Storage (LFS)" });
  await expect(panel).toBeVisible();
  await page.getByRole("button", { name: "Expand Git Large File Storage (LFS)" }).click();
  await expect(page.getByText(/\(1 object\)/)).toBeVisible();
  await expect(page.getByLabel("Enable Git LFS for this project")).toBeChecked();
  await expect(page.getByRole("meter", { name: "LFS storage used" })).toBeVisible();
  await panel.scrollIntoViewIfNeeded();
  await shots(page, "lfs-settings");
});

test("a pull mirror syncs from another project on this server", async () => {
  test.setTimeout(120000);
  const target = await call<Schema["Project"]>(page, "POST", "/projects", {
    name: "Mirror",
    path: "mirror",
    visibility: "private",
    namespace_id: group.namespace_id,
  } satisfies Schema["CreateProject"]);
  const targetBase = "/" + target.full_path;
  await page.goto(targetBase + "/-/settings/mirroring");
  await expect(
    page.getByRole("heading", { name: "Mirroring repositories" }),
  ).toBeVisible();
  const form = page.getByRole("form", { name: "Add new mirror" });
  await expect(form.getByRole("button", { name: "Mirror repository" })).toBeEnabled();
  await form
    .getByLabel("Git repository URL")
    .fill("https://user:secret@example.com/a.git");
  await form.getByRole("button", { name: "Mirror repository" }).click();
  await expect(form.getByRole("alert")).toHaveText(
    "Put the username and password in their own fields, not in the URL.",
  );
  await form
    .getByLabel("Git repository URL")
    .fill("http://" + SELF + "/" + project.full_path + ".git");
  await form.getByLabel("Authentication method").selectOption("password");
  await form.getByLabel("Username", { exact: true }).fill(owner.username);
  await form.getByLabel("Password or access token", { exact: true }).fill(token);
  await form.getByRole("button", { name: "Mirror repository" }).click();
  const row = page.getByRole("list", { name: "Mirrors" }).getByRole("listitem");
  await expect(row).toContainText(project.full_path + ".git");
  await expect(row).toContainText("Username and password (stored)");
  // The credentials are never shown again.
  await row.getByRole("button", { name: "Edit" }).click();
  await expect(
    page.getByRole("form", { name: "Edit mirror" }).getByLabel("Password or access token"),
  ).toHaveValue("");
  await row.getByRole("button", { name: "Close editor" }).click();

  await row.getByRole("button", { name: "Update now" }).click();
  await expect(row.getByText("Updated", { exact: true })).toBeVisible({
    timeout: 60000,
  });
  await shots(page, "mirroring");
  const tree = await call<Schema["TreeEntry"][]>(
    page,
    "GET",
    "/projects/" + String(target.id) + "/repository/tree?ref=main",
  );
  expect(tree.map((entry) => entry.name)).toContain("README.md");

  // A second update right away is refused by the rate limit or as running.
  await row.getByRole("button", { name: "Update now" }).click();
  await expect(page.locator("[data-sonner-toast]").first()).toBeVisible();

  await row.getByRole("button", { name: "Remove" }).click();
  await page
    .getByRole("dialog", { name: "Remove mirror?" })
    .getByRole("button", { name: "Remove mirror" })
    .click();
  await expect(page.getByText("There are currently no mirrored repositories.")).toBeVisible();
});

test("a project is imported by URL and its status followed", async () => {
  test.setTimeout(120000);
  await page.goto("/projects/new");
  await page.getByRole("link", { name: "Import project" }).click();
  await page.waitForURL("/projects/import");
  const form = page.getByRole("form", { name: "Import project" });
  await expect(form.getByRole("button", { name: "Import project" })).toBeEnabled();
  await expect(
    form.getByText("Issues and merge requests are imported only from GitLab.", {
      exact: false,
    }),
  ).toBeVisible();
  await form
    .getByLabel("Git repository URL")
    .fill("http://" + SELF + "/" + project.full_path + ".git");
  await form.getByLabel("Username (optional)").fill(owner.username);
  await form.getByLabel("Password or access token (optional)").fill(token);
  await form.getByLabel("Project name", { exact: true }).fill("Imported");
  await form.getByLabel("Project namespace", { exact: true }).selectOption(String(group.namespace_id));
  await form.getByLabel("Project path", { exact: true }).fill("imported");
  await shots(page, "import-form");
  await form.getByRole("button", { name: "Import project" }).click();
  await page.waitForURL("/" + group.full_path + "/imported/-/import");
  await expect(page.getByRole("status").filter({ hasText: /^Import / })).toHaveText(
    "Import finished",
    { timeout: 60000 },
  );
  await shots(page, "import-status");
  await page.getByRole("link", { name: "Go to the project" }).click();
  await page.waitForURL("/" + group.full_path + "/imported");
  await expect(page.getByText("README.md").first()).toBeVisible();

  // The GitLab source asks for the instance, the project and a token.
  await page.goto("/projects/import");
  await page.getByLabel("GitLab", { exact: true }).check();
  await expect(page.getByLabel("GitLab instance URL")).toBeVisible();
  await expect(page.getByLabel("GitLab project")).toBeVisible();
  await expect(page.getByLabel("Personal access token")).toHaveAttribute("type", "password");
  expect(errors).toEqual([]);
});
