import { expect, test, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import {
  accept,
  account,
  authorizeForm,
  beginSecondFactor,
  expectSession,
  field,
  provisionAdmin,
  signOut,
  submit,
} from "./account";

async function finishSignIn(page: Page, button: string, username: string) {
  const [response] = await Promise.all([
    page.waitForResponse(
      (r) =>
        r.request().method() === "POST" &&
        r.url().endsWith("/api/v1/auth/webauthn/login/finish"),
    ),
    submit(page, button),
  ]);
  expect(response.status()).toBe(200);
  await page.waitForURL("/");
  const identity = await page.evaluate(async () => {
    const response = await fetch("/api/v1/user", { cache: "no-store" });
    if (!response.ok) return null;
    const account: components["schemas"]["User"] = await response.json();
    return account.username;
  });
  expect(identity).toBe(username);
  return expectSession(page);
}

test("a resident passkey authenticates both passwordless and second-factor sign-ins", async ({
  page,
  baseURL,
}) => {
  test.setTimeout(90000);
  const user = account("passkey");
  await accept(page, provisionAdmin(user, baseURL), user);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("WebAuthn.enable");
  const { authenticatorId } = await cdp.send(
    "WebAuthn.addVirtualAuthenticator",
    {
      options: {
        protocol: "ctap2",
        transport: "internal",
        hasResidentKey: true,
        hasUserVerification: true,
        isUserVerified: true,
        automaticPresenceSimulation: true,
      },
    },
  );
  let resident = false;
  let assertions = 0;
  // Record only events for this authenticator and relying party. Never persist key material.
  cdp.on("WebAuthn.credentialAdded", (event) => {
    if (
      event.authenticatorId === authenticatorId &&
      event.credential.rpId === "localhost"
    )
      resident = event.credential.isResidentCredential;
  });
  cdp.on("WebAuthn.credentialAsserted", (event) => {
    if (
      event.authenticatorId === authenticatorId &&
      event.credential.rpId === "localhost"
    )
      assertions++;
  });
  try {
    await test.step("Register a discoverable passkey with user verification", async () => {
      await page.goto("/-/profile/security");
      await submit(page, "Register a passkey");
      await field(page, "Passkey name").fill("Work device");
      await authorizeForm(page, "Add passkey", user.password);
      const [registered] = await Promise.all([
        page.waitForResponse(
          (r) =>
            r.request().method() === "POST" &&
            r.url().endsWith("/api/v1/user/webauthn/register/finish"),
        ),
        submit(page, "Add passkey"),
      ]);
      expect(registered.status()).toBe(200);
      await expect.poll(() => resident).toBe(true);
      await expect(
        page.getByText("Work device", { exact: true }),
      ).toBeVisible();
    });
    await test.step("Discover the account without a username or password", async () => {
      await signOut(page);
      await finishSignIn(page, "Sign in with a passkey", user.username);
      await expect.poll(() => assertions).toBe(1);
    });
    await test.step("Require an assertion to complete password login and rotate the session", async () => {
      await signOut(page);
      const pending = await beginSecondFactor(page, user);
      const verified = await finishSignIn(page, "Use a passkey", user.username);
      expect(verified !== pending).toBe(true);
      await expect.poll(() => assertions).toBe(2);
    });
  } finally {
    await cdp.send("WebAuthn.removeVirtualAuthenticator", { authenticatorId });
    await cdp.detach();
  }
});
