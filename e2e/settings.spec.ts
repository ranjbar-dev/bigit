import { generateKeyPairSync, randomBytes } from "node:crypto";
import { expect, test, type Page } from "@playwright/test";
import { authorizeForm } from "./account";
import { mutate } from "./git-client";
import { workspace, type Workspace } from "./m5-m6";
import { mainNav } from "./sidebar";
import type { components } from "../web/src/lib/api/schema";

type Schema = components["schemas"];

/**
 * Settings parity (FE-S1 to FE-S8): a group's General settings (rename, a new
 * path, transfer, delete and restore), the project feature switches hiding
 * the wiki, and deploy keys under Repository settings.
 */
test.describe.configure({ mode: "serial" });

let w: Workspace;
let groupPath: string;

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  w = await workspace(browser, baseURL, "Settings");
  groupPath = "/" + w.group.full_path;
});

test.afterAll(() => {
  expect(w.errors, "Uncaught page errors").toEqual([]);
});

/** Opens a settings block by its title. */
async function expand(page: Page, title: string) {
  await page
    .getByRole("region", { name: title, exact: true })
    .getByRole("button", { name: "Expand " + title })
    .click();
}

/** A form found by its accessible name. */
const form = (page: Page, name: string) =>
  page.getByRole("form", { name, exact: true });

/** An OpenSSH Ed25519 public key line. */
function ed25519(comment: string) {
  const der = generateKeyPairSync("ed25519").publicKey.export({
    type: "spki",
    format: "der",
  });
  const part = (bytes: Buffer) => {
    const length = Buffer.alloc(4);
    length.writeUInt32BE(bytes.length);
    return Buffer.concat([length, bytes]);
  };
  const blob = Buffer.concat([
    part(Buffer.from("ssh-ed25519")),
    part(der.subarray(der.length - 32)),
  ]);
  return "ssh-ed25519 " + blob.toString("base64") + " " + comment;
}

test("a group Owner renames the group and changes its path", async () => {
  const { page } = w;
  await page.goto(groupPath);
  await page.getByRole("link", { name: "Settings", exact: true }).click();
  await page.waitForURL(groupPath + "/-/settings/general");
  await expect(
    page.getByRole("heading", { level: 1, name: "General settings" }),
  ).toBeVisible();
  const naming = form(page, "Naming");
  await expect(naming.getByLabel("Group name")).toHaveValue(w.group.name);
  await naming.getByLabel("Group name").fill("Renamed " + w.suffix);
  await naming
    .getByLabel("Group description (optional)")
    .fill("Settings parity checks");
  await naming.getByRole("button", { name: "Save changes" }).click();
  await expect(
    page.getByText("Group 'Renamed " + w.suffix + "' was updated."),
  ).toBeVisible();
  await page.reload();
  await expect(form(page, "Naming").getByLabel("Group name")).toHaveValue(
    "Renamed " + w.suffix,
  );

  await expand(page, "Advanced");
  await expect(page.getByRole("note").first()).toContainText("redirect");
  const moved = "settings-moved-" + w.suffix;
  const change = form(page, "Change group URL");
  await change.getByLabel("Group URL").fill(moved);
  await change.getByRole("button", { name: "Change group URL" }).click();
  await page.waitForURL("/" + moved + "/-/settings/general");
  // The old path redirects to the new one.
  await page.goto(groupPath);
  await page.waitForURL("/" + moved);
  groupPath = "/" + moved;
});

test("a group moves under another owned group and back to the top level", async () => {
  const { page } = w;
  const parent = await mutate<Schema["Group"]>(page, "/groups", {
    name: "Parent " + w.suffix,
    path: "settings-parent-" + w.suffix,
  } satisfies Schema["CreateGroup"]);
  const path = groupPath.slice(1);
  async function transfer(option: string, expected: string) {
    await page.goto(groupPath + "/-/settings/general");
    await expand(page, "Advanced");
    const move = form(page, "Transfer group");
    await move
      .getByLabel("Select parent group")
      .selectOption({ label: option });
    await move.getByLabel("Confirm group path").fill(groupPath.slice(1));
    await move.getByRole("button", { name: "Transfer group" }).click();
    await page.waitForURL("/" + expected);
    groupPath = "/" + expected;
  }
  await transfer(parent.full_path, parent.full_path + "/" + path);
  await expect(
    page.getByRole("navigation", { name: "Breadcrumb" }),
  ).toContainText(parent.full_path);
  await transfer("No parent group (top level)", path);
});

test("a deleted group is restored by its ID", async () => {
  const { page } = w;
  const doomed = await mutate<Schema["Group"]>(page, "/groups", {
    name: "Doomed " + w.suffix,
    path: "settings-doomed-" + w.suffix,
  } satisfies Schema["CreateGroup"]);
  await page.goto("/" + doomed.full_path + "/-/settings/general");
  await expand(page, "Advanced");
  const remove = form(page, "Delete group");
  await remove.getByLabel("Confirm group path").fill(doomed.full_path);
  await authorizeForm(page, "Delete group", w.owner.password);
  await remove.getByRole("button", { name: "Delete group" }).click();
  await page.waitForURL("/groups/restore?id=" + String(doomed.id));
  await expect(page.getByRole("status").first()).toContainText(
    "#" + String(doomed.id),
  );
  await page.getByRole("button", { name: "Restore group" }).click();
  await page.waitForURL("/" + doomed.full_path);
  await expect(
    page.getByRole("heading", { level: 1, name: doomed.name }),
  ).toBeVisible();
});

test("turning the wiki off removes it from the sidebar", async () => {
  const { page, base } = w;
  const wiki = mainNav(page).getByRole("link", {
    name: "Wiki",
    exact: true,
    includeHidden: true,
  });
  async function setWiki(on: boolean) {
    await page.goto(base + "/-/settings/general");
    await expand(page, "Visibility, project features, permissions");
    const features = form(page, "Project features");
    const toggle = features.getByRole("switch", { name: /^Wiki/ });
    await toggle.setChecked(on);
    await features.getByRole("button", { name: "Save changes" }).click();
    await expect(page.getByText("Project features saved.")).toBeVisible();
  }
  await page.goto(base);
  await expect(wiki).toHaveCount(1);
  await setWiki(false);
  await expect(wiki).toHaveCount(0);
  await page.goto(base + "/-/wikis");
  await expect(
    page.getByRole("heading", { name: "Page not found" }),
  ).toBeVisible();
  await expect(wiki).toHaveCount(0);
  await setWiki(true);
  await expect(wiki).toHaveCount(1);
});

test("a Maintainer adds and removes a deploy key", async () => {
  const { page, base } = w;
  const title = "Deploy " + randomBytes(3).toString("hex");
  await page.goto(base + "/-/settings/repository");
  await expect(
    page.getByRole("heading", { level: 1, name: "Repository settings" }),
  ).toBeVisible();
  await expand(page, "Deploy keys");
  await expect(
    page.getByText(/can never push to protected branches or tags/),
  ).toBeVisible();
  await page.getByRole("button", { name: "Add new key" }).click();
  const add = form(page, "Add new deploy key");
  await add.getByLabel("Title").fill(title);
  await add.getByLabel("Key", { exact: true }).fill(ed25519("e2e@settings"));
  await add.getByLabel(/Grant write permissions to this key/).check();
  await authorizeForm(page, "Add key", w.owner.password);
  await add.getByRole("button", { name: "Add key" }).click();
  const list = page.getByRole("list", { name: "Deploy keys" });
  await expect(list).toContainText(title);
  await expect(list).toContainText("Read-write");
  await expect(list).toContainText("SHA256:");

  await list
    .getByRole("button", { name: "Remove deploy key " + title })
    .click();
  await authorizeForm(page, "Remove deploy key", w.owner.password);
  await page
    .getByRole("button", { name: "Remove deploy key", exact: true })
    .click();
  await expect(page.getByText("No deploy keys yet.")).toBeVisible();
});
