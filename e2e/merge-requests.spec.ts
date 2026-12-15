import { randomBytes } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import type { Account } from "./account";
import { gitClient, mutate, origin } from "./git-client";
import { pool, signedIn } from "./pool";
import { chooseUser, openUserPicker } from "./user-picker";

type Schema = components["schemas"];

/**
 * The M3 gate: merge requests from real pushes, inline comments, suggestions,
 * approvals, the three merge methods, closing issues, conflicts, a protected
 * branch that requires an approval, and a 375 px smoke test.
 *
 * Accounts come from the shared pool. The reviewer (`pool()[1]`) only
 * approves here: it is never mentioned, assigned or asked for a review, so
 * the issue spec's to-do assertions for that account are not disturbed.
 */
test.describe.configure({ mode: "serial" });

let author: Account;
let reviewer: Account;
let page: Page;
let reviewerPage: Page;
let project: Schema["Project"];
let base: string;
let api: string;
let root: string;
let git: ReturnType<typeof gitClient>;
const errors: string[] = [];

/** Sets the merge method on the project's Settings > Merge requests page. */
async function setMergeMethod(label: "Merge commit" | "Fast-forward merge") {
  await page.goto(base + "/-/settings/merge_requests");
  const form = page.getByRole("form", { name: "Merge request settings" });
  const choice = form.getByRole("radio", { name: label });
  if (await choice.isChecked()) return;
  await choice.check();
  await form.getByRole("button", { name: "Save changes" }).click();
  await expect(page.getByText("Merge request settings saved.")).toBeVisible();
  await expect(
    form.getByRole("button", { name: "Save changes" }),
  ).toBeDisabled();
}

function write(file: string, text: string) {
  const path = join(root, "https", file);
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, text);
}

function commit(message: string) {
  git("https", ["add", "-A"]);
  git("https", [
    "-c",
    "user.name=" + author.username,
    "-c",
    "user.email=" + author.username + "@example.test",
    "commit",
    "-m",
    message,
  ]);
  return git("https", ["rev-parse", "HEAD"]);
}

/** Starts `name` from the current remote main. */
function branch(name: string) {
  git("https", ["fetch", "origin"]);
  git("https", ["checkout", "-B", name, "origin/main"]);
}

const push = (name: string) =>
  git("https", ["push", "--force", "origin", name]);
const remoteTip = (name: string) =>
  git("https", ["ls-remote", "origin", "refs/heads/" + name]).split(/\s/)[0];
function parents(sha: string) {
  git("https", ["fetch", "origin"]);
  return git("https", ["rev-list", "--parents", "-n", "1", sha])
    .split(" ")
    .slice(1);
}

async function open(
  source: string,
  title: string,
  description = "",
): Promise<Schema["MergeRequest"]> {
  return mutate(page, api + "/merge_requests", {
    source_branch: source,
    target_branch: "main",
    title,
    description,
  } satisfies Schema["CreateMergeRequest"]);
}

async function get<T>(p: Page, endpoint: string): Promise<T> {
  const response = await p.request.get("/api/v1" + endpoint);
  expect(response.status(), "GET " + endpoint).toBe(200);
  return response.json();
}

const widget = (p: Page) =>
  p.getByRole("region", { name: "Merge request status" });

async function noHorizontalOverflow(p: Page) {
  expect(
    await p.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(p.viewportSize()?.width ?? 0);
}

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  if (baseURL !== origin)
    throw new Error("Merge request tests need local Compose");
  [author, reviewer] = pool();
  page = await signedIn(browser, baseURL, author, "light");
  reviewerPage = await signedIn(browser, baseURL, reviewer, "dark");
  for (const p of [page, reviewerPage])
    p.on("pageerror", (error) => errors.push(p.url() + " " + error.message));
  const suffix = randomBytes(5).toString("hex");
  const group = await mutate<Schema["Group"]>(page, "/groups", {
    name: "Review " + suffix,
    path: "review-" + suffix,
  } satisfies Schema["CreateGroup"]);
  project = await mutate<Schema["Project"]>(page, "/projects", {
    name: "Service",
    path: "service",
    visibility: "private",
    namespace_id: group.namespace_id,
    initialize_with_readme: true,
  } satisfies Schema["CreateProject"]);
  base = "/" + project.full_path;
  api = "/projects/" + String(project.id);
  const me = await get<Schema["User"]>(reviewerPage, "/user");
  await mutate(page, api + "/members", {
    user_id: me.id,
    access_level: 30,
  } satisfies Schema["AddMember"]);
  const issued = await mutate<Schema["IssuedToken"]>(page, "/user/tokens", {
    name: "Merge request pushes " + suffix,
    scopes: ["read_repository", "write_repository"],
    expires_at: new Date(Date.now() + 3600000).toISOString(),
  } satisfies Schema["CreateToken"]);
  root = mkdtempSync(join(tmpdir(), "bigit-mr-"));
  git = gitClient(root, author.username, issued.token);
  git("", [
    "clone",
    "https://localhost:8443/" + project.full_path + ".git",
    "https",
  ]);
});

test.afterAll(async () => {
  if (root) rmSync(root, { recursive: true, force: true });
  await page?.context().close();
  await reviewerPage?.context().close();
});

test("a merge request is opened from a pushed branch", async () => {
  await mutate(page, api + "/issues", {
    title: "Greeting is missing",
  } satisfies Schema["CreateIssue"]);
  branch("add-greeting");
  write(
    "src/greet.ts",
    [
      "export function greet(name: string) {",
      "  let greeting = 'Hello';",
      "  return greeting + ', ' + name;",
      "}",
      "",
    ].join("\n"),
  );
  commit("Add a greeting");
  push("add-greeting");

  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto(base + "/-/merge_requests");
  await expect(
    page.getByRole("heading", { name: "There are no open merge requests" }),
  ).toBeVisible();
  await page.goto(
    base +
      "/-/merge_requests/new?merge_request%5Bsource_branch%5D=add-greeting",
  );
  const summary = page.getByRole("region", { name: "Changes to merge" });
  await expect(summary).toContainText("1 commit");
  await expect(summary).toContainText("1 changed file");
  await expect(
    summary.getByRole("list", { name: "Changed files" }),
  ).toContainText("src/greet.ts");
  // GitLab names a one-commit merge request after the commit.
  await expect(page.getByLabel("Title (required)")).toHaveValue(
    "Add a greeting",
  );
  await page
    .getByRole("textbox", { name: "Description" })
    .fill("Adds the greeting.\n\nCloses #1");
  // Assignees come from a list of the project's people, shown before typing.
  await page.getByRole("button", { name: "Edit assignees" }).click();
  await chooseUser(page, "Search assignees", author.username);
  await page.getByRole("button", { name: "Close assignees" }).click();
  await page.getByRole("button", { name: "Create merge request" }).click();
  await page.waitForURL(base + "/-/merge_requests/1");
  const details = page.getByRole("complementary", {
    name: "Merge request details",
  });
  await expect(
    details
      .getByRole("region", { name: "Assignees" })
      .getByTitle("@" + author.username),
  ).toBeVisible();
  // The reviewer editor lists people too; Escape closes it.
  await details.getByRole("button", { name: "Edit reviewers" }).click();
  const reviewers = await openUserPicker(details, "Search reviewers");
  await reviewers.field.press("Escape");
  await expect(
    details.getByRole("button", { name: "Edit reviewers" }),
  ).toBeFocused();
  await expect(
    page.getByRole("heading", { level: 1, name: "Add a greeting" }),
  ).toBeVisible();
  await expect(page.getByText("Open", { exact: true }).first()).toBeVisible();
  await expect(widget(page)).toContainText("Ready to merge!");

  await page.goto(base + "/-/merge_requests");
  const list = page.getByRole("list", { name: "Merge requests" });
  await expect(list).toContainText("Add a greeting");
  await page.goto(base + "/-/merge_requests?draft=yes");
  await expect(
    page.getByRole("heading", { name: "No results found" }),
  ).toBeVisible();
  await expect(
    page
      .getByRole("list", { name: "Active filters" })
      .getByRole("button", { name: "Remove filter Draft: Yes" }),
  ).toBeVisible();
});

test("an inline comment and an applied suggestion on the diff", async () => {
  await page.goto(base + "/-/merge_requests/1/diffs");
  const file = page.getByRole("listitem", { name: "src/greet.ts" });
  await expect(file).toBeVisible();
  await file
    .getByRole("button", {
      name: "Add a comment to new line 1 of src/greet.ts",
    })
    .click();
  const first = page.getByRole("form", { name: "Comment on line 1" });
  await first
    .getByRole("textbox", { name: "Comment on line 1" })
    .fill("Should this be exported?");
  await first.getByRole("button", { name: "Start a thread" }).click();
  const thread = file.getByRole("group", { name: "Thread on this line" });
  await expect(thread).toContainText("Should this be exported?");
  await thread.getByRole("button", { name: "Resolve thread" }).click();
  await expect(
    thread.getByRole("button", { name: /Thread resolved/ }),
  ).toBeVisible();

  await file
    .getByRole("button", {
      name: "Add a comment to new line 2 of src/greet.ts",
    })
    .click();
  const second = page.getByRole("form", { name: "Comment on line 2" });
  const editor = second.getByRole("textbox", { name: "Comment on line 2" });
  await second.getByRole("button", { name: "Insert suggestion" }).click();
  await expect(editor).toHaveValue(
    "```suggestion:-0+0\n  let greeting = 'Hello';\n```\n",
  );
  await editor.fill(
    "Use a constant.\n\n```suggestion:-0+0\n  const greeting = 'Hello';\n```\n",
  );
  await second.getByRole("button", { name: "Start a thread" }).click();
  const suggested = file.getByRole("figure", { name: "Suggested change" });
  await expect(suggested).toContainText("let greeting = 'Hello';");
  await expect(suggested).toContainText("const greeting = 'Hello';");
  const before = remoteTip("add-greeting");
  await suggested.getByRole("button", { name: "Apply suggestion" }).click();
  await expect(page.getByText("Suggestion applied")).toBeVisible();
  await expect
    .poll(async () => {
      const threads = await get<Schema["Discussion"][]>(
        page,
        api + "/merge_requests/1/discussions",
      );
      return threads.some((d) =>
        d.notes.some((n) => !!n.suggestion_applied_at),
      );
    })
    .toBe(true);
  // The suggestion is a new commit on the source branch and a new version.
  await expect.poll(() => remoteTip("add-greeting")).not.toBe(before);
  git("https", ["fetch", "origin"]);
  expect(git("https", ["show", "origin/add-greeting:src/greet.ts"])).toContain(
    "  const greeting = 'Hello';",
  );
  const versions = await get<Schema["MergeRequestVersion"][]>(
    page,
    api + "/merge_requests/1/versions",
  );
  expect(versions).toHaveLength(2);
  await page.reload();
  await expect(page.getByRole("combobox", { name: "Version" })).toContainText(
    "version 1",
  );
  // Deep links to a diff line scroll it into view.
  const row = page
    .getByRole("listitem", { name: "src/greet.ts" })
    .locator("tr[id]")
    .nth(3);
  const anchor = await row.getAttribute("id");
  await page.goto(base + "/-/merge_requests/1/diffs#" + String(anchor));
  await expect(page.locator('[id="' + String(anchor) + '"]')).toBeInViewport();

  // The overview lists the diff threads with their lines and the applied state.
  await page.goto(base + "/-/merge_requests/1");
  const activity = page.getByRole("list", { name: "Activity" });
  // Applying a suggestion resolves its thread, like the one resolved above.
  const resolved = activity.getByRole("button", { name: /Thread resolved/ });
  await expect(resolved).toHaveCount(2);
  await expect(activity).toContainText("Outdated");
  await resolved.first().click();
  await resolved.last().click();
  await expect(activity).toContainText("Should this be exported?");
  await expect(
    activity.getByRole("figure", { name: "Suggested change" }),
  ).toContainText("Applied");
  await expect(page.getByText("All threads resolved")).toBeVisible();
});

test("a second user approves and the merge commit closes the issue", async () => {
  await reviewerPage.setViewportSize({ width: 1280, height: 900 });
  await reviewerPage.goto(base + "/-/merge_requests/1");
  await widget(reviewerPage).getByRole("button", { name: "Approve" }).click();
  await expect(widget(reviewerPage)).toContainText("Approved by");
  await expect(
    widget(reviewerPage).getByRole("button", { name: "Revoke approval" }),
  ).toBeVisible();

  await page.goto(base + "/-/merge_requests/1");
  const status = widget(page);
  await expect(status).toContainText("Approved by");
  await expect(status).toContainText("Merge commit");
  await status.getByRole("button", { name: "Merge", exact: true }).click();
  await expect(status).toContainText("Merged");
  await expect(
    status.getByRole("list", { name: "Closed issues" }),
  ).toContainText("#1");
  const merged = await get<Schema["MergeRequest"]>(
    page,
    api + "/merge_requests/1",
  );
  expect(merged.state).toBe("merged");
  expect(merged.merge_commit_sha).toBe(remoteTip("main"));
  expect(parents(String(merged.merge_commit_sha))).toHaveLength(2);
  const issue = await get<Schema["Issue"]>(page, api + "/issues/1");
  expect(issue.state).toBe("closed");
});

test("squash and merge", async () => {
  branch("tidy-readme");
  write("README.md", "# Service\n\nA small service.\n");
  const one = commit("Describe the service");
  write("NOTES.md", "Release notes.\n");
  const two = commit("Add release notes");
  push("tidy-readme");
  const mr = await open("tidy-readme", "Tidy the README");
  await page.goto(base + "/-/merge_requests/" + String(mr.iid));
  const status = widget(page);
  await status.getByRole("checkbox", { name: "Squash commits" }).check();
  await expect(status).toContainText("Squash and merge");
  await status.getByRole("button", { name: "Merge", exact: true }).click();
  await expect(status).toContainText("Merged");
  const tip = remoteTip("main");
  expect(tip).not.toBe(two);
  expect(parents(tip)).toHaveLength(1);
  const history = git("https", ["log", "--format=%H", "origin/main"]);
  expect(history).not.toContain(one);
  expect(history).not.toContain(two);
});

test("a conflicting merge request is blocked", async () => {
  branch("conflict");
  write("README.md", "# Service\n\nA tiny service.\n");
  commit("Shorten the description");
  push("conflict");
  branch("main-change");
  write("README.md", "# Service\n\nA large service.\n");
  commit("Grow the description");
  git("https", ["push", "origin", "main-change:main"]);
  const mr = await open("conflict", "Shorten the description");
  await page.goto(base + "/-/merge_requests/" + String(mr.iid));
  const status = widget(page);
  await expect(status).toContainText("Merge conflicts must be resolved");
  await expect(status.getByText("Conflicting files")).toBeVisible();
  await expect(status).toContainText("README.md");
  await expect(
    status.getByRole("button", { name: "Merge", exact: true }),
  ).toBeDisabled();
});

test("the new merge request page compares against the merge base", async () => {
  branch("diverged");
  write("docs/guide.md", "# Guide\n");
  commit("Add a guide");
  push("diverged");
  branch("main-moves");
  write("MAIN.md", "Moved on.\n");
  commit("Move main on");
  git("https", ["push", "origin", "main-moves:main"]);
  await page.goto(
    base + "/-/merge_requests/new?merge_request%5Bsource_branch%5D=diverged",
  );
  const summary = page.getByRole("region", { name: "Changes to merge" });
  await expect(summary).toContainText("1 commit");
  await expect(summary).toContainText("1 changed file");
  const files = summary.getByRole("list", { name: "Changed files" });
  await expect(files).toContainText("docs/guide.md");
  // A two-dot diff would also show main's new file as removed.
  await expect(files).not.toContainText("MAIN.md");
});

test("fast-forward merge", async () => {
  await setMergeMethod("Fast-forward merge");
  branch("ff-change");
  write("CHANGELOG.md", "## 1.0\n");
  const head = commit("Start a changelog");
  push("ff-change");
  const mr = await open("ff-change", "Start a changelog");
  await page.goto(base + "/-/merge_requests/" + String(mr.iid));
  const status = widget(page);
  await expect(status).toContainText("Fast-forward merge");
  await status.getByRole("button", { name: "Merge", exact: true }).click();
  await expect(status).toContainText("Merged");
  expect(remoteTip("main")).toBe(head);
});

test("a protected branch blocks merging until approved", async () => {
  await setMergeMethod("Merge commit");
  await mutate(page, api + "/protected_refs", {
    kind: "branch",
    pattern: "main",
    push_access_level: 40,
    merge_access_level: 30,
    allow_delete: false,
    allow_force_push: false,
    require_signed_commits: false,
    required_approvals: 1,
    code_owner_approval: false,
  } satisfies Schema["Protection"]);
  branch("guarded");
  write("SECURITY.md", "Report issues privately.\n");
  commit("Add a security policy");
  push("guarded");
  const mr = await open("guarded", "Add a security policy");
  const path = base + "/-/merge_requests/" + String(mr.iid);
  await page.goto(path);
  const status = widget(page);
  await expect(status).toContainText("All required approvals must be given");
  await expect(status).toContainText("Requires 1 approval");
  const merge = status.getByRole("button", { name: "Merge", exact: true });
  await expect(merge).toBeDisabled();

  await reviewerPage.goto(path);
  await widget(reviewerPage).getByRole("button", { name: "Approve" }).click();
  await expect(widget(reviewerPage)).toContainText("Approved by");

  await page.reload();
  await expect(widget(page)).toContainText("Ready to merge!");
  await expect(merge).toBeEnabled();
  await merge.click();
  await expect(status).toContainText("Merged");

  // Merged: !1, squash, fast-forward and this one; open: the conflict.
  await page.goto(base + "/-/merge_requests");
  const tabs = page.getByRole("navigation", { name: "Merge request state" });
  await expect(tabs.getByRole("link", { name: /Open\s*1/ })).toBeVisible();
  await expect(tabs.getByRole("link", { name: /Merged\s*4/ })).toBeVisible();
  await expect(tabs.getByRole("link", { name: /All\s*5/ })).toBeVisible();
  await expect(
    page
      .getByRole("navigation", { name: "Main" })
      .getByRole("link", { name: "Merge requests 1 open" }),
  ).toBeVisible();
});

test("merge request pages fit a 375 px screen", async () => {
  await page.setViewportSize({ width: 375, height: 800 });
  for (const path of [
    "/-/merge_requests",
    "/-/merge_requests/1",
    "/-/merge_requests/1/diffs",
    "/-/merge_requests/1/commits",
    "/-/merge_requests/3",
    "/-/settings/merge_requests",
  ]) {
    await page.goto(base + path);
    await expect(page.getByRole("heading", { level: 1 }).first()).toBeVisible();
    await noHorizontalOverflow(page);
  }
  expect(errors).toEqual([]);
});
