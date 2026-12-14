import { randomBytes } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import {
  CLIENTS_REASON,
  clientsEnabled,
  cleanEnv,
  mintToken,
  npmCommand,
  ok,
  run,
  scratch,
} from "./clients";
import { workspace, type Workspace } from "./m5-m6";

type Schema = components["schemas"];

/**
 * The M6 gate with the real package clients (docs/ROADMAP.md): `npm publish`
 * of a scoped package and `npm install` of it in a fresh directory, and
 * `cargo publish` of a crate and a build of another crate that depends on it
 * through the namespace's sparse index, all against the dev stack with a
 * personal access token.
 *
 * Each client gets only temporary configuration: npm a `--userconfig`, an
 * empty `--globalconfig` and its own cache; cargo its own CARGO_HOME. The
 * token reaches them through the environment (`${BIGIT_TOKEN}` in .npmrc,
 * CARGO_REGISTRIES_BIGIT_TOKEN), never a file outside the temporary
 * directory, which is removed afterwards, and the token is revoked.
 *
 *   BIGIT_E2E_CLIENTS=1 pnpm -C e2e exec playwright test package-clients.spec.ts
 */
test.skip(!clientsEnabled, CLIENTS_REASON);
test.describe.configure({ mode: "serial" });

const WEB = "http://localhost:3000";
let w: Workspace;
let token: string;
let revoke: (() => Promise<unknown>) | undefined;
let dir: ReturnType<typeof scratch>;
const marker = randomBytes(6).toString("hex");

async function packages() {
  const response = await w.page.request.get(
    "/api/v1" + w.api + "/packages?per_page=100",
  );
  expect(response.status()).toBe(200);
  return (await response.json()) as Schema["Package"][];
}

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120_000);
  w = await workspace(browser, baseURL, "Clients");
  ({ token, revoke } = await mintToken(w.page, "Package clients e2e " + w.suffix, [
    "read_package",
    "write_package",
  ]));
  dir = scratch("packages");
});

test.afterAll(async () => {
  dir?.dispose();
  if (w) {
    await revoke?.();
    expect(w.errors, "Uncaught page errors").toEqual([]);
  }
});

test("npm publish, then npm install in a fresh directory", async () => {
  test.setTimeout(300_000);
  const scope = w.group.full_path;
  const name = "@" + scope + "/widget";
  const project = WEB + "/api/v1/projects/" + String(w.project.id) + "/packages/npm/";
  const instance = WEB + "/api/v1/packages/npm/";
  const [node, cli] = npmCommand();
  const npm = (label: string, cwd: string, args: string[]) =>
    ok(label, node, [...cli, ...args], {
      cwd,
      env: cleanEnv({ BIGIT_TOKEN: token, npm_config_update_notifier: "false" }),
      secrets: [token],
      timeout: 180_000,
    });
  const config = (file: string, registry: string) => {
    writeFileSync(
      file,
      [
        "@" + scope + ":registry=" + registry,
        "//" + registry.replace(/^https?:\/\//, "") + ":_authToken=${BIGIT_TOKEN}",
        "fund=false",
        "audit=false",
        "",
      ].join("\n"),
    );
  };
  const isolated = (userconfig: string) => [
    "--userconfig",
    userconfig,
    "--globalconfig",
    dir.path("npm-global"),
    "--cache",
    dir.path("npm-cache"),
  ];
  writeFileSync(dir.path("npm-global"), "");

  // Publish through the project endpoint.
  const source = dir.path("widget");
  mkdirSync(source);
  writeFileSync(
    dir.path("widget", "package.json"),
    JSON.stringify({ name, version: "1.0.0", main: "index.js", license: "MIT" }),
  );
  writeFileSync(
    dir.path("widget", "index.js"),
    "module.exports = " + JSON.stringify("widget " + marker) + ";\n",
  );
  writeFileSync(dir.path("widget", "README.md"), "# Widget\n");
  config(dir.path("publish.npmrc"), project);
  const whoami = npm("npm whoami", source, ["whoami", "--registry", project, ...isolated(dir.path("publish.npmrc"))]);
  expect(whoami).toBe(w.owner.username);
  npm("npm publish", source, ["publish", ...isolated(dir.path("publish.npmrc"))]);
  const published = (await packages()).find((p) => p.name === name);
  expect(published?.package_type).toBe("npm");
  expect(published?.version).toBe("1.0.0");

  // A second publish of the same version is refused.
  const again = run(node, [...cli, "publish", ...isolated(dir.path("publish.npmrc"))], {
    cwd: source,
    env: cleanEnv({ BIGIT_TOKEN: token, npm_config_update_notifier: "false" }),
    secrets: [token],
    timeout: 120_000,
  });
  expect(again.status, "re-publishing 1.0.0").not.toBe(0);

  // Install it in a fresh project through the instance-level endpoint.
  const consumer = dir.path("consumer");
  mkdirSync(consumer);
  writeFileSync(
    dir.path("consumer", "package.json"),
    JSON.stringify({ name: "consumer", version: "1.0.0", private: true }),
  );
  config(dir.path("install.npmrc"), instance);
  npm("npm install", consumer, ["install", name + "@1.0.0", ...isolated(dir.path("install.npmrc"))]);
  const loaded = ok("require the installed package", node, [
    "-e",
    "process.stdout.write(require(" + JSON.stringify(name) + "))",
  ], { cwd: consumer });
  expect(loaded).toBe("widget " + marker);
  const lock = JSON.parse(readFileSync(dir.path("consumer", "package-lock.json"), "utf8")) as {
    packages: Record<string, { resolved?: string; integrity?: string }>;
  };
  const entry = lock.packages["node_modules/" + name];
  expect(entry?.resolved?.startsWith(WEB + "/api/v1/")).toBe(true);
  expect(entry?.integrity).toMatch(/^sha512-/);
});

test("cargo publish, then a crate that depends on it builds through the sparse index", async () => {
  test.setTimeout(600_000);
  const namespace = w.group.full_path;
  const crate = "e2e_widget_" + marker;
  const home = dir.path("cargo-home");
  mkdirSync(home);
  writeFileSync(
    dir.path("cargo-home", "config.toml"),
    [
      "[registries.bigit]",
      'index = "sparse+' + WEB + "/api/v1/packages/cargo/" + namespace + '/index/"',
      'credential-provider = "cargo:token"',
      "",
    ].join("\n"),
  );
  const cargo = (label: string, cwd: string, args: string[]) =>
    ok(label, "cargo", args, {
      cwd,
      env: cleanEnv({
        CARGO_HOME: home,
        CARGO_REGISTRIES_BIGIT_TOKEN: token,
        CARGO_TARGET_DIR: dir.path("cargo-target"),
        CARGO_TERM_COLOR: "never",
      }),
      secrets: [token],
      timeout: 300_000,
    });

  const lib = dir.path("widget-crate");
  mkdirSync(dir.path("widget-crate", "src"), { recursive: true });
  writeFileSync(
    dir.path("widget-crate", "Cargo.toml"),
    [
      "[package]",
      'name = "' + crate + '"',
      'version = "0.1.0"',
      'edition = "2021"',
      'license = "MIT"',
      'description = "A widget for the BiGit e2e tests"',
      'publish = ["bigit"]',
      "",
      "[package.metadata.bigit]",
      'project = "app"',
      "",
    ].join("\n"),
  );
  writeFileSync(
    dir.path("widget-crate", "src", "lib.rs"),
    "pub fn greeting() -> &'static str {\n    \"widget " + marker + "\"\n}\n",
  );
  cargo("cargo publish", lib, ["publish", "--registry", "bigit", "--allow-dirty"]);
  const published = (await packages()).find((p) => p.name === crate);
  expect(published?.package_type).toBe("cargo");
  expect(published?.version).toBe("0.1.0");

  const app = dir.path("consumer-crate");
  mkdirSync(dir.path("consumer-crate", "src"), { recursive: true });
  writeFileSync(
    dir.path("consumer-crate", "Cargo.toml"),
    [
      "[package]",
      'name = "consumer"',
      'version = "0.1.0"',
      'edition = "2021"',
      "publish = false",
      "",
      "[dependencies]",
      crate + ' = { version = "0.1.0", registry = "bigit" }',
      "",
    ].join("\n"),
  );
  writeFileSync(
    dir.path("consumer-crate", "src", "main.rs"),
    "fn main() {\n    print!(\"{}\", " + crate + "::greeting());\n}\n",
  );
  cargo("cargo fetch", app, ["fetch"]);
  const output = cargo("cargo run", app, ["run", "--quiet", "--offline"]);
  expect(output).toBe("widget " + marker);
  const lock = readFileSync(dir.path("consumer-crate", "Cargo.lock"), "utf8");
  expect(lock).toContain('name = "' + crate + '"');
  expect(lock).toContain("sparse+" + WEB + "/api/v1/packages/cargo/" + namespace + "/index/");
  expect(lock).toMatch(/checksum = "[0-9a-f]{64}"/);
});
