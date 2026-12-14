import { createHash, randomBytes } from "node:crypto";
import { gzipSync } from "node:zlib";
import { expect, test } from "@playwright/test";
import { confidential } from "./account";
import { personalToken, shoot, workspace, type Workspace } from "./m5-m6";

/**
 * M6 package registry against the dev stack: a generic package uploaded with
 * curl-style requests and an npm package published with the body `npm publish`
 * sends (hand-built tarball), both with a personal access token created
 * through the product. The UI lists, filters and shows them with files,
 * SHA-256, README and secret-free install snippets; a Maintainer deletes a
 * file and a version. One pooled account, no invitations.
 */
test.describe.configure({ mode: "serial" });

const SERVER = "http://127.0.0.1:8080";
let w: Workspace;
let token: string;
let scope: string;
let npmName: string;
const generic = "hello world " + randomBytes(4).toString("hex") + "\n";

/** A ustar archive entry (header + data padded to 512 bytes). */
function tarEntry(name: string, data: Buffer) {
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
  return Buffer.concat([header, padded]);
}

function npmTarball(name: string, version: string) {
  const manifest = JSON.stringify({ name, version, main: "index.js" });
  return gzipSync(
    Buffer.concat([
      tarEntry("package/package.json", Buffer.from(manifest)),
      tarEntry("package/index.js", Buffer.from("module.exports = 1;\n")),
      Buffer.alloc(1024),
    ]),
  );
}

/** What `npm publish` sends for one version. */
function npmBody(name: string, version: string, tarball: Buffer) {
  const file = name + "-" + version + ".tgz";
  return JSON.stringify({
    _id: name,
    name,
    description: "Widgets for tests",
    "dist-tags": { latest: version },
    versions: {
      [version]: {
        name,
        version,
        main: "index.js",
        license: "MIT",
        description: "Widgets for tests",
        readme:
          "# Widget\n\nInstall <script>window.__pwned=1</script> **carefully**.",
        dist: {
          integrity:
            "sha512-" + createHash("sha512").update(tarball).digest("base64"),
          shasum: createHash("sha1").update(tarball).digest("hex"),
          tarball: "http://x/" + file,
        },
      },
    },
    _attachments: {
      [file]: {
        content_type: "application/octet-stream",
        data: tarball.toString("base64"),
        length: tarball.length,
      },
    },
  });
}

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  w = await workspace(browser, baseURL, "Packages");
  scope = w.group.full_path;
  npmName = "@" + scope + "/widget";
  token = await personalToken(w.page, "Packages e2e " + w.suffix, [
    "read_package",
    "write_package",
  ]);
});

test.afterAll(() => {
  expect(w.errors, "Uncaught page errors").toEqual([]);
});

test("publish a generic and an npm package with a token", async () => {
  const api = SERVER + "/api/v1/projects/" + String(w.project.id) + "/packages";
  for (const [version, file] of [
    ["1.0.0", "tool.txt"],
    ["1.0.0", "notes.txt"],
    ["1.1.0", "tool.txt"],
  ]) {
    const response = await confidential("Generic upload", () =>
      fetch(api + "/generic/tool/" + version + "/" + file, {
        method: "PUT",
        headers: { "PRIVATE-TOKEN": token },
        body: generic,
      }),
    );
    expect(response.status, "generic upload " + version + "/" + file).toBe(201);
  }
  const tarball = npmTarball(npmName, "1.0.0");
  const published = await confidential("npm publish", () =>
    fetch(api + "/npm/" + npmName.replace("/", "%2f"), {
      method: "PUT",
      headers: {
        Authorization: "Bearer " + token,
        "Content-Type": "application/json",
      },
      body: npmBody(npmName, "1.0.0", tarball),
    }),
  );
  expect(
    published.status,
    "npm publish: " + (published.ok ? "" : await published.text()),
  ).toBeLessThan(300);
  // A wrong token is refused.
  const refused = await fetch(api + "/generic/tool/9.9.9/x.txt", {
    method: "PUT",
    headers: { "PRIVATE-TOKEN": "bgp_invalid" },
    body: "x",
  });
  expect([401, 403, 404]).toContain(refused.status);
});

test("list, filter and open packages", async () => {
  const { page, base } = w;
  await page.goto(base);
  await page.getByRole("link", { name: "Package registry", exact: true }).first().click();
  await expect(page).toHaveURL(new RegExp(base + "/-/packages$"));
  const list = page.getByRole("list", { name: "Packages" });
  await expect(list.getByRole("link", { name: "tool" })).toHaveCount(2);
  await expect(list.getByRole("link", { name: npmName })).toBeVisible();
  await shoot(page, "packages-list");
  await page.getByLabel("Type").selectOption("npm");
  await expect(page).toHaveURL(/type=npm/);
  await expect(list.getByRole("link", { name: "tool" })).toHaveCount(0);
  await expect(list.getByRole("link", { name: npmName })).toBeVisible();
  await page.getByLabel("Type").selectOption("");
  await page.getByRole("searchbox", { name: "Name" }).fill("nothing-like-this");
  await page.getByRole("button", { name: "Filter" }).click();
  await expect(page.getByText("No packages match your filters")).toBeVisible();
  await page.getByRole("searchbox", { name: "Name" }).fill("tool");
  await page.getByRole("button", { name: "Filter" }).click();
  await expect(list.getByRole("link", { name: "tool" })).toHaveCount(2);
});

test("npm package page: README, files and snippets without secrets", async () => {
  const { page, base } = w;
  await page.goto(base + "/-/packages?type=npm");
  await page.getByRole("link", { name: npmName }).click();
  await expect(page.getByRole("heading", { name: npmName })).toBeVisible();
  await expect(page.getByText("Version 1.0.0")).toBeVisible();
  await expect(page.getByText("latest", { exact: true })).toBeVisible();
  const readme = page.getByRole("heading", { name: "Widget", exact: true });
  await expect(readme).toBeVisible();
  expect(await page.evaluate(() => "__pwned" in window)).toBe(false);
  const files = page.getByRole("table", { name: "Package files" });
  await expect(files.getByRole("link", { name: /widget-1\.0\.0\.tgz/ })).toBeVisible();
  const npmrc = page.getByRole("figure", { name: ".npmrc" });
  await expect(npmrc).toContainText("@" + scope + ":registry=");
  await expect(npmrc).toContainText(":_authToken=${BIGIT_TOKEN}");
  await expect(page.getByRole("figure", { name: "Install" })).toContainText(
    "npm install " + npmName + "@1.0.0",
  );
  const html = await page.content();
  expect(html.includes(token), "the token never appears on the page").toBe(false);
  await shoot(page, "package-npm");
});

test("generic package: download, versions, delete file and version", async () => {
  const { page, base } = w;
  await page.goto(base + "/-/packages?search=tool");
  await page
    .getByRole("listitem")
    .filter({ hasText: "1.0.0" })
    .getByRole("link", { name: "tool" })
    .click();
  await expect(page.getByText("Version 1.0.0")).toBeVisible();
  const files = page.getByRole("table", { name: "Package files" });
  const sha = createHash("sha256").update(generic).digest("hex");
  await expect(files.locator("code[title='" + sha + "']")).toHaveCount(2);
  const link = files.getByRole("link", { name: "tool.txt" });
  const download = await page.request.get((await link.getAttribute("href")) ?? "");
  expect(download.status()).toBe(200);
  expect(await download.text()).toBe(generic);
  const curl = page.getByRole("figure", { name: "Download (curl)" });
  await expect(curl).toContainText("PRIVATE-TOKEN: ${BIGIT_TOKEN}");
  await expect(
    page.getByRole("list", { name: "Other versions" }).getByRole("link", {
      name: "1.1.0",
    }),
  ).toBeVisible();
  await shoot(page, "package-generic");
  await page.getByRole("button", { name: "Delete file notes.txt" }).click();
  await page
    .getByRole("dialog", { name: "Delete file?" })
    .getByRole("button", { name: "Delete file" })
    .click();
  await expect(files.getByRole("link", { name: "notes.txt" })).toHaveCount(0);
  await page.getByRole("button", { name: "Delete version" }).click();
  const dialog = page.getByRole("dialog", { name: "Delete package version?" });
  const confirm = dialog.getByRole("button", { name: "Delete version" });
  await expect(confirm).toBeDisabled();
  await dialog.getByRole("textbox").fill("1.0.0");
  await confirm.click();
  await expect(page).toHaveURL(new RegExp(base + "/-/packages$"));
  await expect(
    page.getByRole("list", { name: "Packages" }).getByRole("link", { name: "tool" }),
  ).toHaveCount(1);
});

test("Settings > Packages and registries shows usage", async () => {
  const { page, base } = w;
  await page.goto(base + "/-/settings/registry");
  await expect(
    page.getByRole("heading", { name: "Packages and registries" }),
  ).toBeVisible();
  const block = page.getByRole("region", { name: "Package registry" });
  await block.getByRole("button", { name: "Expand" }).click();
  // Usage as text (and a meter when a quota is set).
  await expect(block.getByText(/Package storage:/)).toBeVisible();
  await shoot(page, "settings-registry");
});
