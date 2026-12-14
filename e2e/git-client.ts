import { spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { expect, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { confidential } from "./account";

type Schema = components["schemas"];
export const origin = "http://localhost:3000";

/** A JSON API call from the signed-in browser context (cookies, Origin and CSRF). */
export async function mutate<T>(
  page: Page,
  endpoint: string,
  data: object,
  method = "POST",
  expected = 200,
): Promise<T> {
  const response = await confidential(method + " " + endpoint, async () => {
    const csrf = await page.request.get("/api/v1/csrf");
    expect(csrf.status()).toBe(200);
    const { token }: Schema["Csrf"] = await csrf.json();
    return page.request.fetch("/api/v1" + endpoint, {
      method,
      data,
      headers: { Origin: origin, "X-CSRF-Token": token },
      maxRedirects: 0,
    });
  });
  expect(response.status(), method + " " + endpoint).toBe(expected);
  return expected === 204 ? (undefined as T) : response.json();
}

/** A file from a dev-stack container that holds only public trust material. */
export function publicFile(service: string, file: string) {
  // `docker compose exec` can exceed the timeout while many workers start at
  // once; a timed-out read (status null) of this read-only file is retried once.
  let result = read(service, file);
  if (result.status === null) result = read(service, file);
  expect(result.status, "Read public trust material from " + service).toBe(0);
  return result.stdout.trim();
}

function read(service: string, file: string) {
  return spawnSync(
    "docker",
    [
      "compose",
      "-f",
      resolve(__dirname, "../deploy/docker-compose.dev.yml"),
      "exec",
      "-T",
      service,
      "cat",
      file,
    ],
    { encoding: "utf8", timeout: 15000 },
  );
}

/**
 * Runs `git` against the dev stack from `root/<cwd>`: HTTPS (localhost:8443,
 * Basic auth with a PAT passed through the environment, never argv) and SSH
 * (localhost:2222 with the `root/signing` key, host key pinned).
 */
export function gitClient(root: string, username: string, token: string) {
  const path = (name: string) => join(root, name).replaceAll("\\", "/");
  const quote = (name: string) =>
    "'" + path(name).replaceAll("'", "'\\''") + "'";
  const host = publicFile("server", "/ssh/ssh_host_ed25519_key.pub");
  const ca = publicFile("proxy", "/data/caddy/pki/authorities/local/root.crt");
  writeFileSync(path("known_hosts"), "[localhost]:2222 " + host + "\n");
  writeFileSync(path("ca.pem"), ca + "\n");
  writeFileSync(path("gitconfig"), "");
  const auth = Buffer.from(username + ":" + token).toString("base64");
  return (cwd: string, args: string[], reject = false) => {
    const https =
      (cwd === "https" &&
        ["push", "fetch", "pull", "ls-remote"].includes(args[0])) ||
      args.some((arg) => arg.startsWith("https://"));
    const env: NodeJS.ProcessEnv = {
      ...process.env,
      GIT_TERMINAL_PROMPT: "0",
      LC_ALL: "C",
      GIT_CONFIG_GLOBAL: path("gitconfig"),
      GIT_CONFIG_NOSYSTEM: "1",
      GIT_SSL_CAINFO: path("ca.pem"),
      GIT_SSH_COMMAND: [
        "ssh -F none -o BatchMode=yes -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes",
        "-o GlobalKnownHostsFile=none -o UserKnownHostsFile=" +
          quote("known_hosts"),
        "-i " + quote("signing"),
      ].join(" "),
      GIT_CONFIG_COUNT: "0",
    };
    // Keep the PAT out of argv, repository config and SSH processes.
    if (https) {
      env.GIT_CONFIG_COUNT = process.platform === "win32" ? "2" : "1";
      if (process.platform === "win32") {
        env.GIT_CONFIG_KEY_1 = "http.sslBackend";
        env.GIT_CONFIG_VALUE_1 = "openssl";
      }
      env.GIT_CONFIG_KEY_0 = "http.https://localhost:8443/.extraHeader";
      env.GIT_CONFIG_VALUE_0 = "Authorization: Basic " + auth;
    }
    for (const key of Object.keys(env)) {
      if (
        /^(GIT_TRACE|GIT_SSL_NO_VERIFY|GIT_CURL_VERBOSE|GIT_CONFIG_PARAMETERS)/i.test(
          key,
        )
      )
        delete env[key];
    }
    const result = spawnSync("git", args, {
      env,
      cwd: path(cwd),
      encoding: "utf8",
      timeout: 30000,
    });
    if (reject) {
      expect(result.status).toBe(1);
      expect(
        /remote rejected.*pre-receive hook declined|protected ref/i.test(
          result.stderr,
        ),
      ).toBe(true);
    } else {
      expect(result.status, "git " + args[0] + " in " + cwd).toBe(0);
    }
    return result.stdout.trim();
  };
}
