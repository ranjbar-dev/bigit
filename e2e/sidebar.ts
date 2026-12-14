import { expect, type Locator, type Page } from "@playwright/test";

/** The desktop sidebar's navigation (not the narrow-screen drawer). */
export function mainNav(page: Page): Locator {
  return page.locator("aside").getByRole("navigation", { name: "Main" });
}

/**
 * A link in the main sidebar. The sidebar groups its pages into collapsible
 * sections (Manage, Plan, Code, Build, Deploy, Settings, …); when the link's
 * section is closed, this opens it with its header button first.
 */
export async function sidebarLink(page: Page, name: string): Promise<Locator> {
  const nav = mainNav(page);
  const link = nav.getByRole("link", { name, exact: true });
  const any = nav.getByRole("link", { name, exact: true, includeHidden: true });
  await expect(any).toHaveCount(1);
  if (!(await link.isVisible())) {
    const list = await any.evaluate(
      (element) => element.closest("ul[id]")?.id ?? "",
    );
    expect(list, "the link " + name + " is in no section").not.toBe("");
    const header = nav.locator(`button[aria-controls="${list}"]`);
    await expect(header).toHaveAttribute("aria-expanded", "false");
    await header.click();
    await expect(header).toHaveAttribute("aria-expanded", "true");
  }
  await expect(link).toBeVisible();
  return link;
}
