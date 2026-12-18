import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { confidential, type Account } from "./account";
import { FakeRunner, eventually } from "./fake-runner";
import { gitClient, mutate, origin } from "./git-client";
import { pool, runToken, signedIn } from "./pool";

type Schema = components["schemas"];

/**
 * Live updates (`GET /-/events/stream`, features/live): pages change while
 * they are open, without a reload, when something else changes the data:
 * a `git push`, another user's issue, a runner, a pipeline, a new project or
 * group (dashboards and the group overview), a to-do.
 *
 * Each check marks the page's `window` first and asserts the mark is still
 * there at the end, so a full reload would fail the test. The shell exposes
 * the stream's topics on `<html data-live>` once the server accepted them;
 * the checks wait for that before changing anything.
 *
 * Two pooled accounts, a disposable group and projects, no invitations.
 */
test.describe.configure({ mode: "serial" });

let owner: Account;
let reviewer: Account;
let page: Page;
let other: Page;
let group: Schema["Group"];
let root: string;
const runner = new FakeRunner();
const suffix = randomBytes(5).toString("hex");
const errors: string[] = [];

type Marked = Window & { __liveMark?: string };

/** Marks the page; `unchanged` fails if it reloaded since. */
async function mark(p: Page) {
  const value = randomBytes(4).toString("hex");
  await p.evaluate((v) => {
    (window as Marked).__liveMark = v;
  }, value);
  return {
    unchanged: async () => {
      expect(
        await p.evaluate(() => (window as Marked).__liveMark),
        "the page did not reload",
      ).toBe(value);
    },
  };
}

/** Waits until the page's stream follows `topic`. */
async function following(p: Page, topic: string) {
  await expect(p.locator(`html[data-live~="${topic}"]`)).toHaveCount(1, {
    timeout: 15000,
  });
}

async function get<T>(p: Page, endpoint: string): Promise<T> {
  const response = await p.request.get("/api/v1" + endpoint);
  expect(response.status(), "GET " + endpoint).toBe(200);
  return response.json();
}

async function newProject(path: string, readme: boolean) {
  return mutate<Schema["Project"]>(page, "/projects", {
    name: path,
    path,
    visibility: "private",
    namespace_id: group.namespace_id,
    initialize_with_readme: readme,
  } satisfies Schema["CreateProject"]);
}

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  if (baseURL !== origin) throw new Error("Live tests need local Compose");
  [owner, reviewer] = pool();
  page = await signedIn(browser, baseURL, owner);
  other = await signedIn(browser, baseURL, reviewer);
  for (const p of [page, other])
    p.on("pageerror", (error) => errors.push(p.url() + " " + error.message));
  group = await mutate<Schema["Group"]>(page, "/groups", {
    name: "Live " + suffix,
    path: "live-" + suffix,
  } satisfies Schema["CreateGroup"]);
  root = mkdtempSync(join(tmpdir(), "bigit-live-"));
});

test.afterAll(async () => {
  await runner.unregister().catch(() => undefined);
  if (root) rmSync(root, { recursive: true, force: true });
  await page?.context().close();
  await other?.context().close();
});

test.afterEach(() => {
  expect(errors, "uncaught page errors").toEqual([]);
});

test("a push shows on the open tree page, starting from an empty repository", async () => {
  test.setTimeout(120000);
  const project = await newProject("pushed", false);
  const base = "/" + project.full_path;
  await page.goto(base);
  await expect(
    page.getByRole("heading", { name: "The repository is empty" }),
  ).toBeVisible();
  await following(page, "project:" + String(project.id) + ":repository");
  const marked = await mark(page);

  const git = gitClient(
    root,
    owner.username,
    runToken(["read_repository", "write_repository"]),
  );
  git("", ["init", "-q", "-b", "main", "pushed"]);
  const commit = (file: string, message: string) => {
    writeFileSync(join(root, "pushed", file), message + "\n");
    git("pushed", ["add", file]);
    git("pushed", [
      "-c",
      "user.name=" + owner.username,
      "-c",
      "user.email=" + owner.username + "@example.test",
      "commit",
      "-q",
      "-m",
      message,
    ]);
    git("pushed", [
      "push",
      "-q",
      "https://localhost:8443/" + project.full_path + ".git",
      "HEAD:refs/heads/main",
    ]);
  };
  await confidential("First push", async () => {
    commit("hello.txt", "Say hello");
  });
  const files = page.getByRole("table", { name: "Repository files" });
  await expect(files.getByRole("link", { name: "hello.txt" })).toBeVisible({
    timeout: 15000,
  });
  await expect(page.getByText("Say hello").first()).toBeVisible();
  await marked.unchanged();

  // The tree of the branch follows later pushes as well.
  await page.goto(base + "/-/tree/main");
  await following(page, "project:" + String(project.id) + ":repository");
  const tree = await mark(page);
  await confidential("Second push", async () => {
    commit("notes.md", "Write release notes");
  });
  await expect(files.getByRole("link", { name: "notes.md" })).toBeVisible({
    timeout: 15000,
  });
  await expect(page.getByText("Write release notes").first()).toBeVisible();
  await tree.unchanged();
});

test("another member's new issue shows in the open issue list", async () => {
  const project = await newProject("tracker", false);
  const me = await get<Schema["User"]>(other, "/user");
  await mutate(page, "/projects/" + String(project.id) + "/members", {
    user_id: me.id,
    access_level: 30,
  } satisfies Schema["AddMember"]);
  await page.goto("/" + project.full_path + "/-/issues");
  await following(page, "project:" + String(project.id) + ":issues");
  const marked = await mark(page);
  const title = "Live issue " + suffix;
  await mutate(other, "/projects/" + String(project.id) + "/issues", {
    title,
  } satisfies Schema["CreateIssue"]);
  await expect(
    page.getByRole("list", { name: "Issues" }).getByRole("link", {
      name: title,
    }),
  ).toBeVisible({ timeout: 15000 });
  await marked.unchanged();

  // The assignee's to-do counter counts up wherever they are. The to-do goes
  // to the first pooled account: issues.spec.ts reads the second one's list.
  await page.goto("/");
  await following(page, "todos");
  const counter = await mark(page);
  const owned = await get<Schema["User"]>(page, "/user");
  const before = await get<{ pending: number }>(page, "/todos/count");
  const issue = await mutate<Schema["Issue"]>(
    other,
    "/projects/" + String(project.id) + "/issues",
    {
      title: "Assigned " + suffix,
      assignee_ids: [owned.id],
    } satisfies Schema["CreateIssue"],
  );
  expect(issue.iid).toBeGreaterThan(1);
  await expect(
    page.getByRole("link", {
      name: new RegExp(
        "^To-Do List\\s*" + String(before.pending + 1) + "\\s*pending$",
      ),
    }),
  ).toBeVisible({ timeout: 15000 });
  await counter.unchanged();
});

test("a change behind typing in progress waits for an accessible notice", async () => {
  const project = await newProject("drafting", false);
  const me = await get<Schema["User"]>(other, "/user");
  await mutate(page, "/projects/" + String(project.id) + "/members", {
    user_id: me.id,
    access_level: 30,
  } satisfies Schema["AddMember"]);
  await page.goto("/" + project.full_path + "/-/issues/new");
  await following(page, "project:" + String(project.id) + ":issues");
  const marked = await mark(page);
  // Focus in an editable field: refetches wait, the page offers them instead.
  const title = page.getByLabel("Title (required)");
  await title.focus();
  await mutate(other, "/projects/" + String(project.id) + "/issues", {
    title: "Meanwhile " + suffix,
  } satisfies Schema["CreateIssue"]);
  const notice = page.getByRole("status").filter({
    hasText: "This page changed on the server.",
  });
  await expect(notice).toBeVisible({ timeout: 15000 });
  await expect(title).toBeFocused();
  // The same axe rules as a11y.spec.ts, light and dark.
  for (const dark of [false, true]) {
    await page.emulateMedia({ colorScheme: dark ? "dark" : "light" });
    await page.evaluate((on) => {
      document.documentElement.classList.toggle("dark", on);
      document.documentElement.classList.toggle("light", !on);
      document.documentElement.style.colorScheme = on ? "dark" : "light";
    }, dark);
    // Theme colours transition: scan only once nothing is animating.
    await page.waitForFunction(() =>
      document.getAnimations().every((a) => a.playState !== "running"),
    );
    const { violations } = await new AxeBuilder({ page })
      .withTags([
        "wcag2a",
        "wcag2aa",
        "wcag21a",
        "wcag21aa",
        "wcag22aa",
        "best-practice",
      ])
      .include("[data-live-notice]")
      .analyze();
    expect(
      violations.map(
        (v) =>
          v.id +
          ": " +
          v.nodes
            .map((n) => n.target.join(" ") + " — " + String(n.failureSummary))
            .join(" ; "),
      ),
      dark ? "dark" : "light",
    ).toEqual([]);
  }
  await notice.getByRole("button", { name: "Show changes" }).click();
  await expect(notice).toBeHidden();
  await marked.unchanged();
});

test("runners, pipelines and the merge request widget follow the runner", async () => {
  test.setTimeout(180000);
  const project = await newProject("built", true);
  const base = "/" + project.full_path;
  const api = "/projects/" + String(project.id);

  // A runner registers while the runners settings are open.
  await page.goto(base + "/-/settings/ci_cd");
  await following(page, "project:" + String(project.id) + ":runners");
  const settings = await mark(page);
  const registration = await mutate<Schema["RegistrationToken"]>(
    page,
    api + "/runners/reset_registration_token",
    {},
    "POST",
    201,
  );
  await confidential("Runner registration", async () => {
    await runner.register(registration.token, "Live runner " + suffix);
  });
  const runners = page.getByRole("region", { name: "Runners" });
  await runners.getByRole("button", { name: "Expand" }).click();
  const item = runners.getByRole("listitem", {
    name: "Runner #" + String(runner.id),
  });
  await expect(item).toContainText("Online", { timeout: 15000 });
  await settings.unchanged();

  // A push creates a pipeline: it appears in the open list.
  const git = gitClient(
    root,
    owner.username,
    runToken(["read_repository", "write_repository"]),
  );
  await confidential("Clone", async () => {
    git("", [
      "clone",
      "-q",
      "https://localhost:8443/" + project.full_path + ".git",
      "built",
    ]);
  });
  await page.goto(base + "/-/pipelines");
  await following(page, "project:" + String(project.id) + ":pipelines");
  const list = await mark(page);
  writeFileSync(
    join(root, "built", ".bigit-ci.yml"),
    `build:\n  tags: [${runner.tag}]\n  script: [make]\n`,
  );
  git("built", ["checkout", "-q", "-b", "feature"]);
  git("built", ["add", ".bigit-ci.yml"]);
  git("built", [
    "-c",
    "user.name=" + owner.username,
    "-c",
    "user.email=" + owner.username + "@example.test",
    "commit",
    "-q",
    "-m",
    "Add CI",
  ]);
  await confidential("Push", async () => {
    git("built", [
      "push",
      "-q",
      "https://localhost:8443/" + project.full_path + ".git",
      "HEAD:refs/heads/feature",
    ]);
  });
  const sha = git("built", ["rev-parse", "HEAD"]).trim();
  const [pipeline] = await eventually(
    () => get<Schema["Pipeline"][]>(page, api + "/pipelines?sha=" + sha),
    (found) => found.length > 0,
  );
  await expect(
    page
      .getByRole("list", { name: "Pipelines" })
      .getByRole("listitem")
      .filter({ hasText: "#" + String(pipeline.id) }),
  ).toBeVisible({ timeout: 15000 });
  await list.unchanged();

  // The merge request widget shows the pipeline pass.
  const mr = await mutate<Schema["MergeRequest"]>(
    page,
    api + "/merge_requests",
    {
      source_branch: "feature",
      target_branch: "main",
      title: "Add CI " + suffix,
    } satisfies Schema["CreateMergeRequest"],
  );
  await page.goto(base + "/-/merge_requests/" + String(mr.iid));
  const row = page
    .getByRole("region", { name: "Merge request status" })
    .getByRole("group", { name: "Pipeline" });
  // The page's first render (not a live update) may be slow on a busy host.
  await expect(row).toContainText("#" + String(pipeline.id), {
    timeout: 15000,
  });
  await expect(row).not.toContainText("passed");
  await following(page, "project:" + String(project.id) + ":pipelines");
  const widget = await mark(page);
  const job = await runner.take();
  await runner.trace(job, "ok\n");
  await runner.finish(job, "success");
  await expect(row).toContainText("passed", { timeout: 15000 });
  await widget.unchanged();
});

test("new projects and groups show on the open dashboards", async () => {
  // Projects: the owner's dashboard follows their own lists.
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Projects" })).toBeVisible();
  const me = await get<Schema["User"]>(page, "/user");
  await following(page, "user:" + String(me.id));
  // Load every page so the new project lands on a loaded one.
  const more = page.getByRole("button", { name: "Load more" });
  while (await more.isVisible()) await more.click();
  const projects = await mark(page);
  // Created through the API (not the page), as from another tab.
  const created = await mutate<Schema["Project"]>(page, "/projects", {
    name: "Dashboard " + suffix,
    path: "dashboard-" + suffix,
    visibility: "private",
    namespace_id: group.namespace_id,
  } satisfies Schema["CreateProject"]);
  await expect(
    page.getByRole("link", { name: new RegExp(created.name) }).first(),
  ).toBeVisible({ timeout: 15000 });
  await projects.unchanged();

  // Groups: a subgroup created elsewhere shows on the open groups page.
  await page.goto("/explore");
  await expect(page.getByRole("heading", { name: "Groups" })).toBeVisible();
  await following(page, "user:" + String(me.id));
  while (await more.isVisible()) await more.click();
  const groups = await mark(page);
  const subgroup = await mutate<Schema["Group"]>(page, "/groups", {
    name: "Sub " + suffix,
    path: "sub-" + suffix,
    parent_id: group.id,
  } satisfies Schema["CreateGroup"]);
  await expect(
    page.getByRole("link", { name: new RegExp(subgroup.name) }).first(),
  ).toBeVisible({ timeout: 15000 });
  await groups.unchanged();

  // The group overview lists its subgroups and projects.
  await page.goto("/" + group.full_path);
  const children = page.getByRole("list", { name: "Subgroups and projects" });
  await expect(
    children.getByRole("link", { name: subgroup.name }),
  ).toBeVisible();
  await following(page, "group:" + String(group.id));
  const overview = await mark(page);
  const later = await mutate<Schema["Project"]>(page, "/projects", {
    name: "Overview " + suffix,
    path: "overview-" + suffix,
    visibility: "private",
    namespace_id: group.namespace_id,
  } satisfies Schema["CreateProject"]);
  await expect(children.getByRole("link", { name: later.name })).toBeVisible({
    timeout: 15000,
  });
  await overview.unchanged();
});
