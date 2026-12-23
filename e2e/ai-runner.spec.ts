import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { confidential, type Account } from "./account";
import { eventually } from "./fake-runner";
import { mutate, origin } from "./git-client";
import { pool, signedIn } from "./pool";

type Schema = components["schemas"];

/**
 * AI chat with the real `bigit-runner` and Docker sandbox (the fake agent
 * stands in for the CLI, no provider is contacted): the message and its file
 * reach the sandbox, and the change ends up as a commit on the default branch.
 * The scripted runner of ai.spec.ts cannot show that, because it reports the
 * push itself.
 *
 *   cargo build -p bigit-runner
 *   docker build -f deploy/docker/runner.Dockerfile --target helper -t bigit-runner-helper:test .
 *   BIGIT_E2E_AGENT_RUNNER=<path to bigit-runner> playwright test ai-runner.spec.ts
 */
const binary = process.env.BIGIT_E2E_AGENT_RUNNER;
const helper = process.env.BIGIT_E2E_HELPER_IMAGE ?? "bigit-runner-helper:test";
test.skip(!binary, "Set BIGIT_E2E_AGENT_RUNNER to a bigit-runner binary");

let owner: Account;
let page: Page;
let original: Schema["AiSettings"] | undefined;
let dir: string;
let config: string;
let runner: ChildProcess | undefined;
const tag = "real-" + randomBytes(4).toString("hex");

async function get<T>(endpoint: string): Promise<T> {
  const response = await page.request.get("/api/v1" + endpoint);
  expect(response.status(), "GET " + endpoint).toBe(200);
  return response.json();
}
const cli = (args: string[]) => {
  const done = spawnSync(binary ?? "", ["--config", config, ...args], {
    encoding: "utf8",
    timeout: 60_000,
  });
  if (done.status !== 0) throw new Error("bigit-runner " + args[0] + " failed");
};

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120_000);
  if (baseURL !== origin) throw new Error("Needs the local Compose stack");
  [owner] = pool();
  page = await signedIn(browser, baseURL, owner, "light", true);
  await confidential("Sudo", () =>
    mutate(page, "/auth/sudo", { password: owner.password }, "POST", 204),
  );
  original = await get<Schema["AiSettings"]>("/admin/ai/settings");
  await mutate(
    page,
    "/admin/ai/settings",
    { ...original, enabled: true, paused: false, runner_tag: tag },
    "PUT",
  );
});

test.afterAll(async () => {
  runner?.kill();
  if (original)
    await mutate(page, "/admin/ai/settings", original, "PUT").catch(
      () => undefined,
    );
  if (config) cli(["unregister", "--name", "e2e-agent"]);
  if (dir) rmSync(dir, { recursive: true, force: true });
  await page?.context().close();
});

test("a chat message becomes a commit through the real runner", async () => {
  test.setTimeout(180_000);
  const suffix = randomBytes(5).toString("hex");
  const group = await mutate<Schema["Group"]>(page, "/groups", {
    name: "Real " + suffix,
    path: "real-" + suffix,
  });
  const project = await mutate<Schema["Project"]>(page, "/projects", {
    name: "Shop",
    path: "shop",
    visibility: "private",
    namespace_id: group.namespace_id,
    initialize_with_readme: true,
  });
  const api = "/projects/" + String(project.id);
  await mutate(page, api + "/ai/settings", { enabled: true }, "PUT");
  const registration = await confidential("Registration token", () =>
    mutate<Schema["RegistrationToken"]>(
      page,
      api + "/runners/reset_registration_token",
      {},
      "POST",
      201,
    ),
  );
  dir = mkdtempSync(join(tmpdir(), "bigit-agent-"));
  config = join(dir, "config.toml");
  const token = join(dir, "registration");
  writeFileSync(token, registration.token, { mode: 0o600 });
  // The runner wants a credential file to exist; the fake agent never uses it.
  const key = join(dir, "key");
  writeFileSync(key, "sk-ant-api03-E2E-NOT-A-REAL-KEY-0000", { mode: 0o600 });
  cli([
    "register",
    ...["--url", "http://127.0.0.1:8080", "--registration-token-file", token],
    ...["--executor", "agent", "--name", "e2e-agent", "--tags", tag],
    ...["--helper-image", helper, "--anthropic-api-key-file", key],
    ...["--helper-server-url", "http://host.docker.internal:8080"],
    ...["--extra-hosts", "host.docker.internal:host-gateway"],
  ]);
  writeFileSync(
    config,
    readFileSync(config, "utf8").replace(
      "fake_agent = false",
      "fake_agent = true",
    ),
  );
  runner = spawn(binary ?? "", ["--config", config, "run"], {
    stdio: "ignore",
  });

  const before = await get<Schema["Commit"][]>(
    api + "/repository/commits?ref=main&per_page=1",
  );
  await page.goto("/" + project.full_path + "/-/ai/chat");
  await page.getByLabel("Files to attach").setInputFiles({
    name: "brief.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("Make it nice.\n"),
  });
  const box = page.getByRole("textbox", { name: "Message to the AI" });
  await box.fill("Improve the shop");
  await expect(page.getByRole("button", { name: "Send" })).toBeEnabled();
  await box.press("Enter");
  await expect(page.getByText("Committed to main")).toBeVisible({
    timeout: 120_000,
  });
  const [head] = await eventually(
    () =>
      get<Schema["Commit"][]>(api + "/repository/commits?ref=main&per_page=1"),
    (list) => list[0]?.id !== before[0].id,
  );
  expect(head.message).toContain("AI-Chat: ");
  expect(head.author_name).not.toBe("bigit-bot");
  const [chat] = await get<Schema["AiChat"][]>(api + "/ai/chats");
  const detail = await get<Schema["AiChatDetail"]>(
    api + "/ai/chats/" + String(chat.id),
  );
  expect(detail.turns[0].commit_sha).toBe(head.id);
  const log = await page.request.get(
    "/api/v1" + api + "/ai/tasks/" + String(detail.turns[0].task.id) + "/log",
  );
  expect(await log.text()).toContain("Added 1 attached files");
});
