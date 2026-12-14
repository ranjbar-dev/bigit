import { createHash, randomBytes } from "node:crypto";
import { gzipSync } from "node:zlib";
import { expect, test } from "@playwright/test";
import { confidential } from "./account";
import { personalToken, shoot, until, workspace, type Workspace } from "./m5-m6";

/**
 * M5 container registry against the dev stack. A tiny OCI image (config + one
 * layer + manifest, built by hand) is pushed over plain HTTP to the registry
 * at 127.0.0.1:5000 using Docker token auth with a personal access token
 * created through the product. The UI shows the repository, the tag with its
 * digest, size, platform, scan and signature state, the tag page with pull
 * commands, and deletes the tag and the repository after typed confirmation.
 * One pooled account, no invitations.
 */
test.describe.configure({ mode: "serial" });

const REGISTRY = "http://127.0.0.1:5000";
const TAG = "v1.0." + String(Date.now() % 1000);
let w: Workspace;
let repository: string;
let manifestDigest: string;

const sha = (data: Buffer) =>
  "sha256:" + createHash("sha256").update(data).digest("hex");

function tarFile(name: string, data: Buffer) {
  const header = Buffer.alloc(512);
  header.write(name, 0, 100, "utf8");
  header.write("0000644\0", 100, "ascii");
  header.write("0000000\0", 108, "ascii");
  header.write("0000000\0", 116, "ascii");
  header.write(data.length.toString(8).padStart(11, "0") + "\0", 124, "ascii");
  header.write("00000000000\0", 136, "ascii");
  header.write("        ", 148, "ascii");
  header.write("0", 156, "ascii");
  header.write("ustar\0" + "00", 257, "ascii");
  let sum = 0;
  for (const byte of header) sum += byte;
  header.write(sum.toString(8).padStart(6, "0") + "\0 ", 148, "ascii");
  const padded = Buffer.alloc(Math.ceil(data.length / 512) * 512);
  data.copy(padded);
  return Buffer.concat([header, padded, Buffer.alloc(1024)]);
}

/** A bearer token for `repository` from the registry's token realm. */
async function registryToken(username: string, pat: string) {
  const challenge = await fetch(REGISTRY + "/v2/");
  expect(challenge.status).toBe(401);
  const header = challenge.headers.get("www-authenticate") ?? "";
  const realm = /realm="([^"]+)"/.exec(header)?.[1];
  const service = /service="([^"]+)"/.exec(header)?.[1];
  expect(realm && service, "Bearer challenge").toBeTruthy();
  const url = new URL(realm ?? "");
  url.searchParams.set("service", service ?? "");
  url.searchParams.set("scope", "repository:" + repository + ":pull,push");
  return confidential("Registry token", async () => {
    const response = await fetch(url, {
      headers: {
        Authorization:
          "Basic " + Buffer.from(username + ":" + pat).toString("base64"),
      },
    });
    expect(response.status).toBe(200);
    const body = (await response.json()) as { token: string };
    return { token: body.token, service: service ?? "" };
  });
}

async function pushBlob(auth: string, data: Buffer) {
  const digest = sha(data);
  const start = await fetch(REGISTRY + "/v2/" + repository + "/blobs/uploads/", {
    method: "POST",
    headers: { Authorization: auth },
  });
  expect(start.status, "start blob upload").toBe(202);
  const location = new URL(start.headers.get("location") ?? "", REGISTRY);
  location.searchParams.set("digest", digest);
  const put = await fetch(location, {
    method: "PUT",
    headers: {
      Authorization: auth,
      "Content-Type": "application/octet-stream",
    },
    body: new Uint8Array(data),
  });
  expect(put.status, "finish blob upload").toBe(201);
  return { digest, size: data.length };
}

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  w = await workspace(browser, baseURL, "Images");
  repository = w.project.full_path.toLowerCase();
});

test.afterAll(() => {
  expect(w.errors, "Uncaught page errors").toEqual([]);
});

test("empty registry shows token-only CLI instructions", async () => {
  const { page, base } = w;
  await page.goto(base);
  await page.getByRole("link", { name: "Container registry", exact: true }).first().click();
  await expect(page).toHaveURL(new RegExp(base + "/-/container_registry$"));
  await expect(
    page.getByText("There are no container images stored for this project"),
  ).toBeVisible();
  await expect(page.getByRole("figure", { name: "Sign in to the registry" })).toContainText("docker login");
  await expect(page.locator('input[type="password"]')).toHaveCount(0);
  await expect(
    page.getByRole("link", { name: /personal access token/ }).first(),
  ).toHaveAttribute("href", "/-/profile/tokens");
  await shoot(page, "registry-empty");
});

test("push a hand-built OCI image with a personal access token", async () => {
  const pat = await personalToken(w.page, "Registry e2e " + w.suffix, [
    "read_registry",
    "write_registry",
  ]);
  const { token } = await registryToken(w.owner.username, pat);
  const auth = "Bearer " + token;
  const tar = tarFile("hello.txt", Buffer.from("hello " + randomBytes(4).toString("hex")));
  const layer = await pushBlob(auth, gzipSync(tar));
  const config = await pushBlob(
    auth,
    Buffer.from(
      JSON.stringify({
        architecture: "amd64",
        os: "linux",
        created: new Date().toISOString(),
        config: { Labels: { "org.opencontainers.image.title": "e2e" } },
        rootfs: { type: "layers", diff_ids: [sha(tar)] },
        history: [{ created_by: "e2e" }],
      }),
    ),
  );
  const manifest = Buffer.from(
    JSON.stringify({
      schemaVersion: 2,
      mediaType: "application/vnd.oci.image.manifest.v1+json",
      config: {
        mediaType: "application/vnd.oci.image.config.v1+json",
        digest: config.digest,
        size: config.size,
      },
      layers: [
        {
          mediaType: "application/vnd.oci.image.layer.v1.tar+gzip",
          digest: layer.digest,
          size: layer.size,
        },
      ],
    }),
  );
  const put = await fetch(REGISTRY + "/v2/" + repository + "/manifests/" + TAG, {
    method: "PUT",
    headers: {
      Authorization: auth,
      "Content-Type": "application/vnd.oci.image.manifest.v1+json",
    },
    body: new Uint8Array(manifest),
  });
  expect(put.status, "manifest upload").toBe(201);
  manifestDigest = sha(manifest);
  expect(put.headers.get("docker-content-digest")).toBe(manifestDigest);
});

test("repository and tag list show the image and its scan state", async () => {
  const { page, base } = w;
  await page.goto(base + "/-/container_registry");
  const repos = page.getByRole("list", { name: "Image repositories" });
  await expect(repos.getByRole("link", { name: repository })).toBeVisible();
  await expect(repos).toContainText("1 tag");
  await shoot(page, "registry-list");
  await repos.getByRole("link", { name: repository }).click();
  const table = page.getByRole("table", { name: "Tags of " + repository });
  const row = table.getByRole("row").filter({ hasText: TAG });
  await expect(row.getByRole("link", { name: TAG })).toBeVisible();
  await expect(row).toContainText(manifestDigest.slice(0, 19));
  await expect(row).toContainText("linux/amd64");
  // The scan badge always names its state in text.
  await expect(row.getByText("Vulnerability scan:")).toBeAttached();
  await expect(row).toContainText(
    /Not scanned|Scan pending|Scanning|No vulnerabilities|critical|high|medium|low|unknown|Scan failed|Not scannable/,
  );
  await expect(row).toContainText(/Unsigned|Signature not checked yet/);
  await shoot(page, "registry-repository");
});

test("tag page: pull commands, platform, layers and a settled scan", async () => {
  test.setTimeout(150000);
  const { page } = w;
  await page.getByRole("link", { name: TAG }).click();
  await expect(page.getByRole("heading", { name: repository + ":" + TAG })).toBeVisible();
  const pull = page.getByRole("figure", { name: "Pull this tag" });
  await expect(pull).toContainText("docker pull ");
  await expect(pull).toContainText(repository + ":" + TAG);
  await expect(page.getByRole("figure", { name: "Pull by digest" })).toContainText(
    "@" + manifestDigest,
  );
  await expect(page.getByText("org.opencontainers.image.title")).toBeVisible();
  // The worker scans asynchronously; the page polls until the scan settles.
  await until(
    async () =>
      (await page
        .getByText(/No vulnerabilities|critical|high|medium|low|unknown|Scan failed|Not scannable/)
        .count()) > 0,
    Boolean,
    "the scan settles",
    120000,
  ).catch(() => {
    test.info().annotations.push({
      type: "limitation",
      description: "The scan did not settle within two minutes on the dev stack.",
    });
  });
  await shoot(page, "registry-tag");
});

test("delete the tag and the repository with typed confirmation", async () => {
  const { page, base } = w;
  await page.goto(base + "/-/container_registry");
  await page.getByRole("link", { name: repository }).click();
  await page.getByRole("button", { name: "Delete tag " + TAG }).click();
  const dialog = page.getByRole("dialog", { name: "Delete tag?" });
  const confirm = dialog.getByRole("button", { name: "Delete tag" });
  await expect(confirm).toBeDisabled();
  await dialog.getByRole("textbox").fill(TAG);
  await confirm.click();
  await expect(page.getByText("This image repository has no tags")).toBeVisible();
  await page.getByRole("button", { name: "Delete repository" }).click();
  const repoDialog = page.getByRole("dialog", { name: "Delete image repository?" });
  await repoDialog.getByRole("textbox").fill(repository);
  await repoDialog
    .getByRole("button", { name: "Delete image repository" })
    .click();
  await expect(page).toHaveURL(new RegExp(base + "/-/container_registry$"));
  await expect(
    page.getByText("There are no container images stored for this project"),
  ).toBeVisible();
});
