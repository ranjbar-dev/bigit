import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { accept, account, confidential, provisionAdmin } from "./account";

type Schema = components["schemas"];
const origin = "http://localhost:3000";
const windows = process.platform === "win32";
const gpg = windows ? "C:/Program Files/Git/usr/bin/gpg.exe" : "gpg";
const gpgconf = windows
  ? "C:/Program Files/Git/usr/bin/gpgconf.exe"
  : "gpgconf";

function mutate<T>(page: Page, path: string, body: object): Promise<T>;
function mutate(page: Page, path: string): Promise<void>;
async function mutate(
  page: Page,
  path: string,
  body?: object,
): Promise<unknown> {
  const method = body ? "POST" : "DELETE";
  const response = await confidential(method + " " + path, async () => {
    const csrf = await page.request.get("/api/v1/csrf");
    const { token }: Schema["Csrf"] = await csrf.json();
    return page.request.fetch("/api/v1" + path, {
      method,
      data: body,
      maxRedirects: 0,
      headers: { Origin: origin, "X-CSRF-Token": token },
    });
  });
  expect(response.status(), method + " " + path).toBe(body ? 200 : 204);
  return body ? response.json() : undefined;
}

test("an OpenPGP commit loses its Verified badge when its signing key is removed", async ({
  page,
  baseURL,
}) => {
  test.setTimeout(150000);
  if (baseURL !== origin)
    throw new Error("OpenPGP test requires local Compose");
  const user = account("pgp");
  const root = mkdtempSync(join(tmpdir(), "bigit-pgp-"));
  const path = (name: string) => join(root, name).replaceAll("\\", "/");
  const home = path("keyring");
  const repo = path("repo");
  const env = {
    ...process.env,
    GNUPGHOME: home.replace(
      /^([A-Za-z]):/,
      (_, drive: string) => "/" + drive.toLowerCase(),
    ),
    GIT_CONFIG_GLOBAL: path("gitconfig"),
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_CONFIG_COUNT: "0",
    GIT_TERMINAL_PROMPT: "0",
    GIT_SSL_CAINFO: path("ca.pem"),
  } satisfies NodeJS.ProcessEnv;
  for (const key of Object.keys(env)) {
    if (
      /^(GIT_TRACE|GIT_CONFIG_PARAMETERS|GIT_CURL_VERBOSE|GIT_SSL_NO_VERIFY)/i.test(
        key,
      )
    )
      Reflect.deleteProperty(env, key);
  }
  function run(tool: string, args: string[], extra: NodeJS.ProcessEnv = {}) {
    const result = spawnSync(tool, args, {
      cwd: repo,
      encoding: "utf8",
      timeout: 30000,
      env: { ...env, ...extra },
    });
    expect(result.status, tool + " " + args[0]).toBe(0);
    return result.stdout.trim();
  }
  try {
    mkdirSync(home, { mode: 0o700 });
    mkdirSync(repo);
    writeFileSync(path("gitconfig"), "");
    run(gpg, [
      "--batch",
      "--pinentry-mode",
      "loopback",
      "--passphrase",
      "",
      "--quick-generate-key",
      user.username + " <" + user.email + ">",
      "ed25519",
      "sign",
      "1d",
    ]);
    const public_key = run(gpg, ["--batch", "--armor", "--export", user.email]);
    expect(public_key.startsWith("-----BEGIN PGP PUBLIC KEY BLOCK-----")).toBe(
      true,
    );
    run("git", ["init", "--initial-branch=main"]);
    writeFileSync(path("repo/release.txt"), "OpenPGP release\n");
    run("git", ["add", "release.txt"]);
    run("git", [
      "-c",
      "user.name=" + user.username,
      "-c",
      "user.email=" + user.email,
      "-c",
      "gpg.program=" + gpg,
      "-c",
      "gpg.format=openpgp",
      "commit",
      "-S" + user.email,
      "-m",
      "Sign release with OpenPGP",
    ]);
    const sha = run("git", ["rev-parse", "HEAD"]);
    run("git", ["-c", "gpg.program=" + gpg, "verify-commit", sha]);
    const ca = run("docker", [
      "compose",
      "-f",
      resolve(__dirname, "../deploy/docker-compose.dev.yml"),
      "exec",
      "-T",
      "proxy",
      "cat",
      "/data/caddy/pki/authorities/local/root.crt",
    ]);
    writeFileSync(path("ca.pem"), ca + "\n");

    await accept(page, provisionAdmin(user, baseURL), user);
    const signing = await mutate<Schema["GpgKey"]>(page, "/user/gpg_keys", {
      public_key,
    } satisfies Schema["AddGpgKey"]);
    const group = await mutate<Schema["Group"]>(page, "/groups", {
      name: "Signed packages",
      path: "signed-" + user.username.slice(4),
    } satisfies Schema["CreateGroup"]);
    const project = await mutate<Schema["Project"]>(page, "/projects", {
      namespace_id: group.namespace_id,
      name: "OpenPGP",
      path: "openpgp",
      visibility: "private",
    } satisfies Schema["CreateProject"]);
    const issued = await mutate<Schema["IssuedToken"]>(page, "/user/tokens", {
      name: "OpenPGP release push",
      scopes: ["read_repository", "write_repository"],
      expires_at: new Date(Date.now() + 3600000).toISOString(),
    } satisfies Schema["CreateToken"]);
    try {
      const auth = Buffer.from(user.username + ":" + issued.token).toString(
        "base64",
      );
      run(
        "git",
        [
          "push",
          "https://localhost:8443/" + project.full_path + ".git",
          "main",
        ],
        {
          GIT_CONFIG_COUNT: windows ? "2" : "1",
          GIT_CONFIG_KEY_0: "http.https://localhost:8443/.extraHeader",
          GIT_CONFIG_VALUE_0: "Authorization: Basic " + auth,
          GIT_CONFIG_KEY_1: "http.sslBackend",
          GIT_CONFIG_VALUE_1: "openssl",
        },
      );
    } finally {
      await mutate(page, "/user/tokens/" + issued.info.id);
    }
    const url = "/" + project.full_path + "/-/commit/" + sha;
    await page.goto(url);
    await expect(page.getByText("Verified", { exact: true })).toBeVisible();
    await mutate(page, "/user/gpg_keys/" + signing.id);
    await page.reload();
    await expect(page.getByText("Unverified", { exact: true })).toBeVisible();
    const response = await page.request.get(
      "/api/v1/projects/" +
        project.id +
        "/repository/commits/" +
        sha +
        "/signature",
    );
    expect(response.status()).toBe(200);
    const signature: Schema["Signature"] = await response.json();
    expect(signature.status).toBe("unknown_key");
    expect(signature.user_id ?? null).toBeNull();
  } finally {
    spawnSync(gpgconf, ["--kill", "gpg-agent"], { env, timeout: 10000 });
    rmSync(root, { recursive: true, force: true, maxRetries: 5 });
  }
});
