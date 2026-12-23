import { randomBytes } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { confidential, reauthenticate, type Account } from "./account";
import {
  FakeRunner,
  eventually,
  junitXml,
  section,
  type RunnerJob,
} from "./fake-runner";
import { gitClient, mutate, origin } from "./git-client";
import { pool, signedIn } from "./pool";

type Schema = components["schemas"];

/**
 * The M4 CI/CD pages against the dev stack, driven by a scripted runner
 * (fake-runner.ts) instead of Docker: settings (runner registration, masked
 * variables), the pipeline editor's lint, live pipeline graphs and job logs
 * (ANSI, sections, masking), artifacts, run-pipeline, schedules and "merge
 * when pipeline succeeds" from the merge request widget.
 *
 * Jobs carry a tag only the fake runner has, so the development Docker runner
 * (if it runs) never takes them. One pooled account, no invitations.
 *
 * Set CI_UI_SHOTS=<directory> to also save light/dark screenshots at 375 and
 * 1280 px.
 */
test.describe.configure({ mode: "serial" });

let owner: Account;
let page: Page;
let project: Schema["Project"];
let base: string;
let api: string;
let root: string;
let git: ReturnType<typeof gitClient>;
const runner = new FakeRunner();
const SECRET = "s3cret-" + randomBytes(6).toString("hex");
const errors: string[] = [];
const shots = process.env.CI_UI_SHOTS;
/**
 * Whether the running server has test reports (JUnit, commit 3d26255): a dev
 * stack started from an older build lacks them, and those checks are skipped
 * with an annotation rather than failing on a missing route.
 */
let testReports = false;

const config = (tag: string) => `stages: [build, test, deploy]
build:
  stage: build
  tags: [${tag}]
  script: [make]
  artifacts:
    paths: [dist/]
unit:
  stage: test
  tags: [${tag}]
  needs: [build]
  script: [make test]
  artifacts:
    reports:
      junit: report.xml
lint:
  stage: test
  tags: [${tag}]
  allow_failure: true
  script: [make lint]
deploy:
  stage: deploy
  tags: [${tag}]
  script: [make deploy]
  rules:
    - if: $CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH
      when: manual
`;

async function get<T>(endpoint: string): Promise<T> {
  const response = await page.request.get("/api/v1" + endpoint);
  expect(response.status(), "GET " + endpoint).toBe(200);
  return response.json();
}

function write(file: string, text: string) {
  writeFileSync(join(root, "https", file), text);
}
function commitAndPush(message: string, branch = "main") {
  git("https", ["add", "-A"]);
  git("https", [
    "-c",
    "user.name=" + owner.username,
    "-c",
    "user.email=" + owner.username + "@example.test",
    "commit",
    "-m",
    message,
  ]);
  git("https", ["push", "origin", "HEAD:refs/heads/" + branch]);
  return git("https", ["rev-parse", "HEAD"]);
}

async function pipelineFor(sha: string) {
  const [found] = await eventually(
    () => get<Schema["Pipeline"][]>(api + "/pipelines?sha=" + sha),
    (list) => list.length > 0,
  );
  return found;
}

async function noHorizontalOverflow(p: Page) {
  expect(
    await p.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(p.viewportSize()?.width ?? 0);
}

/**
 * Checks that the page fits a 375 px screen, and saves light and dark
 * screenshots at 1280 and 375 px when CI_UI_SHOTS is set.
 */
async function shoot(name: string) {
  if (!shots) {
    const size = page.viewportSize() ?? { width: 1280, height: 720 };
    await page.setViewportSize({ width: 375, height: 800 });
    await expect
      .poll(() => page.evaluate(() => document.documentElement.scrollWidth), {
        message: name + " fits 375 px",
      })
      .toBeLessThanOrEqual(375);
    await page.setViewportSize(size);
    return;
  }
  mkdirSync(shots, { recursive: true });
  const size = page.viewportSize() ?? { width: 1280, height: 720 };
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await page.evaluate((dark) => {
      document.documentElement.classList.toggle("dark", dark);
    }, scheme === "dark");
    for (const width of [1280, 375]) {
      await page.setViewportSize({ width, height: 900 });
      await page.waitForTimeout(150);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
        name + " fits " + String(width) + " px",
      ).toBeLessThanOrEqual(width);
      await page.screenshot({
        path: join(shots, name + "-" + scheme + "-" + String(width) + ".png"),
        fullPage: true,
      });
    }
  }
  await page.setViewportSize(size);
  await page.emulateMedia({ colorScheme: "light" });
  await page.evaluate(() => {
    document.documentElement.classList.remove("dark");
  });
}

const jobLog = () => page.getByRole("region", { name: "Job log" });

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  if (baseURL !== origin) throw new Error("CI UI tests need local Compose");
  [owner] = pool();
  page = await signedIn(browser, baseURL, owner, "light", true);
  page.on("pageerror", (error) =>
    errors.push(page.url() + " " + error.message),
  );
  const suffix = randomBytes(5).toString("hex");
  const group = await mutate<Schema["Group"]>(page, "/groups", {
    name: "Builds " + suffix,
    path: "builds-" + suffix,
  } satisfies Schema["CreateGroup"]);
  project = await mutate<Schema["Project"]>(page, "/projects", {
    name: "App",
    path: "app",
    visibility: "private",
    namespace_id: group.namespace_id,
    initialize_with_readme: true,
  } satisfies Schema["CreateProject"]);
  base = "/" + project.full_path;
  api = "/projects/" + String(project.id);
  const issued = await mutate<Schema["IssuedToken"]>(page, "/user/tokens", {
    name: "CI UI pushes " + suffix,
    scopes: ["read_repository", "write_repository"],
    expires_at: new Date(Date.now() + 3600000).toISOString(),
  } satisfies Schema["CreateToken"]);
  const spec = await page.request.get("/api/v1/openapi.json");
  testReports =
    spec.ok() &&
    (await spec.text()).includes("/pipelines/{pipeline_id}/test_report");
  root = mkdtempSync(join(tmpdir(), "bigit-ci-ui-"));
  git = gitClient(root, owner.username, issued.token);
  git("", [
    "clone",
    "https://localhost:8443/" + project.full_path + ".git",
    "https",
  ]);
});

test.afterAll(async () => {
  await runner.unregister().catch(() => undefined);
  if (root) rmSync(root, { recursive: true, force: true });
  await page?.context().close();
});

test.afterEach(() => {
  expect(errors, "uncaught page errors").toEqual([]);
});

test("CI/CD settings register a runner and keep a masked variable write-only", async () => {
  await page.goto(base + "/-/settings/ci_cd");
  await expect(
    page.getByRole("heading", { level: 1, name: "CI/CD settings" }),
  ).toBeVisible();
  const runners = page.getByRole("region", { name: "Runners" });
  await runners.getByRole("button", { name: "Expand" }).click();
  const commands = runners.locator("pre").first();
  await expect(commands).toContainText("--registration-token-file");
  await expect(commands).not.toContainText("bgrt_");
  await runners
    .getByRole("button", { name: "Reset registration token" })
    .click();
  await runners.getByRole("button", { name: "Create new token" }).click();
  // The token never reaches assertion messages.
  await confidential("Runner registration", async () => {
    const token = runners.getByLabel("Registration token", { exact: true });
    await expect(token).toHaveText(/^bgrt_\w+$/);
    await runner.register((await token.textContent()) ?? "");
  });
  await page.reload();
  await runners.getByRole("button", { name: "Expand" }).click();
  // The token is shown once: a reload does not bring it back.
  await expect(
    runners.getByLabel("Registration token", { exact: true }),
  ).toHaveCount(0);
  const item = runners
    .getByRole("list", { name: "Assigned project runners" })
    .getByRole("listitem", { name: "Runner #" + String(runner.id) });
  await expect(
    item.getByRole("button", { name: "Edit runner #" + String(runner.id) }),
  ).toBeVisible();
  await expect(item).toContainText("UI test runner");
  await expect(item).toContainText(runner.tag);

  const variables = page.getByRole("region", { name: "Variables" });
  await variables.getByRole("button", { name: "Expand" }).click();
  await variables.getByRole("button", { name: "Add variable" }).click();
  const dialog = page.getByRole("dialog", { name: "Add variable" });
  await dialog.getByLabel("Key").fill("DEPLOY_SECRET");
  await dialog.getByLabel("Value").fill("short");
  await dialog.getByLabel(/Mask variable/).check();
  await dialog.getByRole("button", { name: "Add variable" }).click();
  await expect(
    dialog.getByText("Masked values must be at least 8 characters long."),
  ).toBeVisible();
  await dialog.getByLabel("Value").fill(SECRET);
  await dialog.getByRole("button", { name: "Add variable" }).click();
  await expect(dialog).toBeHidden();
  const row = variables.getByRole("row", { name: /DEPLOY_SECRET/ });
  await expect(row).toContainText("•••••");
  await expect(page.getByText(SECRET)).toHaveCount(0);
  await shoot("settings-ci-cd");
});

test("the pipeline editor lints as you type", async () => {
  await page.goto(base + "/-/ci/editor");
  await page.getByRole("button", { name: "Configure pipeline" }).click();
  await expect(page.getByText("Pipeline syntax is correct.")).toBeVisible({
    timeout: 15000,
  });
  // Every template passes the server's lint.
  page.on("dialog", (dialog) => void dialog.accept());
  for (const template of [
    "Rust",
    "Node",
    "Docker build with Kaniko",
    "Deploy over SSH",
    "Basic",
  ]) {
    await page
      .getByRole("combobox", { name: "Template" })
      .selectOption({ label: template });
    await expect(page.getByText("Pipeline syntax is correct.")).toBeVisible({
      timeout: 15000,
    });
    await expect(page.getByRole("list", { name: "Lint messages" })).toHaveCount(
      0,
    );
  }
  page.removeAllListeners("dialog");
  const editor = page.locator(".cm-content");
  await editor.click();
  await page.keyboard.press("Control+End");
  await page.keyboard.insertText(
    "\nbroken_job:\n  stage: nowhere\n  script: [true]\n",
  );
  await expect(
    page.getByText("This CI/CD configuration is invalid."),
  ).toBeVisible({ timeout: 15000 });
  await expect(page.getByRole("list", { name: "Lint messages" })).toContainText(
    "nowhere",
  );
  // Jump to the error's line in the editor.
  await page
    .getByRole("list", { name: "Lint messages" })
    .getByRole("button", { name: /line \d+/ })
    .first()
    .click();
  await expect(editor).toBeFocused();
  await shoot("pipeline-editor-invalid");
  // Back to a valid configuration: the Visualize tab draws its stages.
  await editor.press("Control+a");
  await editor.press("Delete");
  await page.keyboard.insertText(config(runner.tag));
  await expect(page.getByText("Pipeline syntax is correct.")).toBeVisible({
    timeout: 15000,
  });
  await page.getByRole("tab", { name: "Visualize" }).click();
  const stages = page.getByRole("list", { name: "Pipeline stages" });
  for (const stage of ["build", "test", "deploy"])
    await expect(
      stages.getByRole("listitem", { name: "Stage " + stage }),
    ).toBeVisible();
  await page.getByRole("tab", { name: "Full configuration" }).click();
  await expect(page.getByLabel("Merged configuration")).toContainText("unit:");
  // Leaving with unsaved changes asks first.
  const asked = new Promise<string>((resolve) => {
    page.once("dialog", (dialog) => {
      resolve(dialog.type());
      void dialog.accept();
    });
  });
  await page.goto(base);
  expect(await asked).toBe("beforeunload");
});

let main: Schema["Pipeline"];
let build: RunnerJob;

test("a pushed pipeline shows live in the list, graph and job log", async () => {
  test.setTimeout(120000);
  write(".bigit-ci.yml", config(runner.tag));
  const sha = commitAndPush("Add CI configuration");
  main = await pipelineFor(sha);
  await page.goto(base + "/-/pipelines");
  const list = page.getByRole("list", { name: "Pipelines" });
  const row = list
    .getByRole("listitem")
    .filter({ hasText: "#" + String(main.id) });
  await expect(row).toContainText("main");
  await expect(
    row.getByRole("list", { name: "Stages of pipeline #" + String(main.id) }),
  ).toBeVisible();
  await shoot("pipelines-list");
  await row
    .getByRole("link", { name: "#" + String(main.id) })
    .first()
    .click();
  await expect(page).toHaveURL(
    new RegExp("/-/pipelines/" + String(main.id) + "$"),
  );
  const graph = page.getByRole("group", { name: /^Pipeline graph/ });
  for (const name of ["build", "unit", "lint"])
    await expect(
      graph.getByRole("link", { name: new RegExp("^" + name) }),
    ).toBeVisible();
  await page.getByRole("switch", { name: "Show dependencies" }).click();
  await expect(graph.locator("svg path")).toHaveCount(1);

  build = await runner.take();
  expect(build.name).toBe("build");
  const monitor = await page.context().newPage();
  await monitor.goto("/-/admin/runners");
  await expect(
    monitor.getByRole("listitem", {
      name: "Runner #" + String(runner.id),
      exact: true,
    }),
  ).toContainText("Busy · 1/1 slots used");
  for (const [kind, id] of [
    ["pipelines", main.id],
    ["jobs", build.id],
  ] as const) {
    await monitor.goto("/-/admin/" + kind);
    await monitor.setViewportSize({ width: 375, height: 840 });
    await monitor.getByLabel("Filter by status").selectOption("running");
    const entry = monitor.locator(
      'main a[href="' + base + "/-/" + kind + "/" + String(id) + '"]',
    );
    await expect(entry).toBeVisible();
    await noHorizontalOverflow(monitor);
  }
  await monitor.close();
  // Subscribed to job:<id> before the runner writes (events are not replayed).
  // The tab's one stream carries every topic of the page, in any order.
  const subscribed = page.waitForResponse((response) =>
    new RegExp("[=,]job:" + String(build.id) + "(,|$)").test(
      decodeURIComponent(new URL(response.url()).search),
    ),
  );
  // Pointing at the running job follows its log without leaving the graph.
  await runner.trace(build, "Preparing the workshop\n");
  await graph.getByRole("link", { name: /^build/ }).hover();
  const preview = page.getByRole("log", { name: "End of the log of build" });
  await expect(preview).toContainText("Preparing the workshop");
  await subscribed;
  await runner.trace(build, "Sharpening the tools\n");
  await expect(preview).toContainText("Sharpening the tools");
  if (shots) await page.screenshot({ path: join(shots, "job-preview.png") });
  await graph.getByRole("link", { name: /^build/ }).hover();
  await page.keyboard.press("Escape");
  await expect(preview).toHaveCount(0);
  await graph.getByRole("link", { name: /^build/ }).click();
  await expect(
    page.getByRole("heading", { name: "build", level: 1 }),
  ).toBeVisible();
  // The log streams in while the job runs (job:<id> events).
  await runner.trace(
    build,
    "\u001b[1mRunning with the UI test runner\u001b[0m\n" +
      section(
        "compile",
        "Compile the app",
        "\u001b[32mCompiling\u001b[0m app v1.0\n" +
          "progress 10%\rprogress 50%\rprogress 100%\n" +
          "token is " +
          SECRET +
          "\n",
        5,
      ),
  );
  const log = jobLog();
  await expect(log).toContainText("Compiling app v1.0", { timeout: 15000 });
  await expect(log).toContainText("token is [MASKED]");
  await expect(log).not.toContainText(SECRET);
  await expect(log).toContainText("progress 100%");
  await expect(log).not.toContainText("progress 10%");
  await expect(
    log.locator(".term-fg-2", { hasText: "Compiling" }),
  ).toBeVisible();
  const header = log.getByRole("button", { name: /section compile$/ });
  const sectionRow = log.locator("[data-line]").filter({
    has: page.getByRole("button", { name: /section compile$/ }),
  });
  await expect(sectionRow).toContainText("Compile the app");
  await expect(sectionRow).toContainText("00:05");
  await expect(header).toHaveAttribute("aria-expanded", "true");
  await header.click();
  await expect(header).toHaveAttribute("aria-expanded", "false");
  await expect(log).not.toContainText("Compiling app v1.0");
  await header.click();
  await expect(log).toContainText("Compiling app v1.0");
  await runner.artifacts(build, {
    "dist/app.txt": "hello from the fake runner\n",
    "dist/assets/logo.svg": "<svg/>",
    "report.txt": "ok\n",
  });
  await runner.trace(build, "Job succeeded\n");
  expect(await runner.finish(build, "success")).toBe("success");
  await expect(
    page.getByRole("heading", { name: "build", level: 1 }).locator(".."),
  ).toContainText("Passed", { timeout: 15000 });
  await shoot("job-log");
  // #L deep link and the raw log.
  await page.goto(base + "/-/jobs/" + String(build.id) + "#L3");
  await expect(jobLog().locator("[data-line='3']")).toHaveAttribute(
    "aria-current",
    "location",
  );
  await page.goto(base + "/-/jobs/" + String(build.id) + "/raw");
  await expect(page.getByLabel("Raw job log")).toContainText(
    "token is [MASKED]",
  );
  await noHorizontalOverflow(page);
  // On the repository page the commit's pipeline icon lists the jobs.
  await page.goto(base);
  await page
    .getByRole("link", { name: /^Pipeline: / })
    .first()
    .hover();
  const jobs = page.getByRole("group", {
    name: "Jobs of pipeline #" + String(main.id),
  });
  await expect(jobs.getByRole("link", { name: /^build/ })).toContainText(
    "Passed",
  );
  await expect(jobs.getByRole("link", { name: /^unit/ })).toBeVisible();
  if (shots)
    await page.screenshot({ path: join(shots, "pipeline-preview.png") });
});

test("artifacts can be browsed", async () => {
  await page.goto(base + "/-/jobs/" + String(build.id));
  await page.getByRole("link", { name: "Browse" }).click();
  await expect(page.getByRole("heading", { name: "Artifacts" })).toBeVisible();
  await page.getByRole("link", { name: "dist" }).click();
  await expect(page).toHaveURL(/artifacts\/browse\/dist$/);
  await expect(page.getByRole("row", { name: /app\.txt/ })).toContainText(
    "27 B",
  );
  await page.getByRole("link", { name: "assets" }).click();
  await expect(page.getByRole("row", { name: /logo\.svg/ })).toBeVisible();
  await page.getByRole("link", { name: "Up to the parent directory" }).click();
  await expect(page).toHaveURL(/artifacts\/browse\/dist$/);
  await shoot("artifacts");
});

test("failed jobs show their log and a manual job runs on demand", async () => {
  test.setTimeout(120000);
  const first = await runner.take();
  const second = await runner.take();
  const unit = first.name === "unit" ? first : second;
  const lint = first.name === "unit" ? second : first;
  await runner.trace(
    unit,
    "running tests\n\u001b[31merror: 2 tests failed\u001b[0m\n",
  );
  await runner.junit(
    unit,
    junitXml("calc", {
      "adds numbers": null,
      "divides by zero": "expected Err, got Ok(0)",
      "parses <input>": "unexpected token",
    }),
  );
  await runner.finish(unit, "failed");
  await runner.trace(lint, "lint warning\n");
  await runner.finish(lint, "failed");
  await page.goto(base + "/-/pipelines/" + String(main.id) + "/failures");
  const failed = page.getByRole("list", { name: "Failed jobs" });
  await expect(failed).toContainText("unit");
  await expect(failed).toContainText("error: 2 tests failed");
  await shoot("pipeline-failed-jobs");
  const tabs = page.getByRole("navigation", { name: "Pipeline tabs" });
  // The Tests tab: totals, suites and the failed cases with their output.
  if (testReports) {
    await tabs.getByRole("link", { name: /^Tests 3$/ }).click();
    await expect(page).toHaveURL(/\/test_report$/);
    await expect(
      page.getByRole("table", { name: "Test suites" }),
    ).toContainText("unit");
    const failedTests = page.getByRole("list", { name: "Failed tests" });
    await expect(failedTests.getByRole("listitem")).toHaveCount(2);
    const parse = failedTests
      .getByRole("listitem")
      .filter({ hasText: "parses <input>" });
    await parse.getByRole("button", { name: "View output" }).click();
    await expect(parse.locator("pre")).toContainText("unexpected token");
    await shoot("pipeline-tests");
  } else
    test.info().annotations.push({
      type: "skipped",
      description: "the running server has no test report endpoints",
    });
  await tabs.getByRole("link", { name: "Pipeline", exact: true }).click();
  const graph = page.getByRole("group", { name: /^Pipeline graph/ });
  await expect(
    graph.getByRole("link", { name: "lint (Warning, allowed to fail)" }),
  ).toBeVisible();
  // Retry the failed job from the graph.
  await graph.getByRole("button", { name: "Retry unit" }).click();
  const retried = await runner.take();
  expect(retried.name).toBe("unit");
  await runner.trace(retried, "all tests passed\n");
  await runner.finish(retried, "success");
  const deploy = graph.getByRole("button", { name: "Run deploy" });
  await expect(deploy).toBeVisible({ timeout: 15000 });
  await deploy.click();
  const deployJob = await runner.take();
  expect(deployJob.name).toBe("deploy");
  await runner.trace(deployJob, "deployed\n");
  await runner.finish(deployJob, "success");
  const status = page
    .locator("header")
    .filter({ hasText: "Pipeline #" + String(main.id) });
  await expect(status).toContainText(/Passed|Warning/, { timeout: 15000 });
  await tabs.getByRole("link", { name: /^Jobs/ }).click();
  await page.getByLabel("Show retried jobs").check();
  await expect(page.getByRole("table")).toContainText("retried");
  await shoot("pipeline-jobs");
});

test("run a pipeline with variables, cancel it, and schedule pipelines", async () => {
  await page.goto(base + "/-/pipelines/new");
  await page.getByRole("button", { name: "Run pipeline" }).click();
  await expect(page).toHaveURL(/\/-\/pipelines\/\d+$/);
  const id = Number(/\/(\d+)$/.exec(page.url())?.[1]);
  const header = page
    .locator("header")
    .filter({ hasText: "Pipeline #" + String(id) });
  await expect(header).toContainText(/web/i);
  await header.getByRole("button", { name: "Cancel" }).click();
  await expect(header).toContainText("Canceled", { timeout: 15000 });

  await page.goto(base + "/-/pipeline_schedules/new");
  await page.getByLabel("Description").fill("Nightly build");
  await page.getByRole("radio", { name: /Custom/ }).check();
  await page.getByLabel("Cron expression").fill("30 2 * * 1-5");
  await expect(
    page.getByText("At 02:30, on Monday through Friday."),
  ).toBeVisible();
  await page.getByLabel("Cron expression").fill("61 * * * *");
  await expect(page.getByText(/Invalid minute/)).toBeVisible();
  await page.getByLabel("Cron expression").fill("30 2 * * 1-5");
  await shoot("schedule-form");
  await page.getByRole("button", { name: "Create pipeline schedule" }).click();
  await expect(page).toHaveURL(/\/-\/pipeline_schedules$/);
  const schedule = page.getByRole("row", { name: /Nightly build/ });
  await expect(schedule).toContainText("main");
  await schedule
    .getByRole("button", { name: "Run schedule Nightly build" })
    .click();
  await expect(page.getByText(/Pipeline #\d+ started\./)).toBeVisible();
  await shoot("schedules");
  // Cancel what the schedule started: the runner should only see MR jobs next.
  const started = await eventually(
    () => get<Schema["Pipeline"][]>(api + "/pipelines?source=schedule"),
    (list) => list.length > 0,
  );
  await mutate(
    page,
    api + "/pipelines/" + String(started[0].id) + "/cancel",
    {},
  );
});

test("merge when pipeline succeeds from the merge request widget", async () => {
  test.setTimeout(120000);
  git("https", ["checkout", "-b", "feature"]);
  write("feature.txt", "a feature\n");
  const sha = commitAndPush("Add a feature", "feature");
  const pipeline = await pipelineFor(sha);
  const mr = await mutate<Schema["MergeRequest"]>(
    page,
    api + "/merge_requests",
    {
      source_branch: "feature",
      target_branch: "main",
      title: "Add a feature",
    } satisfies Schema["CreateMergeRequest"],
  );
  await page.goto(base + "/-/merge_requests/" + String(mr.iid));
  const widget = page.getByRole("region", { name: "Merge request status" });
  const row = widget.getByRole("group", { name: "Pipeline" });
  await expect(row).toContainText("#" + String(pipeline.id));
  await expect(
    row.getByRole("list", {
      name: "Stages of pipeline #" + String(pipeline.id),
    }),
  ).toBeVisible();
  await widget
    .getByRole("button", { name: "Merge when pipeline succeeds" })
    .click();
  // The request settles first (toast), then the notes refetch shows the banner.
  await expect(
    page.getByText("Set to merge when the pipeline succeeds."),
  ).toBeVisible({ timeout: 15000 });
  await expect(widget.getByText(/to be merged automatically/)).toContainText(
    "Set by",
    { timeout: 15000 },
  );
  await shoot("mr-auto-merge");
  await page.getByRole("link", { name: /^Pipelines \d+$/ }).click();
  await expect(
    page.getByRole("list", { name: "Merge request pipelines" }),
  ).toContainText("#" + String(pipeline.id));
  await page.getByRole("link", { name: /^Overview( \d+)?$/ }).click();
  // The pipeline runs; when it passes, the merge request merges itself.
  for (let i = 0; i < 3; i++) {
    const job = await runner.take();
    await runner.trace(job, "ok\n");
    // The unit job passes but reports a new failing test (shown in the widget).
    if (job.name === "unit")
      await runner.junit(
        job,
        junitXml("calc", {
          "adds numbers": null,
          "divides by zero": null,
          "parses <input>": "unexpected token",
          "rounds halves": "expected 2, got 3",
        }),
      );
    await runner.finish(job, "success");
  }
  await eventually(
    () => get<Schema["Pipeline"]>(api + "/pipelines/" + String(pipeline.id)),
    (current) => current.status === "success",
  );
  await eventually(
    () =>
      get<Schema["MergeRequest"]>(api + "/merge_requests/" + String(mr.iid)),
    (current) => current.state === "merged",
  );
  if (testReports) {
    const summary = widget.getByRole("group", { name: "Test summary" });
    // main's latest finished pipeline has no reports: every failure is new.
    await expect(summary).toContainText("2 new failed", { timeout: 15000 });
    await expect(summary).toContainText("4 total tests");
    await summary.getByRole("button", { name: "Show new failures" }).click();
    await expect(
      summary.getByRole("list", { name: "New failures" }),
    ).toContainText("rounds halves");
  }
  // The page follows along: the widget reports the merge.
  await expect(widget.getByText("Merged", { exact: true })).toBeVisible({
    timeout: 15000,
  });
});

test("admin CI/CD pages list instance runners and variables", async () => {
  await page.goto("/-/admin/runners");
  await reauthenticate(
    page,
    "Admin reauthentication",
    owner.password,
    "Continue",
  );
  await expect(
    page.getByRole("heading", { name: "Register a shared runner" }),
  ).toBeVisible();
  await shoot("admin-runners");
  await page.goto("/-/admin/ci_cd");
  await reauthenticate(
    page,
    "Admin reauthentication",
    owner.password,
    "Continue",
  );
  await expect(
    page.getByRole("button", { name: "Add variable" }),
  ).toBeVisible();
});
