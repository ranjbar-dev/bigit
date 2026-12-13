import { test, expect } from "@playwright/test";

test("API liveness", async ({ request }) => {
  const response = await request.get(
    (process.env.API_URL ?? "http://127.0.0.1:8080") + "/-/health",
  );
  expect(response.status()).toBe(200);
  expect(await response.json()).toEqual({ status: "ok" });
  expect(response.headers()["x-content-type-options"]).toBe("nosniff");
});
for (const width of [375, 1280]) {
  test("keyboard navigation at " + width, async ({ page }) => {
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await page.setViewportSize({ width, height: 800 });
    await page.emulateMedia({ colorScheme: "light" });
    const response = await page.goto("/");
    expect(response?.headers()["content-security-policy"]).toContain("'nonce-");
    await expect(
      page.getByRole("heading", { name: "Sign in to BiGit" }),
    ).toBeVisible();
    await expect(page.getByLabel("Password", { exact: true })).toBeEditable();
    await expect(page.locator("html")).toHaveClass(/light/);
    await page.keyboard.press("Control+k");
    await expect(page.getByRole("dialog")).toBeVisible();
    await page.getByText("Use dark theme").click();
    await expect(page.locator("html")).toHaveClass(/dark/);
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);
    expect(errors).toEqual([]);
  });
}
