import { mkdirSync } from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { confidential } from "./account";
import { FakeAgentRunner } from "./fake-agent-runner";
import { mutate } from "./git-client";
import { lock } from "./lock";
import { workspace, type Workspace } from "./m5-m6";

type Schema = components["schemas"];

/**
 * The AI chat's site preview against the dev stack: a site on this machine
 * (reached by the server as host.docker.internal, allowlisted for the test)
 * that forbids framing, like most sites. It is used through the preview, an
 * element and an area are selected, and the agent gets the notes. The instance
 * AI settings and the allowlist are restored afterwards.
 *
 * Set AI_SHOTS=<directory> to save screenshots.
 */
test.describe.configure({ mode: "serial" });

const HOST = "host.docker.internal";
const runner = new FakeAgentRunner();
let release: (() => void) | undefined;
let w: Workspace;
let site: Server;
let address: string;
let settings: Schema["AiSettings"] | undefined;
let allowed: string[] | undefined;
const posted: { origin?: string; body: string }[] = [];
const shots = process.env.AI_SHOTS;

const html = (title: string, body: string) => `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>${title}</title>
<meta http-equiv="Content-Security-Policy" content="script-src 'self' 'unsafe-inline'">
<style>body{font:16px system-ui;margin:0}header{padding:24px;background:#eef}main{padding:24px}
.buy{padding:12px 24px;background:#c00;color:#fff;border:0}.cards{display:flex;gap:16px;margin:24px 0}
.card{border:1px solid #ccc;padding:24px;width:160px}.tall{height:1600px}</style></head>
<body><header><a href="${address}/pricing">Pricing</a> <a id="spa" href="#">App page</a></header>
<main>${body}</main><script>
document.getElementById("spa").addEventListener("click", (event) => {
  event.preventDefault(); history.pushState({}, "", "/app?tab=2"); document.title = "App";
});
document.querySelector("form")?.addEventListener("submit", async (event) => {
  event.preventDefault();
  const r = await fetch("${address}/api/order", { method: "POST", credentials: "omit", body: new URLSearchParams({ back: location.origin + "/thanks" }) });
  document.getElementById("answer").textContent = await r.text();
});
</script></body></html>`;

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(420000);
  // ai.spec.ts changes the instance AI settings too.
  release = await lock("ai-settings");
  w = await workspace(browser, baseURL, "Preview", true);
  site = createServer((request, response) => {
    let body = "";
    request.on("data", (chunk: Buffer) => (body += chunk.toString()));
    request.on("end", () => {
      if (request.url === "/api/order") {
        posted.push({ origin: request.headers.origin, body });
        response.setHeader("Content-Type", "text/plain");
        response.end("Ordered");
        return;
      }
      response.setHeader("Content-Type", "text/html; charset=utf-8");
      response.setHeader("X-Frame-Options", "DENY");
      response.setHeader("Content-Security-Policy", "frame-ancestors 'none'");
      response.end(
        request.url?.startsWith("/pricing")
          ? html(
              "Prices",
              `<h1>Prices</h1><div class="cards"><div class="card">Basic</div><div class="card">Plus</div></div>
<form><button class="buy">Buy now</button></form><p id="answer"></p><div class="tall"></div>`,
            )
          : html("Shop", "<h1>Welcome</h1>"),
      );
    });
  });
  await new Promise<void>((resolve) => site.listen(0, "0.0.0.0", resolve));
  address = `http://${HOST}:${String((site.address() as AddressInfo).port)}`;

  await confidential("Sudo", () =>
    mutate(w.page, "/auth/sudo", { password: w.owner.password }, "POST", 204),
  );
  const read = async <T>(path: string) =>
    (await (await w.page.request.get("/api/v1" + path)).json()) as T;
  settings = await read<Schema["AiSettings"]>("/admin/ai/settings");
  allowed = (
    await read<Schema["OutboundRequests"]>("/admin/settings/outbound_requests")
  ).outbound_local_requests_allowlist;
  await mutate(
    w.page,
    "/admin/ai/settings",
    { ...settings, enabled: true, paused: false, runner_tag: runner.tag },
    "PUT",
  );
  await mutate(
    w.page,
    "/admin/settings/outbound_requests",
    { outbound_local_requests_allowlist: [...allowed, HOST] },
    "PUT",
  );
  const registration = await confidential("Registration token", () =>
    mutate<Schema["RegistrationToken"]>(
      w.page,
      w.api + "/runners/reset_registration_token",
      {},
      "POST",
      201,
    ),
  );
  await runner.register(registration.token);
});

test.afterAll(async () => {
  if (settings) await mutate(w.page, "/admin/ai/settings", settings, "PUT");
  release?.();
  if (allowed)
    await mutate(
      w.page,
      "/admin/settings/outbound_requests",
      { outbound_local_requests_allowlist: allowed },
      "PUT",
    );
  await runner.unregister().catch(() => undefined);
  await new Promise((resolve) => site.close(resolve));
  expect(w.errors, "uncaught page errors").toEqual([]);
  await w.page.context().close();
});

/** No WCAG A or AA violation in BGit's own page (the site is not ours). */
async function accessible() {
  const { violations } = await new AxeBuilder({ page: w.page })
    .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"])
    .exclude("iframe")
    .analyze();
  expect(
    violations.map((v) => v.id + ": " + v.nodes.map((n) => n.html).join(" ")),
  ).toEqual([]);
}

async function shoot(name: string) {
  if (!shots) return;
  mkdirSync(shots, { recursive: true });
  await w.page.screenshot({ path: join(shots, name + ".png") });
}

test("The project's settings take its site", async () => {
  const { page, base } = w;
  await page.goto(base + "/-/settings/ai");
  const form = page.getByRole("form", { name: "AI settings" });
  await form.getByLabel("Enable AI assist in this project").check();
  await form.getByLabel("Site address").fill("https://localhost/");
  await form.getByRole("button", { name: "Save changes" }).click();
  await expect(form.getByRole("alert")).toContainText("can’t show this site");
  await form.getByLabel("Site address").fill(address + "/");
  await form.getByRole("button", { name: "Save changes" }).click();
  await expect(page.getByText("AI settings saved.")).toBeVisible();
});

test("The site is used, pointed at, and changed by the AI", async () => {
  test.setTimeout(120000);
  const { page, base } = w;
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.goto(base + "/-/ai/chat");
  await page.getByRole("button", { name: "Site preview" }).click();
  const frame = page.frameLocator('iframe[title^="Preview of"]');
  await expect(frame.getByRole("heading", { name: "Welcome" })).toBeVisible();
  const where = page.getByRole("textbox", { name: "Page of the site" });
  await expect(where).toHaveValue("/");

  // Browsing: links stay in the preview, forms and requests reach the site
  // under its own name, and pages that change by script are followed.
  await frame.getByRole("link", { name: "App page" }).click();
  await expect(where).toHaveValue("/app?tab=2");
  await frame.getByRole("link", { name: "Pricing" }).click();
  await expect(where).toHaveValue("/pricing");
  await frame.getByRole("button", { name: "Buy now" }).click();
  await expect(frame.getByText("Ordered")).toBeVisible();
  expect(posted).toEqual([
    {
      origin: address,
      body: "back=" + encodeURIComponent(address + "/thanks"),
    },
  ]);

  // An element: the click selects it and does not press it.
  await page.getByRole("button", { name: "Select element" }).click();
  // The mode reaches the page as a message: its overlay then covers everything.
  await expect
    .poll(() =>
      frame
        .locator("body")
        .evaluate(
          () =>
            document.elementFromPoint(200, 200)?.parentElement ===
            document.documentElement,
        ),
    )
    .toBe(true);
  await frame.getByRole("button", { name: "Buy now" }).click({ force: true });
  const first = page.getByRole("form", { name: "Note 1" });
  await expect(first).toContainText('button.buy "Buy now"');
  await expect(first.getByLabel("What should change?")).toBeFocused();
  await shoot("preview-note");
  expect(posted).toHaveLength(1);
  await page.keyboard.type("Make it green");
  await page.keyboard.press("Enter");

  // An area with two cards.
  await page.getByRole("button", { name: "Select area" }).click();
  // The mode reaches the page as a message, later than a scripted drag starts.
  await page.waitForTimeout(300);
  const box = await frame.locator(".cards").boundingBox();
  if (!box) throw new Error("The cards are not shown");
  await page.mouse.move(box.x - 4, box.y - 4);
  await page.mouse.down();
  await page.mouse.move(box.x + 100, box.y + 60);
  await page.mouse.move(box.x + box.width / 2, box.y + box.height + 4);
  await page.mouse.up();
  const second = page.getByRole("form", { name: "Note 2" });
  await second.getByLabel("What should change?").fill("More space here");
  await second.getByRole("button", { name: "Add note" }).click();
  const notes = page.getByRole("list", { name: "Notes on the site" });
  await expect(notes.getByRole("listitem")).toHaveCount(2);
  await shoot("preview-notes");
  await accessible();
  await page.keyboard.press("Escape");

  await page
    .getByRole("button", { name: "After the change: Commit only" })
    .click();
  await page.getByRole("menuitemradio", { name: /^Commit and deploy/ }).click();
  await page
    .getByRole("textbox", { name: "Message to the AI" })
    .fill("Polish this page");
  // The preview is not loaded again when the chat gets its address.
  await frame.locator("body").evaluate((body) => (body.dataset.kept = "yes"));
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page).toHaveURL(/\/-\/ai\/chat\/\d+$/);
  await expect(notes.getByText("Make it green")).toBeVisible();
  await expect(frame.locator("body[data-kept=yes]")).toBeAttached();

  const job = await runner.take();
  const { prompt } = job.agent;
  expect(prompt).toContain("1. Make it green\n2. More space here\n");
  expect(prompt).toContain("page: /pricing\n");
  expect(prompt).toContain("visible text: Buy now\n");
  expect(prompt).toContain('div.card "Basic"');
  await shoot("preview-working");

  // A second message waits for the first.
  await page
    .getByRole("textbox", { name: "Message to the AI" })
    .fill("Then the footer");
  await page.keyboard.press("Enter");
  await expect(page.getByText(/Sent when the AI finishes/)).toBeVisible();
  await runner.result(job, { reply: "It is green now." });
  await runner.finish(job, "success");
  await expect(page.getByText("It is green now.")).toBeVisible({
    timeout: 20000,
  });
  // Typing in the chat never holds back what is new in it.
  await expect(page.getByText("This page changed on the server")).toHaveCount(
    0,
  );
  const next = await runner.take();
  expect(next.agent.prompt).toContain("Then the footer");
  await runner.finish(next, "failed");
});

test("It fits a phone, with the site one tap away", async () => {
  const { page } = w;
  await page.setViewportSize({ width: 375, height: 760 });
  // A phone of its own: no screen size was chosen there yet.
  await page.evaluate(() => {
    localStorage.removeItem("bgit.ai-preview.device");
  });
  await page.reload();
  const show = page.getByRole("group", { name: "Show" });
  await show.getByRole("button", { name: "Site" }).click();
  const frame = page.frameLocator('iframe[title^="Preview of"]');
  await expect(frame.getByRole("heading").first()).toBeVisible();
  await shoot("preview-phone-site");
  await show.getByRole("button", { name: /^Chat/ }).click();
  await expect(
    page.getByRole("textbox", { name: "Message to the AI" }),
  ).toBeInViewport({ ratio: 1 });
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(375);
  await shoot("preview-phone-chat");
  await accessible();
  await page.getByRole("button", { name: "Chats", exact: true }).click();
  await expect(
    page.getByRole("searchbox", { name: "Search chats" }),
  ).toBeVisible();
  await accessible();
});
