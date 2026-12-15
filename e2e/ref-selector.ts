import { expect, type Locator, type Page } from "@playwright/test";

/**
 * The shared ref selector (`web/src/features/repository/ref-selector.tsx`):
 * a button named "<current ref>, <label>" that opens a searchable dropdown of
 * branches and tags right below it.
 */
export function refSelector(scope: Page | Locator, label: string): Locator {
  return scope.getByRole("button", {
    name: new RegExp(", " + escape(label) + "$"),
  });
}

/** Expects the selector labelled `label` to show `ref`. */
export async function expectRef(
  scope: Page | Locator,
  label: string,
  ref: string,
): Promise<void> {
  await expect(refSelector(scope, label)).toHaveAccessibleName(
    ref + ", " + label,
  );
}

/** Opens the dropdown and waits for its first page of refs. */
export async function openRefSelector(
  scope: Page | Locator,
  label: string,
): Promise<Locator> {
  const trigger = refSelector(scope, label);
  await trigger.click();
  await expect(trigger).toHaveAttribute("aria-expanded", "true");
  const search = scope.getByRole("combobox", { name: /^Search branches/ });
  await expect(search).toBeFocused();
  await expect(scope.getByRole("listbox", { name: label })).toBeVisible();
  return search;
}

/** Searches the dropdown for `ref` and picks it. */
export async function chooseRef(
  scope: Page | Locator,
  label: string,
  ref: string,
): Promise<void> {
  const search = await openRefSelector(scope, label);
  await search.fill(ref);
  // Option names are the ref, then its "default" and "protected" badges.
  await scope
    .getByRole("listbox", { name: label })
    .getByRole("option", { name: new RegExp("^" + escape(ref) + "( |$)") })
    .first()
    .click();
  await expect(refSelector(scope, label)).toHaveAttribute(
    "aria-expanded",
    "false",
  );
}

function escape(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}
