import { randomBytes } from "node:crypto";
import { expect, test } from "@playwright/test";

/**
 * Credential forms must not submit natively before React has hydrated: a
 * native GET or POST would put the password into the page URL or a request
 * body that nobody meant to send. The JavaScript bundles are held back, the
 * form is filled and submitted (Enter and click), and no request may carry
 * the password until the hydrated form sends it to its API endpoint (answered
 * by the test, not the server).
 */
const forms = [
  {
    path: "/login",
    fields: ["Username or email", "Password"],
    submit: "Sign in",
    endpoint: "/api/v1/auth/login",
  },
  {
    path: "/invite/" + randomBytes(24).toString("base64url"),
    fields: ["New password", "Confirm password"],
    submit: "Accept invitation",
    endpoint: "/api/v1/auth/invitations/",
  },
];

for (const form of forms) {
  test(
    "the " + form.submit + " form is inert until hydrated",
    async ({ browser, baseURL }) => {
      const context = await browser.newContext({ baseURL });
      const page = await context.newPage();
      let release = () => {};
      const gate = new Promise<void>((resolve) => {
        release = resolve;
      });
      await page.route(/\/_next\/static\/.+\.js(\?.*)?$/, async (route) => {
        await gate;
        await route.continue();
      });
      // The hydrated submission is answered here, so failed sign-ins and
      // invitation attempts do not count against the server's rate limits.
      await page.route("**" + form.endpoint + "**", (route) =>
        route.fulfill({
          status: 401,
          contentType: "application/problem+json",
          body: JSON.stringify({
            type: "about:blank",
            title: "Unauthorized",
            status: 401,
          }),
        }),
      );
      const secret = "PreHydration-" + randomBytes(9).toString("hex");
      const carrying: string[] = [];
      page.on("request", (request) => {
        const body = request.postData() ?? "";
        if (request.url().includes(secret) || body.includes(secret))
          carrying.push(request.method() + " " + new URL(request.url()).pathname);
      });
      await page.goto(form.path, { waitUntil: "commit" });
      const button = page.getByRole("button", { name: form.submit, exact: true });
      await expect(button).toBeVisible();
      // Server-rendered HTML: the submit button is disabled before hydration.
      await expect(button).toBeDisabled();
      const [first, last] = form.fields;
      await page
        .getByLabel(first, { exact: true })
        .fill(first === "Username or email" ? "nobody-" + randomBytes(4).toString("hex") : secret);
      const password = page.getByLabel(last, { exact: true });
      await password.fill(secret);
      await button.click({ force: true });
      await password.press("Enter");
      await page.waitForTimeout(500);
      expect(carrying).toEqual([]);
      expect(page.url()).toBe(new URL(form.path, baseURL).toString());

      release();
      await expect(button).toBeEnabled({ timeout: 30000 });
      // Hydration keeps what was typed, the focus and the button's label.
      await expect(password).toHaveValue(secret);
      await expect(password).toBeFocused();
      await expect(button).toHaveText(form.submit);
      expect(carrying).toEqual([]);

      const sent = page.waitForResponse((response) =>
        new URL(response.url()).pathname.startsWith(form.endpoint),
      );
      await button.click();
      expect((await sent).ok()).toBe(false);
      await expect(
        page.getByRole("alert").filter({ hasText: "could not be verified" }),
      ).toBeVisible();
      expect(carrying).toHaveLength(1);
      expect(carrying[0]).toMatch(new RegExp("^POST " + form.endpoint));
      await context.close();
    },
  );
}
