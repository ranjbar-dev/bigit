import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { expect, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { mutate } from "./git-client";

type Schema = components["schemas"];

/**
 * Helpers for the specs that drive real clients (docker, npm, cargo) against
 * the dev stack. They need those binaries on the workstation, so they run only
 * with BIGIT_E2E_CLIENTS=1; the hosted job without them skips them.
 */
export const clientsEnabled = process.env.BIGIT_E2E_CLIENTS === "1";
export const CLIENTS_REASON =
  "Needs the real docker, npm and cargo clients on this machine: set BIGIT_E2E_CLIENTS=1";

export type Ran = { status: number | null; stdout: string; stderr: string };

/**
 * Runs a client with an explicit environment. `secrets` are removed from the
 * output kept for failure messages, so a token never reaches a test report.
 */
export function run(
  command: string,
  args: string[],
  options: {
    cwd?: string;
    env?: NodeJS.ProcessEnv;
    input?: string;
    timeout?: number;
    secrets?: string[];
  } = {},
): Ran {
  const result = spawnSync(command, args, {
    cwd: options.cwd,
    env: options.env ?? process.env,
    input: options.input,
    encoding: "utf8",
    timeout: options.timeout ?? 120_000,
    windowsHide: true,
  });
  const scrub = (text: string | null | undefined) => {
    let out = text ?? "";
    for (const secret of options.secrets ?? [])
      if (secret) out = out.split(secret).join("[secret]");
    return out;
  };
  return {
    status: result.status,
    stdout: scrub(result.stdout),
    stderr: scrub(result.stderr) + (result.error ? String(result.error) : ""),
  };
}

/** Like `run`, but fails the test (with the scrubbed output) unless it exits 0. */
export function ok(
  label: string,
  command: string,
  args: string[],
  options: Parameters<typeof run>[2] = {},
) {
  const result = run(command, args, options);
  expect(
    result.status,
    label + " failed:\n" + result.stdout.slice(-3000) + "\n" + result.stderr.slice(-3000),
  ).toBe(0);
  return result.stdout.trim();
}

/** A private temporary directory, removed by `dispose`. */
export function scratch(prefix: string) {
  const root = mkdtempSync(join(tmpdir(), "bigit-" + prefix + "-"));
  return {
    root,
    path: (...parts: string[]) => join(root, ...parts),
    dispose: () => rmSync(root, { recursive: true, force: true }),
  };
}

/** The npm CLI, run by this Node (Windows ships it as a .cmd shim). */
export function npmCommand(): [string, string[]] {
  const bin = dirname(process.execPath);
  for (const cli of [
    join(bin, "node_modules", "npm", "bin", "npm-cli.js"),
    join(bin, "..", "lib", "node_modules", "npm", "bin", "npm-cli.js"),
  ])
    if (existsSync(cli)) return [process.execPath, [cli]];
  return ["npm", []];
}

/**
 * Environment for a child process with the user's own client configuration
 * left out: only the system basics are passed through.
 */
export function cleanEnv(extra: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  const keep = [
    "PATH",
    "Path",
    "SystemRoot",
    "SYSTEMROOT",
    "windir",
    "ComSpec",
    "PATHEXT",
    "TEMP",
    "TMP",
    "TMPDIR",
    "LOCALAPPDATA",
    "APPDATA",
    "ProgramData",
    "ProgramFiles",
    "ProgramW6432",
    "USERPROFILE",
    "HOME",
    "HOMEDRIVE",
    "HOMEPATH",
    "LANG",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "DOCKER_HOST",
  ];
  const env: NodeJS.ProcessEnv = {};
  for (const key of keep) if (process.env[key] !== undefined) env[key] = process.env[key];
  return { ...env, ...extra };
}

/** A personal access token valid for an hour, and how to revoke it. */
export async function mintToken(page: Page, name: string, scopes: string[]) {
  const issued = await mutate<Schema["IssuedToken"]>(page, "/user/tokens", {
    name,
    scopes,
    expires_at: new Date(Date.now() + 3600000).toISOString(),
  } satisfies Schema["CreateToken"]);
  return {
    token: issued.token,
    revoke: () =>
      mutate(page, "/user/tokens/" + String(issued.info.id), {}, "DELETE", 204),
  };
}
