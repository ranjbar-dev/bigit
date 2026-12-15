import {
  chromium,
  expect,
  type Browser,
  type BrowserContext,
  type Page,
} from "@playwright/test";
import {
  accept,
  account,
  confidential,
  elevated,
  expectSession,
  provisionAdmin,
  type Account,
} from "./account";
import { mutate } from "./git-client";

/**
 * Two accounts shared by the issue and merge request specs, so the whole suite
 * stays within the invitation-acceptance limit (10 per 15 minutes per client
 * address). Global setup accepts both invitations once and hands the
 * credentials to the workers through the environment (memory only, never
 * written to disk or logs).
 *
 * Password sign-ins are limited too (10 per 15 minutes per client address and
 * login), and most specs sign in as the same two accounts. Global setup signs
 * each account in once and hands that session to the workers the same way;
 * `signedIn` reuses it unless a spec asks for a session of its own.
 */
const KEY = "BIGIT_E2E_POOL";
const SESSIONS = "BIGIT_E2E_POOL_SESSIONS";
const TOKEN = "BIGIT_E2E_POOL_TOKEN";

/**
 * The scopes of the run's token. Creating and revoking personal access tokens
 * is limited per user (10 per 15 minutes, SECURITY.md §2), so the specs that
 * only need a credential for git, docker, npm or cargo share one token of the
 * first pooled account instead of minting their own. Specs that test token
 * behavior (scopes, expiry, revocation) still create their own.
 */
const RUN_SCOPES = [
  "read_repository",
  "write_repository",
  "read_registry",
  "write_registry",
  "read_package",
  "write_package",
];

type RunToken = { id: number; token: string };

type Stored = Awaited<ReturnType<BrowserContext["storageState"]>>;

export async function createPool(baseURL: string, channel?: string) {
  const people = [account("planner"), account("reviewer")];
  const browser = await chromium.launch({ channel });
  try {
    for (const person of people) {
      const context = await browser.newContext({ baseURL });
      await accept(
        await context.newPage(),
        provisionAdmin(person, baseURL),
        person,
      );
      await context.close();
    }
    const sessions: Record<string, Stored> = {};
    for (const person of people) {
      const page = await signIn(browser, baseURL, person, "light");
      sessions[person.username] = await page.context().storageState();
      if (person === people[0]) {
        const issued = await mutate<{ token: string; info: { id: number } }>(
          page,
          "/user/tokens",
          {
            name: "E2E run",
            scopes: RUN_SCOPES,
            expires_at: new Date(Date.now() + 3 * 3600000).toISOString(),
          },
        );
        process.env[TOKEN] = JSON.stringify({
          id: issued.info.id,
          token: issued.token,
        } satisfies RunToken);
      }
      await page.context().close();
    }
    process.env[SESSIONS] = JSON.stringify(sessions);
  } finally {
    await browser.close();
  }
  process.env[KEY] = JSON.stringify(people);
}

function shared(person: Account): Stored | undefined {
  const raw = process.env[SESSIONS];
  if (!raw) return undefined;
  return (JSON.parse(raw) as Record<string, Stored>)[person.username];
}

/** The shared accounts: `[0]` owns projects and authors, `[1]` reviews. */
export function pool(): [Account, Account] {
  const raw = process.env[KEY];
  if (!raw) throw new Error("The shared account pool was not created");
  const people = JSON.parse(raw) as Account[];
  if (people.length !== 2) throw new Error("Malformed account pool");
  return [people[0], people[1]];
}

/**
 * A new browser context signed in as `person`. It shares the pooled account's
 * session from global setup; pass `own` for a session of its own, which a spec
 * needs when it enters sudo mode (sudo belongs to the session).
 */
export async function signedIn(
  browser: Browser,
  baseURL: string,
  person: Account,
  colorScheme: "light" | "dark" = "light",
  own = false,
): Promise<Page> {
  const storageState = own ? undefined : shared(person);
  if (!storageState) return signIn(browser, baseURL, person, colorScheme);
  const context = await browser.newContext({
    baseURL,
    colorScheme,
    storageState,
  });
  const page = await context.newPage();
  await page.goto("/");
  await expectSession(page);
  await expect(
    page.getByRole("button", { name: "User menu for @" + person.username }),
  ).toBeVisible();
  return page;
}

/** A new browser context signed in as `person` with a password. */
async function signIn(
  browser: Browser,
  baseURL: string,
  person: Account,
  colorScheme: "light" | "dark",
): Promise<Page> {
  const context = await browser.newContext({ baseURL, colorScheme });
  const page = await context.newPage();
  // Sign in through the API from the page itself (same origin, cookies and
  // CSRF handling as the app), so the test never races the login form's
  // hydration.
  await page.goto("/login");
  const status = await confidential("Password sign-in", () =>
    page.evaluate(
      async ({ login, password }) => {
        const csrf = await fetch("/api/v1/csrf");
        const { token } = (await csrf.json()) as { token: string };
        const response = await fetch("/api/v1/auth/login", {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
            "X-CSRF-Token": token,
          },
          body: JSON.stringify({ login, password }),
        });
        return response.status;
      },
      { login: person.username, password: person.password },
    ),
  );
  expect(status, "Password sign-in").toBe(200);
  await page.goto("/");
  await expectSession(page);
  await expect(
    page.getByRole("button", { name: "User menu for @" + person.username }),
  ).toBeVisible();
  return page;
}

/**
 * The run's shared token of the first pooled account (see `RUN_SCOPES`). It
 * lives in memory only and global teardown revokes it.
 */
export function runToken(scopes: string[]): string {
  const raw = process.env[TOKEN];
  if (!raw) throw new Error("The run token was not created");
  const missing = scopes.filter((scope) => !RUN_SCOPES.includes(scope));
  if (missing.length > 0)
    throw new Error("The run token lacks the scopes " + missing.join(", "));
  return (JSON.parse(raw) as RunToken).token;
}

/** Revokes the run token from global teardown. */
export async function revokeRunToken(baseURL: string, channel?: string) {
  const raw = process.env[TOKEN];
  if (!raw) return;
  const { id } = JSON.parse(raw) as RunToken;
  const [owner] = pool();
  const browser = await chromium.launch({ channel });
  try {
    const context = await browser.newContext({
      baseURL,
      storageState: shared(owner),
    });
    const page = await context.newPage();
    // Revoking a token needs sudo mode, and the session's 10-minute window
    // has usually lapsed by the end of a run: re-authenticate first.
    await page.goto("/");
    if (!(await elevated(page)))
      await confidential("Sudo", () =>
        mutate(page, "/auth/sudo", { password: owner.password }, "POST", 204),
      );
    await mutate(page, "/user/tokens/" + String(id), {}, "DELETE", 204);
  } finally {
    await browser.close();
  }
  delete process.env[TOKEN];
}
