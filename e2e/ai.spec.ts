import { randomBytes } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { confidential, reauthenticate, type Account } from "./account";
import { FakeAgentRunner, type AgentJob } from "./fake-agent-runner";
import { eventually } from "./fake-runner";
import { gitClient, mutate, origin } from "./git-client";
import { lock } from "./lock";
import { pool, signedIn } from "./pool";
import { sidebarLink } from "./sidebar";

type Schema = components["schemas"];

/**
 * M8 AI assist UI against the dev stack, with a scripted agent runner
 * (fake-agent-runner.ts) standing in for the Claude Code / Codex CLIs: Admin
 * and project AI settings, AI review with a live task log and bot comments,
 * Generate description, `@bigit-bot implement` opening a bot draft merge
 * request from its `ai/` branch, cancel and retry, and what a Reporter sees.
 *
 * The instance AI settings are changed (enabled, not paused, Claude backend,
 * a runner tag only this spec's runner has, so no other runner takes the
 * jobs) and restored afterwards. Two pooled accounts, no invitations.
 *
 * Set AI_SHOTS=<directory> to save light/dark screenshots at 375 and 1280 px.
 */
test.describe.configure({ mode: "serial" });

let owner: Account;
let reader: Account;
let page: Page;
let readerPage: Page;
let project: Schema["Project"];
let base: string;
let api: string;
let root: string;
let git: ReturnType<typeof gitClient>;
let mr: Schema["MergeRequest"];
let original: Schema["AiSettings"] | undefined;
const runner = new FakeAgentRunner();
let release: (() => void) | undefined;
const errors: string[] = [];
const shots = process.env.AI_SHOTS;

async function get<T>(p: Page, endpoint: string): Promise<T> {
  const response = await p.request.get("/api/v1" + endpoint);
  expect(response.status(), "GET " + endpoint).toBe(200);
  return response.json();
}

async function sudo(p: Page, person: Account) {
  await confidential("Sudo", () =>
    mutate(p, "/auth/sudo", { password: person.password }, "POST", 204),
  );
}

async function shoot(name: string, p = page) {
  const size = p.viewportSize() ?? { width: 1280, height: 720 };
  if (!shots) {
    await p.setViewportSize({ width: 375, height: 800 });
    await expect
      .poll(() => p.evaluate(() => document.documentElement.scrollWidth), {
        message: name + " fits 375 px",
      })
      .toBeLessThanOrEqual(375);
    await p.setViewportSize(size);
    return;
  }
  mkdirSync(shots, { recursive: true });
  for (const scheme of ["light", "dark"] as const) {
    await p.emulateMedia({ colorScheme: scheme });
    await p.evaluate((dark) => {
      document.documentElement.classList.toggle("dark", dark);
    }, scheme === "dark");
    for (const width of [1280, 375]) {
      await p.setViewportSize({ width, height: 900 });
      await p.waitForTimeout(200);
      expect(
        await p.evaluate(() => document.documentElement.scrollWidth),
        name + " fits " + String(width) + " px",
      ).toBeLessThanOrEqual(width);
      await p.screenshot({
        path: join(shots, name + "-" + scheme + "-" + String(width) + ".png"),
        fullPage: true,
      });
    }
  }
  await p.setViewportSize(size);
  await p.emulateMedia({ colorScheme: "light" });
  await p.evaluate(() => {
    document.documentElement.classList.remove("dark");
  });
}

function commit(cwd: string, message: string, name: string) {
  git(cwd, ["add", "-A"]);
  git(cwd, [
    "-c",
    "user.name=" + name,
    "-c",
    "user.email=" + name + "@example.test",
    "commit",
    "-m",
    message,
  ]);
  return git(cwd, ["rev-parse", "HEAD"]);
}

async function task(id: number) {
  return get<Schema["AiTask"]>(page, api + "/ai/tasks/" + String(id));
}

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(420000);
  if (baseURL !== origin) throw new Error("AI UI tests need local Compose");
  // ai-preview.spec.ts changes the instance AI settings too.
  release = await lock("ai-settings");
  [owner, reader] = pool();
  page = await signedIn(browser, baseURL, owner, "light", true);
  page.on("pageerror", (error) =>
    errors.push(page.url() + " " + error.message),
  );
  readerPage = await signedIn(browser, baseURL, reader, "light");
  await sudo(page, owner);
  original = await get<Schema["AiSettings"]>(page, "/admin/ai/settings");
  const suffix = randomBytes(5).toString("hex");
  const group = await mutate<Schema["Group"]>(page, "/groups", {
    name: "Assist " + suffix,
    path: "assist-" + suffix,
  } satisfies Schema["CreateGroup"]);
  project = await mutate<Schema["Project"]>(page, "/projects", {
    name: "Helper",
    path: "helper",
    visibility: "private",
    namespace_id: group.namespace_id,
    initialize_with_readme: true,
  } satisfies Schema["CreateProject"]);
  base = "/" + project.full_path;
  api = "/projects/" + String(project.id);
  const me = await get<Schema["User"]>(readerPage, "/user");
  await mutate(page, api + "/members", {
    user_id: me.id,
    access_level: 20,
  } satisfies Schema["AddMember"]);
  const registration = await confidential("Registration token", () =>
    mutate<Schema["RegistrationToken"]>(
      page,
      api + "/runners/reset_registration_token",
      {},
      "POST",
      201,
    ),
  );
  await confidential("Agent runner registration", () =>
    runner.register(registration.token),
  );
  const issued = await mutate<Schema["IssuedToken"]>(page, "/user/tokens", {
    name: "AI UI pushes " + suffix,
    scopes: ["read_repository", "write_repository"],
    expires_at: new Date(Date.now() + 3600000).toISOString(),
  } satisfies Schema["CreateToken"]);
  root = mkdtempSync(join(tmpdir(), "bigit-ai-"));
  mkdirSync(join(root, "bot"));
  git = gitClient(root, owner.username, issued.token);
  git("", [
    "clone",
    "https://localhost:8443/" + project.full_path + ".git",
    "https",
  ]);
  git("https", ["checkout", "-b", "feature"]);
  writeFileSync(
    join(root, "https", "notes.txt"),
    "first line\nsecond line\nthird line\n",
  );
  commit("https", "Add notes", owner.username);
  git("https", ["push", "origin", "HEAD:refs/heads/feature"]);
  mr = await mutate<Schema["MergeRequest"]>(page, api + "/merge_requests", {
    source_branch: "feature",
    target_branch: "main",
    title: "Add notes",
    description: "",
  } satisfies Schema["CreateMergeRequest"]);
});

test.afterAll(async () => {
  if (original && page) {
    // Instance-wide: put back exactly what was there.
    await sudo(page, owner);
    await mutate(page, "/admin/ai/settings", original, "PUT");
    expect(await get<Schema["AiSettings"]>(page, "/admin/ai/settings")).toEqual(
      original,
    );
  }
  release?.();
  await runner.unregister().catch(() => undefined);
  if (root) rmSync(root, { recursive: true, force: true });
  await page?.context().close();
  await readerPage?.context().close();
});

test.afterEach(() => {
  expect(errors, "uncaught page errors").toEqual([]);
});

test("Admin and project settings turn AI assist on", async () => {
  await page.goto(base + "/-/merge_requests/" + String(mr.iid));
  await expect(page.getByRole("heading", { name: "Add notes" })).toBeVisible();
  // Off for the project: no AI actions at all.
  await expect(
    page.getByRole("button", { name: "AI review", exact: true }),
  ).toHaveCount(0);

  await page.goto("/-/admin/ai");
  await reauthenticate(page, "Admin sudo", owner.password, "Continue");
  const form = page.getByRole("form", { name: "Instance AI settings" });
  await expect(form).toBeVisible();
  await form.getByLabel("Enable AI assist on this instance").check();
  await form.getByLabel("Pause all new AI tasks").uncheck();
  // Claude Code is the only agent: nothing to choose.
  await expect(form.getByText("Codex")).toHaveCount(0);
  await form.getByLabel("Agent runner tag").fill(runner.tag);
  const save = form.getByRole("button", { name: "Save changes" });
  if (await save.isEnabled()) {
    await save.click();
    await expect(page.getByText("AI settings saved.")).toBeVisible();
  }
  const runners = page.getByRole("region", { name: "Agent runners and usage" });
  await expect(runners).toContainText(runner.tag);
  await shoot("admin-ai");

  await page.goto(base + "/-/settings/ai");
  const settings = page.getByRole("form", { name: "AI settings" });
  await settings.getByLabel("Enable AI assist in this project").check();
  await settings.getByRole("button", { name: "Save changes" }).click();
  await expect(page.getByText("AI settings saved.")).toBeVisible();
  await shoot("project-ai-settings");
  // The sidebar now offers the project's AI tasks.
  await page.reload();
  // In the Build section, closed while a settings page is open.
  await expect(await sidebarLink(page, "AI tasks")).toBeVisible();
});

test("AI review: the task streams its log and the bot comments with an AI chip", async () => {
  await page.goto(base + "/-/merge_requests/" + String(mr.iid));
  const assist = page.getByRole("region", { name: "AI assist" });
  await assist.getByRole("button", { name: "AI review", exact: true }).click();
  await expect(
    assist.getByText("Merge request review waiting for an agent runner"),
  ).toBeVisible();
  const job = await runner.take();
  expect(job.agent.kind).toBe("mr_review");
  await assist.getByRole("link", { name: /Follow the log/ }).click();
  await expect(page).toHaveURL(
    new RegExp("/-/ai/tasks/" + String(job.agent.task_id) + "$"),
  );
  await expect(
    page.getByRole("heading", { name: /Merge request review/ }),
  ).toBeVisible();
  await runner.trace(job, "Cloning the repository\nReviewing 1 changed file\n");
  // The log updates live, without a reload.
  await expect(page.getByText("Reviewing 1 changed file")).toBeVisible();
  await expect(
    page.getByText("Running", { exact: true }).first(),
  ).toBeVisible();
  await shoot("ai-task-running");
  await runner.result(job, {
    summary: "The notes file reads well. One suggestion below.",
    comments: [
      {
        path: "notes.txt",
        line: 2,
        side: "new",
        body: "Consider a more descriptive second line.",
        severity: "minor",
      },
    ],
  });
  await runner.finish(job, "success");
  await expect(
    page.getByText("Succeeded", { exact: true }).first(),
  ).toBeVisible({
    timeout: 20000,
  });
  const result = page.getByText(
    "The notes file reads well. One suggestion below.",
  );
  await expect(result).toBeVisible();
  await shoot("ai-task-succeeded");

  await page.goto(base + "/-/merge_requests/" + String(mr.iid));
  const summary = page
    .getByRole("article")
    .filter({ hasText: "The notes file reads well." })
    .first();
  await expect(summary).toBeVisible();
  await expect(summary).toContainText("@bigit-bot");
  await expect(
    summary.getByTitle(/^Written by the AI assistant/),
  ).toBeVisible();
  await page.goto(base + "/-/merge_requests/" + String(mr.iid) + "/diffs");
  await expect(
    page
      .getByRole("article")
      .filter({ hasText: "Consider a more descriptive second line." }),
  ).toBeVisible();
});

test("Generate description fills the form for review", async () => {
  await page.goto(base + "/-/merge_requests/" + String(mr.iid));
  await page.getByRole("button", { name: "Edit description" }).click();
  const form = page.getByRole("form", { name: "Edit description" });
  await form.getByRole("button", { name: "Generate description" }).click();
  const job = await runner.take();
  expect(job.agent.kind).toBe("mr_description");
  await runner.trace(job, "Reading the changes\n");
  await runner.result(job, {
    title: "Add project notes",
    description: "Adds `notes.txt` with three lines of notes.",
  });
  await runner.finish(job, "success");
  await expect(form.getByLabel("Title")).toHaveValue("Add project notes", {
    timeout: 20000,
  });
  await expect(form.getByLabel("Description", { exact: true })).toHaveValue(
    "Adds `notes.txt` with three lines of notes.",
  );
  // Nothing was saved: cancelling keeps the merge request as it was.
  await form.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByRole("heading", { name: "Add notes" })).toBeVisible();
  const saved = await get<Schema["MergeRequest"]>(
    page,
    api + "/merge_requests/" + String(mr.iid),
  );
  expect(saved.title).toBe("Add notes");
  expect(saved.description).toBe("");
});

test("@bigit-bot implement opens a bot draft merge request from its ai/ branch", async () => {
  test.setTimeout(120000);
  const issue = await mutate<Schema["Issue"]>(page, api + "/issues", {
    title: "Add a fourth line",
  } satisfies Schema["CreateIssue"]);
  await page.goto(base + "/-/issues/" + String(issue.iid));
  const composer = page.getByRole("form", { name: "Add a comment" });
  const box = composer.getByLabel("Comment", { exact: true });
  await box.click();
  await box.pressSequentially("@bigit");
  const options = page.getByRole("listbox", { name: "Mention someone" });
  await expect(options.getByRole("option").first()).toContainText("@bigit-bot");
  await expect(
    page.getByText("@bigit-bot implement", { exact: true }),
  ).toBeVisible();
  await box.press("Enter");
  await box.pressSequentially("implement");
  await expect(box).toHaveValue("@bigit-bot implement");
  await composer.getByRole("button", { name: "Comment", exact: true }).click();
  const job: AgentJob = await runner.take();
  expect(job.agent.kind).toBe("implement_issue");
  expect(job.agent.write).toBe(true);
  const branch = job.agent.branch ?? "";
  expect(branch).toMatch(new RegExp("^ai/issue-" + String(issue.iid)));
  await runner.trace(job, "Implementing the issue\n");
  // Push the agent's work with the job's AI token, like the runner's helper.
  const sha = await confidential("AI push", async () => {
    const bot = gitClient(join(root, "bot"), "gitlab-ci-token", job.token);
    bot("", [
      "clone",
      "https://localhost:8443/" + project.full_path + ".git",
      "https",
    ]);
    bot("https", ["checkout", "-b", branch]);
    writeFileSync(join(root, "bot", "https", "notes.txt"), "fourth line\n");
    bot("https", ["add", "-A"]);
    bot("https", [
      "-c",
      "user.name=bigit-bot",
      "-c",
      "user.email=bigit-bot@example.test",
      "commit",
      "-m",
      "Add a fourth line",
    ]);
    bot("https", ["push", "origin", "HEAD:refs/heads/" + branch]);
    return bot("https", ["rev-parse", "HEAD"]);
  });
  await runner.result(
    job,
    {
      title: "Add a fourth line",
      description: "Adds the line the issue asks for.",
      commit_message: "Add a fourth line",
    },
    { branch, sha },
  );
  await runner.finish(job, "success");
  const done = await eventually(
    () => task(job.agent.task_id),
    (t) => t.status === "succeeded",
  );
  expect(done.trigger).toBe("mention");
  expect(done.merge_request_iid).toBeTruthy();
  await page.goto(base + "/-/merge_requests/" + String(done.merge_request_iid));
  await expect(
    page.getByRole("heading", { name: /Add a fourth line/ }),
  ).toBeVisible();
  const notice = page
    .getByRole("note")
    .filter({ hasText: "Opened by the AI assistant" });
  await expect(notice).toContainText("marks it as ready");
  await expect(page.getByText("Draft", { exact: true }).first()).toBeVisible();
  await expect(page.locator("header").getByText(branch)).toBeVisible();
  await shoot("bot-draft-mr");
});

test("AI chat commits to the default branch and lists the manual jobs", async () => {
  test.setTimeout(120000);
  await page.goto(base);
  await page
    .getByRole("link", { name: "AI chat", exact: true })
    .first()
    .click();
  await expect(
    page.getByRole("heading", { name: "What should change in Helper?" }),
  ).toBeVisible();
  await shoot("ai-chat-new");
  const box = page.getByRole("textbox", { name: "Message to the AI" });
  await box.fill("Add a pipeline with a manual deployment");
  // An image and a text file, a model and an effort level.
  await page.getByLabel("Files to attach").setInputFiles([
    {
      name: "sketch.png",
      mimeType: "image/png",
      buffer: Buffer.from(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
        "base64",
      ),
    },
    {
      name: "notes.txt",
      mimeType: "text/plain",
      buffer: Buffer.from("Deploy by hand.\n"),
    },
  ]);
  const files = page.getByRole("list", { name: "Attached files" });
  await expect(files.getByRole("listitem")).toHaveCount(2);
  await page.getByRole("button", { name: /^Model: / }).click();
  await page.getByRole("menuitemradio", { name: /^Opus/ }).click();
  await page.getByRole("button", { name: /^Effort: / }).click();
  await page.getByRole("menuitemradio", { name: /^High/ }).click();
  await expect(page.getByRole("button", { name: "Send" })).toBeEnabled();
  await shoot("ai-chat-compose");
  await box.press("Enter");
  await expect(page).toHaveURL(/\/-\/ai\/chat\/\d+$/);
  await expect(page.getByText("Waiting for the agent runner…")).toBeVisible();
  const job = await runner.take();
  expect(job.agent.kind).toBe("chat");
  expect(job.agent.model).toBe("opus");
  expect(job.agent.effort).toBe("high");
  expect(job.agent.attachments?.map((file) => file.size)).toEqual([70, 16]);
  const branch = job.agent.branch ?? "";
  expect(branch).toMatch(/^ai\/chat-\d+$/);
  // Steps appear while the agent works, without a reload.
  await runner.trace(
    job,
    "Cloning\n◔ 21000\n│ Writing the pipeline\n» Write .bigit-ci.yml\n◔ 45000\n",
  );
  const steps = page.getByRole("list", { name: "Steps" });
  await expect(steps).toContainText("Writing the pipeline");
  await expect(steps).toContainText(".bigit-ci.yml");
  await expect(steps).not.toContainText("Cloning");
  await expect(page.getByText("45k tokens")).toBeVisible();
  await runner.usage(job, {
    model: "claude-opus-5-6",
    context_tokens: 45000,
    context_window: 200000,
    limits: {
      status: "allowed",
      five_hour_used: 0.42,
      five_hour_resets_at: Math.floor(Date.now() / 1000) + 7200,
      seven_day_used: 0.81,
      seven_day_resets_at: Math.floor(Date.now() / 1000) + 200000,
    },
  });
  await shoot("ai-chat-working");
  const sha = await confidential("AI push", async () => {
    mkdirSync(join(root, "chat"));
    const bot = gitClient(join(root, "chat"), "gitlab-ci-token", job.token);
    bot("", [
      "clone",
      "https://localhost:8443/" + project.full_path + ".git",
      "https",
    ]);
    bot("https", ["checkout", "-b", branch]);
    writeFileSync(
      join(root, "chat", "https", ".bigit-ci.yml"),
      "deploy:\n  script: [echo deployed]\n  when: manual\n",
    );
    bot("https", ["add", "-A"]);
    bot("https", [
      "-c",
      "user.name=bigit-bot",
      "-c",
      "user.email=bigit-bot@example.test",
      "commit",
      "-m",
      "Work",
    ]);
    bot("https", ["push", "origin", "HEAD:refs/heads/" + branch]);
    return bot("https", ["rev-parse", "HEAD"]);
  });
  await runner.result(
    job,
    {
      reply: "Added a pipeline with a **manual** `deploy` job.",
      commit_message: "Add a deployment job",
    },
    { branch, sha },
  );
  await runner.finish(job, "success");
  await expect(page.getByText("Added a pipeline with a manual")).toBeVisible({
    timeout: 20000,
  });
  await expect(page.getByText("Committed to main")).toBeVisible();
  // What the run used, and what is left of the plan.
  await expect(page.getByText(/^Opus 5\.6 · High effort/)).toBeVisible();
  await expect(page.getByRole("meter", { name: "Context" })).toHaveAttribute(
    "aria-valuetext",
    "23% used, 77% left",
  );
  await expect(
    page.getByRole("meter", { name: "Weekly limit" }),
  ).toHaveAttribute("aria-valuetext", "81% used, 19% left");
  // The picture is shown in the message.
  await expect(page.getByRole("img", { name: "sketch.png" })).toBeVisible();
  const run = page.getByRole("button", { name: "Run deploy" });
  await expect(run).toBeVisible({ timeout: 20000 });
  await shoot("ai-chat-done");
  const head = await get<Schema["Commit"][]>(
    page,
    api + "/repository/commits?ref=main&per_page=1",
  );
  expect(head[0].title).toBe("Add a deployment job");
  expect(head[0].message).toContain("Co-authored-by: bigit-bot");
  expect(head[0].author_name).not.toBe("bigit-bot");
  await run.click();
  await expect(page.getByText("Job deploy started")).toBeVisible();
  await expect(run).toHaveCount(0);

  // A Reporter reads the chat and cannot write in it.
  await readerPage.goto(page.url());
  await expect(
    readerPage.getByText("Added a pipeline with a manual"),
  ).toBeVisible();
  await expect(readerPage.getByRole("textbox")).toHaveCount(0);
  await expect(
    readerPage.getByText(/Only people who can push to main can write/),
  ).toBeVisible();
});

test("Cancel and retry from the task page", async () => {
  test.setTimeout(120000);
  const issue = await mutate<Schema["Issue"]>(page, api + "/issues", {
    title: "Rename the notes file",
  } satisfies Schema["CreateIssue"]);
  await page.goto(base + "/-/issues/" + String(issue.iid));
  await page
    .getByRole("button", { name: "Implement with AI", exact: true })
    .click();
  await page.getByRole("link", { name: /Follow the log/ }).click();
  await expect(page.getByText("Queued", { exact: true }).first()).toBeVisible();
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(
    page.getByText("Canceled", { exact: true }).first(),
  ).toBeVisible();
  await expect(page.getByText("This task was canceled.")).toBeVisible();
  const canceledUrl = page.url();
  await page.getByRole("button", { name: "Retry" }).click();
  await expect(page).not.toHaveURL(canceledUrl);
  await expect(page.getByText("Queued", { exact: true }).first()).toBeVisible();
  // The new task links back to the one it retried.
  const canceledId = canceledUrl.split("/").pop() ?? "";
  await expect(
    page.getByRole("link", { name: "#" + canceledId, exact: true }),
  ).toBeVisible();
  // The retried task runs and fails: the page says why.
  const job = await runner.take();
  expect(job.agent.kind).toBe("implement_issue");
  await runner.trace(job, "The agent stopped early\n");
  await runner.finish(job, "failed");
  await expect(page.getByText("Failed", { exact: true }).first()).toBeVisible({
    timeout: 20000,
  });
  await expect(
    page.getByRole("alert").filter({ hasText: "The agent job failed." }),
  ).toBeVisible();

  await page.goto(base + "/-/ai/tasks");
  const list = page.getByRole("list", { name: "AI tasks" });
  await expect(list.getByRole("listitem")).toHaveCount(6);
  const tabs = page.getByRole("navigation", { name: "Filter by status" });
  await tabs.getByRole("link", { name: "Canceled" }).click();
  await expect(list.getByRole("listitem")).toHaveCount(1);
  await tabs.getByRole("link", { name: "All" }).click();
  await expect(list.getByRole("listitem")).toHaveCount(6);
  await shoot("ai-tasks");
});

test("A Reporter sees results but no AI actions", async () => {
  await readerPage.goto(base + "/-/merge_requests/" + String(mr.iid));
  await expect(
    readerPage.getByRole("heading", { name: "Add notes" }),
  ).toBeVisible();
  await expect(
    readerPage
      .getByRole("article")
      .filter({ hasText: "The notes file reads well." })
      .first(),
  ).toBeVisible();
  await expect(
    readerPage.getByRole("button", { name: "AI review", exact: true }),
  ).toHaveCount(0);
  const issues = await get<Schema["Issue"][]>(
    readerPage,
    api + "/issues?state=opened",
  );
  await readerPage.goto(base + "/-/issues/" + String(issues[0].iid));
  await expect(readerPage.getByRole("heading", { level: 1 })).toBeVisible();
  await expect(
    readerPage.getByRole("button", { name: "Implement with AI" }),
  ).toHaveCount(0);
  await expect(
    readerPage.getByRole("button", { name: "Suggest labels" }),
  ).toHaveCount(0);
  // Mention suggestions leave the bot out for Reporters.
  const box = readerPage
    .getByRole("form", { name: "Add a comment" })
    .getByLabel("Comment", { exact: true });
  await box.click();
  await box.pressSequentially("@");
  await expect(readerPage.getByRole("option").first()).toBeVisible();
  await expect(
    readerPage.getByRole("option", { name: /bigit-bot/ }),
  ).toHaveCount(0);
  await box.fill("");
  await readerPage.goto(base + "/-/ai/tasks");
  await expect(
    readerPage.getByRole("list", { name: "AI tasks" }),
  ).toBeVisible();
  await readerPage
    .getByRole("list", { name: "AI tasks" })
    .getByRole("link", { name: "Merge request review" })
    .click();
  await expect(
    readerPage.getByRole("heading", { name: /Merge request review/ }),
  ).toBeVisible();
  await expect(readerPage.getByRole("button", { name: "Cancel" })).toHaveCount(
    0,
  );
  await expect(readerPage.getByRole("button", { name: "Retry" })).toHaveCount(
    0,
  );
});
