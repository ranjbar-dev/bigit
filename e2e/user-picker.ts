import { expect, type Locator, type Page } from "@playwright/test";

/**
 * The shared user picker (web/src/features/users/user-picker.tsx): a combobox
 * search field that owns a listbox of people. `field` is the combobox's
 * accessible name ("User", "Author", "Search assignees", …).
 */
export type UserPicker = { field: Locator; list: Locator };

function escaped(text: string) {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/**
 * Opens the picker and checks that people are listed before anything is
 * typed (the product requirement), returning the field and its listbox.
 */
export async function openUserPicker(
  scope: Page | Locator,
  field: string | RegExp,
): Promise<UserPicker> {
  const combobox = scope.getByRole("combobox", { name: field, exact: true });
  await combobox.click();
  await expect(combobox).toHaveAttribute("aria-expanded", "true");
  const id = await combobox.getAttribute("aria-controls");
  expect(id, "the open picker names its listbox").toBeTruthy();
  const page = "page" in scope ? scope.page() : scope;
  const list = page.locator(`[id="${String(id)}"]`);
  await expect(list).toHaveRole("listbox");
  await expect(list.getByRole("option").first()).toBeVisible();
  return { field: combobox, list };
}

/** The listed option for `@username`. */
export function userOption(picker: UserPicker, username: string): Locator {
  return picker.list.getByRole("option", {
    name: new RegExp("@" + escaped(username) + "(?![\\w-])"),
  });
}

/** Narrows the list by typing, as a person would. */
export async function searchUsers(picker: UserPicker, text: string) {
  await picker.field.fill(text);
}

/** Opens the picker, searches for `username` and chooses that person. */
export async function chooseUser(
  scope: Page | Locator,
  field: string | RegExp,
  username: string,
): Promise<UserPicker> {
  const picker = await openUserPicker(scope, field);
  await searchUsers(picker, username);
  const option = userOption(picker, username);
  await expect(option).toBeVisible();
  await option.click();
  return picker;
}
