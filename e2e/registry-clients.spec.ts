import { randomBytes } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import {
  CLIENTS_REASON,
  clientsEnabled,
  cleanEnv,
  mintToken,
  ok,
  run,
  scratch,
} from "./clients";
import { mutate } from "./git-client";
import { until, workspace, type Workspace } from "./m5-m6";
import { cosignKeys, cosignSign, registryToken } from "./oci";

type Schema = components["schemas"];

/**
 * The M5 gate with the real Docker CLI (docs/ROADMAP.md): `docker login`,
 * `docker build`, `docker push` and `docker pull` against the dev registry
 * (https://localhost:5443) with a personal access token; a Trivy scan result
 * appears for the pushed tag; with `require_signed_images` on, pulling the
 * unsigned tag fails with the documented error, works again with the policy
 * off, and works with the policy on once a trusted key signed the image (a
 * cosign signature in the legacy tag scheme, made with Node's crypto).
 *
 * The Docker client gets its own DOCKER_CONFIG in a temporary directory, so the
 * login never touches the user's Docker configuration; the directory, the
 * local images and the token are removed afterwards.
 *
 *   BIGIT_E2E_CLIENTS=1 pnpm -C e2e exec playwright test registry-clients.spec.ts
 */
test.skip(!clientsEnabled, CLIENTS_REASON);
test.describe.configure({ mode: "serial" });

let w: Workspace;
let token: string;
let revoke: (() => Promise<unknown>) | undefined;
let dir: ReturnType<typeof scratch>;
let host: string;
let repository: string;
let image: string;
let digest: string;
let rid: number;
const TAG = "v" + String(Date.now() % 100000);
const content = "hello from bigit " + randomBytes(6).toString("hex") + "\n";

function docker(label: string, args: string[], input?: string) {
  return ok(label, "docker", args, {
    env: cleanEnv({ DOCKER_CONFIG: dir.path("docker") }),
    input,
    secrets: [token],
    timeout: 180_000,
  });
}

function dockerTry(args: string[]) {
  return run("docker", args, {
    env: cleanEnv({ DOCKER_CONFIG: dir.path("docker") }),
    secrets: [token],
    timeout: 180_000,
  });
}

async function get<T>(endpoint: string): Promise<T> {
  const response = await w.page.request.get("/api/v1" + endpoint);
  expect(response.status(), "GET " + endpoint).toBe(200);
  return response.json();
}

const tagDetail = () =>
  get<Schema["RegistryTagDetail"]>(
    w.api + "/registry/repositories/" + String(rid) + "/tags/" + TAG,
  );

function removeLocal() {
  // The image may already be gone; only the pulled copy matters.
  dockerTry(["image", "rm", "-f", image + ":" + TAG]);
}

async function requireSigned(on: boolean) {
  const settings = await mutate<Schema["RegistrySettings"]>(
    w.page,
    w.api + "/registry/settings",
    { require_signed_images: on } satisfies Schema["RegistrySettingsInput"],
    "PUT",
  );
  expect(settings.require_signed_images).toBe(on);
}

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120_000);
  w = await workspace(browser, baseURL, "Docker");
  ({ token, revoke } = await mintToken(w.page, "Docker CLI e2e " + w.suffix, [
    "read_registry",
    "write_registry",
  ]));
  dir = scratch("docker");
  mkdirSync(dir.path("docker"));
  // A config with an (unrelated) auth entry: Docker then stores the login in
  // this file instead of detecting the platform's credential store, so the
  // token never reaches the user's keychain and goes away with the directory.
  writeFileSync(
    dir.path("docker", "config.json"),
    JSON.stringify({ auths: { "bigit-e2e.invalid": {} } }),
  );
  const settings = await get<Schema["RegistrySettings"]>(w.api + "/registry/settings");
  host = settings.registry_host;
  repository = w.project.full_path.toLowerCase() + "/hello";
  image = host + "/" + repository;
});

test.afterAll(async () => {
  if (dir) {
    removeLocal();
    if (host) dockerTry(["logout", host]);
    dir.dispose();
  }
  if (w) {
    await requireSigned(false).catch(() => undefined);
    await revoke?.();
    expect(w.errors, "Uncaught page errors").toEqual([]);
  }
});

test("docker login, build, push and pull with a personal access token", async () => {
  test.setTimeout(300_000);
  // Without credentials the registry refuses the pull.
  const anonymous = dockerTry(["pull", image + ":" + TAG]);
  expect(anonymous.status).not.toBe(0);
  expect(anonymous.stderr).toMatch(/401|unauthorized|denied/i);

  const login = docker("docker login", ["login", host, "--username", w.owner.username, "--password-stdin"], token);
  expect(login).toContain("Login Succeeded");
  const stored = JSON.parse(readFileSync(dir.path("docker", "config.json"), "utf8")) as {
    auths: Record<string, { auth?: string }>;
    credsStore?: string;
  };
  expect(stored.credsStore, "no platform credential store").toBeUndefined();
  expect(stored.auths[host]?.auth, "the login stays in the temporary config").toBeTruthy();

  writeFileSync(dir.path("hello.txt"), content);
  writeFileSync(dir.path("Dockerfile"), "FROM scratch\nCOPY hello.txt /hello.txt\n");
  docker("docker build", ["build", "--tag", image + ":" + TAG, dir.root]);
  docker("docker push", ["push", image + ":" + TAG]);

  const repos = await get<Schema["RegistryRepository"][]>(w.api + "/registry/repositories");
  const repo = repos.find((r) => r.path === repository);
  expect(repo, "the pushed repository is listed").toBeDefined();
  rid = (repo as Schema["RegistryRepository"]).id;
  const detail = await tagDetail();
  digest = detail.tag.digest;
  expect(digest).toMatch(/^sha256:[0-9a-f]{64}$/);
  expect(detail.tag.location).toBe(image + ":" + TAG);
  expect(detail.tag.pushed_by?.username).toBe(w.owner.username);

  // A pull after removing the local copy fetches the same manifest.
  removeLocal();
  docker("docker pull", ["pull", image + ":" + TAG]);
  const pulled = docker("docker image inspect", [
    "image",
    "inspect",
    "--format",
    "{{json .RepoDigests}}",
    image + ":" + TAG,
  ]);
  expect(pulled).toContain(image + "@" + digest);
});

test("an unsigned pull is blocked while the project requires signed images", async () => {
  test.setTimeout(300_000);
  await requireSigned(true);
  removeLocal();
  const denied = dockerTry(["pull", image + ":" + TAG]);
  expect(denied.status, "the unsigned pull must fail").not.toBe(0);
  expect(denied.stderr).toContain("image is not signed by a trusted key");

  // With the policy off the same pull works again.
  await requireSigned(false);
  docker("docker pull (policy off)", ["pull", image + ":" + TAG]);
  removeLocal();

  // Signed by a key the project trusts, the image pulls with the policy on.
  const keys = cosignKeys();
  await mutate(
    w.page,
    w.api + "/signing_keys",
    { name: "e2e cosign " + w.suffix, public_key: keys.publicPem } satisfies Schema["CreateSigningKey"],
    "POST",
    201,
  );
  const auth = await registryToken(repository, w.owner.username, token);
  await cosignSign(repository, auth, image, digest, keys.privateKey);
  const verified = await until(
    tagDetail,
    (d) => d.tag.signature.status === "verified",
    "the signature of " + TAG + " is verified",
    120_000,
  );
  expect(verified.tag.signature.key_name).toBe("e2e cosign " + w.suffix);
  await requireSigned(true);
  docker("docker pull (signed, policy on)", ["pull", image + ":" + TAG]);
});

test("a Trivy scan result appears for the pushed tag", async () => {
  test.setTimeout(240_000);
  // `docker build` pushes an index: the image for linux/amd64 and BuildKit's
  // provenance attestation (unknown/unknown), which is no platform and is
  // never scanned. The image itself is scanned by Trivy.
  const scans = () =>
    get<Schema["TagScan"]>(
      w.api + "/registry/repositories/" + String(rid) + "/tags/" + TAG + "/scan",
    );
  const image = await until(
    scans,
    (s) => s.platforms.some((p) => p.platform?.os === "linux" && p.summary.status === "done"),
    "the linux/amd64 image of " + TAG + " is scanned",
    200_000,
  );
  expect(image.platforms.map((p) => p.platform?.os + "/" + p.platform?.architecture)).toEqual([
    "linux/amd64",
  ]);
  // The tag's own badge is the image's result.
  const settled = await tagDetail();
  expect(settled.tag.platforms.map((p) => p.os + "/" + p.architecture)).toEqual([
    "linux/amd64",
  ]);
  expect(settled.tag.scan.status, settled.tag.scan.error ?? "").toBe("done");
  expect(settled.tag.scan.scanned_at).toBeTruthy();
  expect(settled.tag.scan.scanner_version).toBeTruthy();
  // The UI shows the settled result on the tag page.
  await w.page.goto(w.base + "/-/container_registry");
  await w.page.getByRole("link", { name: repository }).click();
  const row = w.page
    .getByRole("table", { name: "Tags of " + repository })
    .getByRole("row")
    .filter({ hasText: TAG });
  await expect(row).toContainText("No vulnerabilities");
});
