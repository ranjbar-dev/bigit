import { randomBytes } from "node:crypto";
import { expect, test } from "@playwright/test";
import { pool, signedIn } from "./pool";

const origin = "http://localhost:3000";

// Personal to-dos on the To-Do List: write one, snooze it, wake it, edit it,
// mark it done and delete it. It uses the first pooled account, whose list
// other specs do not expect to be empty, and deletes what it creates.
test("a personal to-do can be added, snoozed, edited, done and deleted", async ({
  browser,
  baseURL,
}) => {
  test.setTimeout(120000);
  if (baseURL !== origin)
    throw new Error("Run on the local Compose stack only");
  const [person] = pool();
  const page = await signedIn(browser, baseURL, person, "light");
  const title = "Call the bank " + randomBytes(4).toString("hex");
  await page.goto("/dashboard/todos");
  await page.getByRole("button", { name: "New to-do" }).click();
  const dialog = page.getByRole("dialog", { name: "New to-do" });
  await dialog.getByLabel("Title").fill(title);
  await dialog.getByLabel("Notes").fill("Ask about the fees");
  await dialog.getByRole("button", { name: "Add to-do" }).click();
  await expect(dialog).toBeHidden();

  const items = page.getByRole("list", { name: "To-do items" });
  const row = items.getByRole("listitem").filter({ hasText: title });
  await expect(row).toContainText("Ask about the fees");

  // Snooze it until tomorrow: it moves to the Snoozed tab.
  await row.getByRole("button", { name: "More actions: " + title }).click();
  await page.getByRole("menuitem", { name: "Until tomorrow" }).click();
  await expect(row).toHaveCount(0);
  await page.getByRole("link", { name: "Snoozed", exact: true }).click();
  await expect(row).toContainText("Snoozed until");
  await row.getByRole("button", { name: "More actions: " + title }).click();
  await page.getByRole("menuitem", { name: "Remove snooze" }).click();
  await expect(row).toHaveCount(0);

  // Back on To Do: edit it, then mark it as done.
  await page.getByRole("link", { name: /^To Do/ }).click();
  await row.getByRole("button", { name: "More actions: " + title }).click();
  await page.getByRole("menuitem", { name: "Edit" }).click();
  const edit = page.getByRole("dialog", { name: "Edit to-do" });
  await edit.getByLabel("Title").fill(title + " today");
  await edit.getByRole("button", { name: "Save changes" }).click();
  const edited = items
    .getByRole("listitem")
    .filter({ hasText: title + " today" });
  await expect(edited).toBeVisible();
  await edited
    .getByRole("button", { name: "Mark as done: " + title + " today" })
    .click();
  await expect(edited).toHaveCount(0);

  // Done: it can be deleted for good.
  await page.getByRole("link", { name: "Done", exact: true }).click();
  await edited
    .getByRole("button", { name: "More actions: " + title + " today" })
    .click();
  await page.getByRole("menuitem", { name: "Delete" }).click();
  await expect(edited).toHaveCount(0);
  await page.context().close();
});
