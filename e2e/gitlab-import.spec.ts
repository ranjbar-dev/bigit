import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect as baseExpect, test, type Page } from "@playwright/test";
import {
  startFakeGitlab,
  type FakeGitlab,
  type GitlabData,
  type GitlabUser,
} from "./fake-gitlab";
import { gitClient } from "./git-client";
import { call, setup, type Schema } from "./m7";
import { runToken } from "./pool";

const expect = baseExpect.configure({ timeout: 15000 });

/**
 * The M7 gate: a GitLab project is imported with its issues (docs/ROADMAP.md).
 * There is no real GitLab here, so a fake one (fake-gitlab.ts) on this machine
 * serves the REST API v4 the importer reads, paginated with GitLab's headers
 * and guarded by a token, and the repository over smart HTTP (relayed to a
 * project of this BiGit). The server container reaches it as
 * host.docker.internal, which is private: the spec puts that name with the
 * fake’s port on the outbound allowlist and removes only that entry afterwards.
 *
 * The import goes through the UI form. The spec then checks the repository,
 * labels, milestones, issues (state, labels, milestone, assignees, comments,
 * confidentiality, iids), the merge request (a fork merge request is skipped),
 * the user mapping, and that hostile content in imported text is inert, in the
 * API's HTML and on the pages.
 *
 * The pool owner who imports is an instance administrator, so source users are
 * mapped (docs/DECISIONS.md, "Security review fixes"): only by their public
 * email against a verified primary email, never by username; anything by an
 * unmapped user is attributed to the importer with the original username
 * appended; assignees are kept only when mapped and at least Reporter in the
 * target project; no timestamp lies in the future. Every pooled account is an
 * administrator, so the non-admin path (no mapping at all) is covered by the
 * server's tests (`gitlab_import_maps_users_only_for_admins_by_verified_email`).
 */
test.describe.configure({ mode: "serial", timeout: 120000 });

const HOST = "host.docker.internal";
const TOKEN = "glpat-" + randomBytes(12).toString("hex");
const tag = randomBytes(3).toString("hex");
const HOSTILE_LABEL = "<img src=x onerror=window.__pwned=1>";
const SOURCE_PATH = "acme-" + tag + "/widgets";

let page: Page;
let ctx: Awaited<ReturnType<typeof setup>>;
let fake: FakeGitlab;
let root: string;
let addedAllowlist = false;
let allowEntry = "";
let main: string;
let feature: string;
let imported: Schema["Project"];
let api: string;
const errors: string[] = [];

const at = (day: number) => new Date(Date.UTC(2026, 0, day, 12)).toISOString();
const FUTURE = "2999-01-01T00:00:00Z";

/** The line the importer appends to text by an unmapped user. */
const attribution = (username: string) =>
  "*Created by: `" +
  username.replace(/[^A-Za-z0-9_.-]/g, "") +
  "` (imported from GitLab)*";

function gitlabData(
  owner: GitlabUser,
  reviewer: GitlabUser,
  ghost: GitlabUser,
  evil: GitlabUser,
  impostor: GitlabUser,
): GitlabData {
  const note = (
    author: GitlabUser,
    body: string,
    day: number,
    system = false,
  ) => ({
    author,
    body,
    system,
    created_at: at(day),
    updated_at: at(day),
  });
  return {
    project: {
      id: 77,
      path_with_namespace: SOURCE_PATH,
      default_branch: "main",
    },
    users: [owner, reviewer, ghost, evil, impostor].filter((u) => u !== ghost),
    labels: [
      {
        id: 201,
        name: "bug",
        color: "#D9534F",
        description: "Something is broken",
      },
      { id: 202, name: "feature", color: "#5cb85c", description: "" },
      {
        id: 203,
        name: HOSTILE_LABEL,
        color: "red",
        description: "<script>window.__pwned=1</script>",
      },
    ],
    milestones: [
      {
        id: 301,
        iid: 1,
        title: "v1.0",
        description: "First release",
        state: "active",
        start_date: "2026-01-01",
        due_date: "2027-03-01",
        created_at: at(1),
        updated_at: at(2),
      },
      {
        id: 302,
        iid: 2,
        title: "v0.9",
        description: "",
        state: "closed",
        start_date: null,
        due_date: "2026-06-01",
        created_at: at(1),
        updated_at: at(3),
      },
    ],
    issues: [
      {
        id: 401,
        iid: 1,
        title: "Crash on start",
        description: [
          "It crashes. <script>window.__pwned=1</script>",
          '<img src=x onerror="window.__pwned=1">',
          "[details](javascript:window.__pwned=1)",
        ].join("\n\n"),
        state: "opened",
        confidential: false,
        author: ghost,
        // The reviewer maps but is not a member of the target project.
        assignees: [reviewer, owner],
        labels: ["bug", HOSTILE_LABEL],
        milestone: { id: 301, iid: 1, title: "v1.0" },
        due_date: "2027-01-15",
        closed_at: null,
        created_at: at(4),
        updated_at: at(5),
      },
      {
        id: 402,
        iid: 2,
        title: "Old request",
        description: "Please add a thing.",
        state: "closed",
        confidential: false,
        author: reviewer,
        assignees: [],
        labels: ["feature"],
        milestone: { id: 302, iid: 2, title: "v0.9" },
        due_date: null,
        closed_at: at(6),
        created_at: at(4),
        updated_at: at(6),
      },
      {
        id: 405,
        iid: 5,
        title: "Confidential report",
        description: "Only for the team.",
        state: "opened",
        confidential: true,
        author: owner,
        assignees: [owner],
        labels: [],
        milestone: null,
        due_date: null,
        closed_at: null,
        // A source cannot date anything in the future.
        created_at: FUTURE,
        updated_at: FUTURE,
      },
    ],
    merge_requests: [
      {
        id: 501,
        iid: 3,
        title: "Add the feature",
        description: "Implements #2.",
        state: "opened",
        draft: false,
        work_in_progress: false,
        source_branch: "feature",
        target_branch: "main",
        source_project_id: 77,
        target_project_id: 77,
        author: reviewer,
        assignees: [owner],
        labels: ["feature"],
        milestone: { id: 301, iid: 1, title: "v1.0" },
        merge_commit_sha: null,
        squash_commit_sha: null,
        merged_at: null,
        closed_at: null,
        created_at: at(8),
        updated_at: at(9),
        sha: feature,
        diff_refs: { base_sha: main, head_sha: feature, start_sha: main },
      },
      {
        // From a fork: the importer does not take these.
        id: 502,
        iid: 4,
        title: "From a fork",
        description: "",
        state: "opened",
        source_branch: "feature",
        target_branch: "main",
        source_project_id: 99,
        target_project_id: 77,
        author: ghost,
        assignees: [],
        labels: [],
        milestone: null,
        created_at: at(9),
        updated_at: at(9),
        sha: feature,
        diff_refs: { base_sha: main, head_sha: feature, start_sha: main },
      },
    ],
    discussions: {
      "issues/1": [
        {
          individual_note: true,
          notes: [note(owner, "Confirmed on **main**.", 5)],
        },
        {
          individual_note: true,
          notes: [note(owner, "changed the description", 5, true)],
        },
        {
          individual_note: false,
          notes: [
            note(
              reviewer,
              '<a href="javascript:window.__pwned=1">more details</a> <iframe src="https://example.com/"></iframe>',
              6,
            ),
            note(evil, "me too", 6),
          ],
        },
      ],
      "issues/2": [
        {
          individual_note: true,
          notes: [note(reviewer, "Closing as done.", 6)],
        },
        // Same username as a BiGit user, but no public email: not mapped.
        {
          individual_note: true,
          notes: [note(impostor, "Not who you think.", 6)],
        },
      ],
      "merge_requests/3": [
        { individual_note: true, notes: [note(owner, "LGTM", 9)] },
      ],
    },
  };
}

/** Rendered HTML carries no active markup (escaped text is fine). */
function expectInert(html: string) {
  expect(html).not.toMatch(/<(script|img|iframe|object|embed|svg)\b/i);
  expect(html).not.toMatch(/<[^>]*\son[a-z]+\s*=/i);
  expect(html).not.toMatch(/<[a-z][^>]*\s(href|src)\s*=\s*"\s*javascript:/i);
}

async function get<T>(endpoint: string): Promise<T> {
  return call<T>(page, "GET", endpoint);
}

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(180000);
  ctx = await setup(browser, baseURL, "Glimport");
  page = ctx.page;
  page.on("pageerror", (error) => errors.push(error.message));
  const token = runToken(["read_repository", "write_repository"]);

  // The source repository: main with the README, and a feature branch.
  root = mkdtempSync(join(tmpdir(), "bigit-glimport-"));
  const git = gitClient(root, ctx.owner.username, token);
  git("", [
    "clone",
    "https://localhost:8443/" + ctx.project.full_path + ".git",
    "https",
  ]);
  main = git("https", ["rev-parse", "HEAD"]);
  git("https", ["checkout", "-b", "feature"]);
  writeFileSync(join(root, "https", "feature.txt"), "a feature\n");
  git("https", ["add", "feature.txt"]);
  git("https", [
    "-c",
    "user.name=" + ctx.owner.username,
    "-c",
    "user.email=" + ctx.owner.email,
    "commit",
    "-m",
    "Add the feature",
  ]);
  feature = git("https", ["rev-parse", "HEAD"]);
  git("https", ["push", "origin", "feature"]);

  // Mapped by public email (the source usernames differ from the BiGit ones).
  const owner = {
    id: 11,
    username: "own-" + tag,
    public_email: ctx.owner.email,
  };
  const reviewer = {
    id: 12,
    username: "rev-" + tag,
    public_email: ctx.other.email,
  };
  // Unmapped: no profile, a hostile username, and a BiGit username without an email.
  const ghost = { id: 13, username: "ghost_" + tag };
  const evil = { id: 14, username: "evil<b>" + tag };
  const impostor = { id: 15, username: ctx.other.username };
  fake = await startFakeGitlab({
    token: TOKEN,
    host: HOST,
    data: gitlabData(owner, reviewer, ghost, evil, impostor),
    upstream: {
      origin: "http://127.0.0.1:8080",
      path: ctx.project.full_path,
      authorization:
        "Basic " +
        Buffer.from(ctx.owner.username + ":" + token).toString("base64"),
    },
  });

  // Only this fake’s port, so other specs’ entries for the host stay untouched.
  allowEntry = HOST + ":" + String(fake.port);
  const settings = await get<Schema["OutboundRequests"]>(
    "/admin/settings/outbound_requests",
  );
  await call(page, "PUT", "/admin/settings/outbound_requests", {
    outbound_local_requests_allowlist: [
      ...settings.outbound_local_requests_allowlist,
      allowEntry,
    ],
  } satisfies Schema["OutboundRequests"]);
  addedAllowlist = true;
});

test.afterAll(async () => {
  if (addedAllowlist && page) {
    const settings = await get<Schema["OutboundRequests"]>(
      "/admin/settings/outbound_requests",
    );
    await call(page, "PUT", "/admin/settings/outbound_requests", {
      outbound_local_requests_allowlist:
        settings.outbound_local_requests_allowlist.filter(
          (entry) => entry !== allowEntry,
        ),
    } satisfies Schema["OutboundRequests"]);
  }
  await fake?.close();
  if (root) rmSync(root, { recursive: true, force: true });
  await page?.context().close();
});

test("a GitLab project is imported through the form", async () => {
  test.setTimeout(180000);
  await page.goto("/projects/import");
  const form = page.getByRole("form", { name: "Import project" });
  await expect(
    form.getByRole("button", { name: "Import project" }),
  ).toBeEnabled();
  await form.getByLabel("GitLab", { exact: true }).check();
  await form
    .getByLabel("GitLab instance URL")
    .fill("http://" + HOST + ":" + String(fake.port));
  await form.getByLabel("GitLab project").fill(SOURCE_PATH);
  await form.getByLabel("Personal access token").fill(TOKEN);
  await form.getByLabel("Project name", { exact: true }).fill("Widgets");
  await form
    .getByLabel("Project namespace", { exact: true })
    .selectOption(String(ctx.group.namespace_id));
  await form.getByLabel("Project path", { exact: true }).fill("widgets");
  await form.getByRole("button", { name: "Import project" }).click();
  await page.waitForURL("/" + ctx.group.full_path + "/widgets/-/import");
  await expect(
    page.getByRole("status").filter({ hasText: /^Import / }),
  ).toHaveText("Import finished", { timeout: 120000 });
  imported = await get<Schema["Project"]>(
    "/projects/" + encodeURIComponent(ctx.group.full_path + "/widgets"),
  );
  api = "/projects/" + String(imported.id);
  const status = await get<Schema["ImportStatus"]>(api + "/import");
  expect(status.import_status).toBe("finished");
  expect(status.import_source).toBe("gitlab");
  expect(status.source_project).toBe(SOURCE_PATH);
  expect(status.import_url).toBe("http://" + HOST + ":" + String(fake.port));
  expect(status.import_error ?? null).toBeNull();
  expect(status.stats).toMatchObject({
    branches: 2,
    labels: 3,
    milestones: 2,
    issues: 3,
    merge_requests: 1,
    skipped_merge_requests: 1,
    notes: 6,
  });

  // The importer authenticated every request and followed GitLab's pagination.
  expect(
    fake.log.filter((r) => r.url.startsWith("/api/") && !r.authorized),
  ).toEqual([]);
  expect(fake.log.some((r) => /\/labels\?.*page=2/.test(r.url))).toBe(true);
  expect(fake.log.some((r) => /\/issues\?.*page=2/.test(r.url))).toBe(true);
  expect(
    fake.log.some(
      (r) => r.url.includes(".git/git-upload-pack") && r.authorized,
    ),
  ).toBe(true);
  // Only reads: the importer never writes to the source.
  expect(
    fake.log.filter(
      (r) => r.method !== "GET" && !r.url.endsWith("/git-upload-pack"),
    ),
  ).toEqual([]);
});

test("the repository, labels and milestones came across", async () => {
  expect(imported.default_branch).toBe("main");
  const branches = await get<Schema["RepositoryRef"][]>(
    api + "/repository/branches",
  );
  const heads = Object.fromEntries(branches.map((b) => [b.name, b.target]));
  expect(heads).toMatchObject({ main, feature });

  const labels = await get<Schema["Label"][]>(api + "/labels?per_page=100");
  const byName = Object.fromEntries(labels.map((l) => [l.name, l]));
  expect(Object.keys(byName).sort()).toEqual(
    [HOSTILE_LABEL, "bug", "feature"].sort(),
  );
  expect(byName.bug.color).toBe("#d9534f");
  expect(byName.bug.description).toBe("Something is broken");
  // An invalid color falls back to the default.
  expect(byName[HOSTILE_LABEL].color).toBe("#6699cc");

  const milestones = [
    ...(await get<Schema["Milestone"][]>(api + "/milestones?state=active")),
    ...(await get<Schema["Milestone"][]>(api + "/milestones?state=closed")),
  ];
  const m = Object.fromEntries(milestones.map((x) => [x.title, x]));
  expect(m["v1.0"]).toMatchObject({
    iid: 1,
    state: "active",
    start_date: "2026-01-01",
    due_date: "2027-03-01",
  });
  expect(m["v0.9"]).toMatchObject({
    iid: 2,
    state: "closed",
    due_date: "2026-06-01",
  });
});

test("issues keep their iids, state, labels, milestone, people and comments", async () => {
  const [owner, reviewer] = [ctx.owner, ctx.other];
  const one = await get<Schema["Issue"]>(api + "/issues/1");
  expect(one.title).toBe("Crash on start");
  expect(one.state).toBe("opened");
  // Unknown author: attributed to the importing user, named in code at the end.
  expect(one.author.username).toBe(owner.username);
  expect(one.description.startsWith("It crashes.")).toBe(true);
  expect(one.description.endsWith("\n\n" + attribution("ghost_" + tag))).toBe(
    true,
  );
  // Both assignees map by public email; only the project member is assigned.
  expect(one.assignees.map((u) => u.username)).toEqual([owner.username]);
  expect(one.labels.map((l) => l.name).sort()).toEqual(
    [HOSTILE_LABEL, "bug"].sort(),
  );
  expect(one.milestone?.title).toBe("v1.0");
  expect(one.due_date).toBe("2027-01-15");
  expect(one.created_at.startsWith("2026-01-04")).toBe(true);
  // Hostile Markdown is stored as written and rendered inert.
  expect(one.description).toContain("<script>window.__pwned=1</script>");
  expectInert(one.description_html);

  const two = await get<Schema["Issue"]>(api + "/issues/2");
  expect(two.state).toBe("closed");
  expect(two.closed_at?.startsWith("2026-01-06")).toBe(true);
  // Mapped by public email: the author's own text, without an attribution.
  expect(two.author.username).toBe(reviewer.username);
  expect(two.description).toBe("Please add a thing.");
  expect(two.milestone?.title).toBe("v0.9");

  const five = await get<Schema["Issue"]>(api + "/issues/5");
  expect(five.confidential).toBe(true);
  expect(five.author.username).toBe(owner.username);
  expect(five.description).toBe("Only for the team.");
  expect(five.assignees.map((u) => u.username)).toEqual([owner.username]);
  // The source dated it in the future: clamped to the import time.
  expect(Date.parse(five.created_at)).toBeLessThanOrEqual(Date.now() + 60000);
  expect(Date.parse(five.updated_at)).toBeLessThanOrEqual(Date.now() + 60000);

  // System notes are not imported; threads keep their replies in order.
  const threads = await get<Schema["Discussion"][]>(
    api + "/issues/1/discussions",
  );
  const notes = threads.flatMap((d) => d.notes.filter((n) => !n.system));
  expect(notes.map((n) => [n.author.username, n.body])).toEqual([
    [owner.username, "Confirmed on **main**."],
    [
      reviewer.username,
      '<a href="javascript:window.__pwned=1">more details</a> <iframe src="https://example.com/"></iframe>',
    ],
    // The hostile username is reduced to safe characters.
    [
      owner.username,
      "me too\n\n*Created by: `evilb" + tag + "` (imported from GitLab)*",
    ],
  ]);
  const thread = threads.find((d) => d.notes.length === 2);
  expect(thread?.individual_note).toBe(false);
  for (const n of notes) expectInert(n.body_html);

  // A source username equal to a BiGit username does not map.
  const closing = await get<Schema["Discussion"][]>(
    api + "/issues/2/discussions",
  );
  expect(
    closing.flatMap((d) =>
      d.notes.filter((n) => !n.system).map((n) => [n.author.username, n.body]),
    ),
  ).toEqual([
    [reviewer.username, "Closing as done."],
    [owner.username, "Not who you think.\n\n" + attribution(reviewer.username)],
  ]);

  // New issues continue after the highest imported iid.
  const next = await call<Schema["Issue"]>(page, "POST", api + "/issues", {
    title: "After the import",
  } satisfies Schema["CreateIssue"]);
  expect(next.iid).toBe(6);
});

test("the merge request came across; the fork's did not", async () => {
  const mr = await get<Schema["MergeRequest"]>(api + "/merge_requests/3");
  expect(mr).toMatchObject({
    title: "Add the feature",
    state: "opened",
    source_branch: "feature",
    target_branch: "main",
    sha: feature,
  });
  expect(mr.author.username).toBe(ctx.other.username);
  expect(mr.assignees.map((u) => u.username)).toEqual([ctx.owner.username]);
  expect(mr.labels.map((l) => l.name)).toEqual(["feature"]);
  expect(mr.milestone?.title).toBe("v1.0");
  expect(mr.diff_refs.base_sha).toBe(main);
  const threads = await get<Schema["Discussion"][]>(
    api + "/merge_requests/3/discussions",
  );
  expect(
    threads.flatMap((d) => d.notes.filter((n) => !n.system).map((n) => n.body)),
  ).toEqual(["LGTM"]);
  const fork = await page.request.get("/api/v1" + api + "/merge_requests/4");
  expect(fork.status()).toBe(404);
});

test("imported hostile content is inert on the pages", async () => {
  const base = "/" + imported.full_path;
  await page.goto(base + "/-/issues/1");
  await expect(
    page.getByRole("heading", { name: "Crash on start" }),
  ).toBeVisible();
  await expect(page.getByText("Confirmed on")).toBeVisible();
  await expect(page.getByText("me too")).toBeVisible();
  // The label's name is text, not markup.
  await expect(page.getByText(HOSTILE_LABEL).first()).toBeVisible();
  expect(await page.locator("main img[src='x']").count()).toBe(0);
  expect(await page.locator("main iframe").count()).toBe(0);
  expect(await page.locator("main a[href^='javascript:']").count()).toBe(0);
  expect(await page.evaluate(() => "__pwned" in window)).toBe(false);

  await page.goto(base + "/-/labels");
  await expect(page.getByText(HOSTILE_LABEL).first()).toBeVisible();
  expect(await page.locator("main img[src='x'], main script").count()).toBe(0);

  await page.goto(base + "/-/merge_requests/3");
  await expect(
    page.getByRole("heading", { name: "Add the feature" }),
  ).toBeVisible();
  expect(await page.evaluate(() => "__pwned" in window)).toBe(false);
  expect(errors).toEqual([]);
});
