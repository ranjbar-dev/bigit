import { createHmac, randomBytes, timingSafeEqual } from "node:crypto";
import { createServer, type IncomingHttpHeaders, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { expect, test } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { confidential, reauthenticate } from "./account";
import { mutate } from "./git-client";
import { shoot, until, workspace, type Workspace } from "./m5-m6";

type Schema = components["schemas"];

/**
 * M6 webhooks against the dev stack. A receiver on the host is reached by the
 * server container as host.docker.internal, which is local and plain http, so
 * the test first allowlists it in Admin > Settings > Outbound requests (sudo).
 * The receiver checks both signatures with the hook's secret; the UI shows the
 * delivery log and redelivery. A destination reached only through the
 * allowlist is an internal service (docs/API.md, "Webhooks"): its response
 * body is never stored and only its content type, length and date headers
 * are, so the hostile reply never reaches the page. The allowlist is restored
 * afterwards. One pooled account, no invitations.
 */
test.describe.configure({ mode: "serial" });

type Received = { headers: IncomingHttpHeaders; body: string };
const HOST = "host.docker.internal";
const SECRET = "hook-" + randomBytes(12).toString("hex");
// A hostile response: the body is not stored for an internal receiver, and the
// one hostile header that is kept (the content type) must show as text.
const REPLY = '<img src=x onerror="window.__pwned=1"><b>received</b>';
const CONTENT_TYPE = 'text/html; x="<img src=x onerror=window.__pwned=1>"';
const PRIVATE_HEADER = "internal-" + randomBytes(6).toString("hex");
const received: Received[] = [];
let receiver: Server;
let port: number;
let w: Workspace;
let previous: string[] | undefined;
let hookUrl: string;

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  w = await workspace(browser, baseURL, "Hooks", true);
  receiver = createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on("data", (chunk: Buffer) => chunks.push(chunk));
    req.on("end", () => {
      received.push({
        headers: req.headers,
        body: Buffer.concat(chunks).toString("utf8"),
      });
      res.writeHead(200, {
        "Content-Type": CONTENT_TYPE,
        "X-Internal-Detail": PRIVATE_HEADER,
      });
      res.end(REPLY);
    });
  });
  await new Promise<void>((resolve) => receiver.listen(0, "0.0.0.0", resolve));
  port = (receiver.address() as AddressInfo).port;
  hookUrl = "http://" + HOST + ":" + String(port) + "/hook";
});

test.afterAll(async () => {
  // Remove only this spec's own entry: other specs running at the same time
  // may have added theirs since the list was read.
  if (previous !== undefined && !previous.includes(HOST)) {
    const current = (
      (await (
        await w.page.request.get("/api/v1/admin/settings/outbound_requests")
      ).json()) as Schema["OutboundRequests"]
    ).outbound_local_requests_allowlist;
    await mutate(
      w.page,
      "/admin/settings/outbound_requests",
      { outbound_local_requests_allowlist: current.filter((e) => e !== HOST) },
      "PUT",
    );
  }
  await new Promise((resolve) => receiver.close(resolve));
  expect(w.errors, "Uncaught page errors").toEqual([]);
});

function verify(delivery: Received) {
  const v1 = String(delivery.headers["x-bigit-signature"]);
  const expected1 =
    "sha256=" +
    createHmac("sha256", SECRET).update(delivery.body).digest("hex");
  expect(
    v1.length === expected1.length &&
      timingSafeEqual(Buffer.from(v1), Buffer.from(expected1)),
    "X-BiGit-Signature matches HMAC-SHA256(secret, body)",
  ).toBe(true);
  const v2 = String(delivery.headers["x-bigit-signature-v2"]);
  const match = /^t=(\d+),sha256=([0-9a-f]{64})$/.exec(v2);
  expect(match, "X-BiGit-Signature-V2 format").not.toBeNull();
  const [, timestamp, mac] = match ?? [];
  expect(timestamp).toBe(String(delivery.headers["x-bigit-timestamp"]));
  const uuid = String(delivery.headers["x-bigit-delivery"]);
  const expected2 = createHmac("sha256", SECRET)
    .update(timestamp + "." + uuid + "." + delivery.body)
    .digest("hex");
  expect(mac).toBe(expected2);
  expect(Math.abs(Date.now() / 1000 - Number(timestamp))).toBeLessThan(600);
}

test("allowlist the receiver in Admin > Outbound requests", async () => {
  const { page, owner } = w;
  await page.goto("/-/admin/settings/network");
  await expect(
    page.getByRole("heading", { name: "Outbound requests" }),
  ).toBeVisible();
  await reauthenticate(page, "Sudo", owner.password, "Continue");
  const list = page.getByRole("textbox", { name: /^Allowlist/ });
  await expect(list).toBeVisible();
  previous = (
    (await (
      await page.request.get("/api/v1/admin/settings/outbound_requests")
    ).json()) as Schema["OutboundRequests"]
  ).outbound_local_requests_allowlist;
  // Client-side validation runs before anything is sent.
  await list.fill([...previous, "http://bad"].join("\n"));
  await page.getByRole("button", { name: "Save changes" }).click();
  await expect(page.getByText(/“http:\/\/bad” is not a host/)).toBeVisible();
  await list.fill([...previous.filter((e) => e !== HOST), HOST].join("\n"));
  await page.getByRole("button", { name: "Save changes" }).click();
  await expect(
    page.getByText("Outbound requests settings saved."),
  ).toBeVisible();
  await shoot(page, "admin-outbound");
});

test("create a webhook with a write-only secret", async () => {
  const { page, base } = w;
  await page.goto(base + "/-/settings/webhooks");
  await expect(page.getByText("No webhooks enabled")).toBeVisible();
  await expect(
    page.getByRole("heading", { name: "Verifying signatures" }),
  ).toBeVisible();
  await shoot(page, "webhooks-empty");
  await page.getByRole("button", { name: "Add new webhook" }).click();
  const form = page.getByRole("form", { name: "Add new webhook" });
  const url = form.getByRole("textbox", { name: /^URL/ });
  await url.fill("ftp://" + HOST);
  await form.getByRole("button", { name: "Add webhook" }).click();
  await expect(form.getByText(/Use an https:\/\/ URL/)).toBeVisible();
  await expect(form.getByText(/8 to 256 characters/)).toBeVisible();
  await url.fill(hookUrl);
  await expect(form.getByText(/plain http/)).toBeVisible();
  await confidential("Webhook secret", () =>
    form.getByLabel("Secret token").fill(SECRET),
  );
  await form.getByRole("checkbox", { name: /^Issue events/ }).check();
  await form.getByRole("button", { name: "Add webhook" }).click();
  await expect(page.getByText("Webhook created.")).toBeVisible();
  const hooks = page.getByRole("list", { name: "Webhooks" });
  await expect(
    hooks.getByRole("link", { name: hookUrl, exact: true }),
  ).toBeVisible();
  await expect(hooks.getByText("Executable")).toBeVisible();
  await expect(hooks.getByRole("list", { name: "Events" })).toContainText(
    "Issue events",
  );
  await shoot(page, "webhooks-list");
  await page.getByRole("link", { name: "Edit webhook " + hookUrl }).click();
  await expect(
    page.getByRole("heading", { name: "Edit webhook" }),
  ).toBeVisible();
  await expect(page.getByLabel("Secret token hidden")).toHaveText("•••••");
  await expect(page.locator('input[type="password"]')).toHaveCount(0);
  await page.getByRole("button", { name: "Replace secret token" }).click();
  await expect(page.locator('input[type="password"]')).toHaveValue("");
  await page.getByRole("button", { name: "Keep current token" }).click();
});

test("test delivery: signed, logged, inert and redeliverable", async () => {
  test.setTimeout(150000);
  const { page } = w;
  await page.getByRole("button", { name: "Test webhook " + hookUrl }).click();
  await page
    .getByRole("menuitem", { name: "Push events", exact: true })
    .click();
  await expect(page.getByText(/Test delivery queued: Push Hook/)).toBeVisible();
  const log = page.getByRole("table", { name: "Recent deliveries" });
  await expect(log.getByText("Push Hook")).toBeVisible();
  await expect(log.getByText(/Succeeded|Failed/).first()).toBeVisible({
    timeout: 60000,
  });
  // The gate: the delivery reaches the receiver, which verifies its signatures.
  expect(received.length, "the receiver got the delivery").toBeGreaterThan(0);
  const first = received[0];
  expect(first.headers["x-bigit-event"]).toBe("Push Hook");
  expect(first.headers["x-bigit-webhook-id"]).toBeTruthy();
  verify(first);
  await expect(log.getByText("Succeeded").first()).toBeVisible();
  await shoot(page, "webhook-edit");
  await log
    .getByRole("link", { name: /View details/ })
    .first()
    .click();
  await expect(page.getByRole("heading", { name: "Push Hook" })).toBeVisible();
  const headers = page.getByLabel("Request headers");
  await expect(headers).toContainText(/x-bigit-event\s*Push Hook/i);
  // The stored signatures are redacted.
  await expect(headers).toContainText(/x-bigit-signature\s*\[REDACTED\]/i);
  await expect(page.getByLabel("Request body")).toContainText('"object_kind"');
  // An internal receiver: the status is logged, its body is not stored, and
  // of its headers only the content type, length and date are kept.
  const main = page.getByRole("main");
  await expect(
    main
      .locator("dt", { hasText: /^Response code$/ })
      .locator("xpath=following-sibling::dd"),
  ).toHaveText("200");
  const response = page.getByLabel("Response headers");
  await expect(response).toContainText(/content-type/i);
  // The receiver's hostile content type is text, not markup.
  await expect(response).toContainText(CONTENT_TYPE);
  await expect(response).not.toContainText(/x-internal-detail/i);
  await expect(main).not.toContainText(PRIVATE_HEADER);
  await expect(page.getByLabel("Response body")).toHaveCount(0);
  // The reply is neither text nor markup anywhere on the page.
  await expect(main).not.toContainText("<b>received</b>");
  await expect(main).not.toContainText('onerror="window');
  expect(await page.content()).not.toContain("received</b>");
  expect(await page.locator("img[src='x']").count()).toBe(0);
  expect(await page.evaluate(() => "__pwned" in window)).toBe(false);
  // The page says why there is no body (needs the web image with ResponseBody).
  await expect(
    main.getByText(
      /^Not stored\. BiGit doesn’t keep the response body of an internal destination/,
    ),
  ).toBeVisible();
  await shoot(page, "webhook-delivery");
  await page.getByRole("button", { name: "Redeliver" }).click();
  await expect(page.getByText("Redelivery queued.")).toBeVisible();
  await until(
    () => Promise.resolve(received.length),
    (count) => count >= 2,
    "the redelivery reaches the receiver",
  );
  const again = received[1];
  verify(again);
  expect(again.headers["x-bigit-delivery"]).toBe(
    first.headers["x-bigit-delivery"],
  );
  await expect(page.getByText("Redelivery").first()).toBeVisible();
});

test("delete the webhook with confirmation", async () => {
  const { page, base } = w;
  await page.goto(base + "/-/settings/webhooks");
  await page.getByRole("button", { name: "Delete webhook " + hookUrl }).click();
  const dialog = page.getByRole("dialog", { name: "Delete webhook?" });
  await dialog.getByRole("button", { name: "Delete webhook" }).click();
  await expect(page.getByText("Webhook deleted.")).toBeVisible();
  await expect(page.getByText("No webhooks enabled")).toBeVisible();
});
