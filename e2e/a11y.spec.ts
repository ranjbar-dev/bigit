import { randomBytes } from "node:crypto";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import AxeBuilder from "@axe-core/playwright";
import {
  expect as baseExpect,
  test,
  type Browser,
  type Page,
} from "@playwright/test";
import { confidential } from "./account";
import { personalToken } from "./m5-m6";
import { call, setup, type Schema } from "./m7";
import { pool, signedIn } from "./pool";
import { openRefSelector, refSelector } from "./ref-selector";
import { openUserPicker } from "./user-picker";

/**
 * M9 accessibility audit. Seeds a project with content (issue with a comment,
 * merge request with a diff, pipeline, wiki page, snippet, release, board,
 * package) and an empty one, then runs axe (WCAG 2.0/2.1 A and AA, WCAG 2.2
 * target size, and axe's best practices) on every route family in
 * docs/FRONTEND.md, in light and dark themes at 1280 and 375 px. The
 * assertion is zero violations, and no audited page may scroll sideways at
 * 375 px. Also covers the open states (command palette, shortcuts dialog,
 * dropdown menu, ref selector, modal dialog, toast), a keyboard pass, empty
 * states by role, API failure states, hidden resources and the sudo prompt.
 *
 * With `BIGIT_A11Y_REPORT=<file>` it appends one JSON line per scan (page,
 * theme, width and the violations found).
 * With `BIGIT_A11Y_SHOTS=<dir>` it saves a screenshot of every audited state.
 */

// The suite shares one stack with other specs: allow for load.
const expect = baseExpect.configure({ timeout: 20000 });
// Not serial: one failing page must not hide the others. A failure restarts
// the worker, which seeds a fresh workspace.
test.describe.configure({ timeout: 600000 });
test.use({ actionTimeout: 20000 });

const TAGS = [
  "wcag2a",
  "wcag2aa",
  "wcag21a",
  "wcag21aa",
  "wcag22aa",
  "best-practice",
];
type Theme = "light" | "dark";
let audited = 0;
let violationCount = 0;

/** Applies a theme the way next-themes does (class on <html>, color-scheme). */
async function theme(page: Page, scheme: Theme) {
  await page.emulateMedia({ colorScheme: scheme });
  await page.evaluate((dark) => {
    document.documentElement.classList.toggle("dark", dark);
    document.documentElement.classList.toggle("light", !dark);
    document.documentElement.style.colorScheme = dark ? "dark" : "light";
  }, scheme === "dark");
}

/** Waits until no loading spinner or busy region is left on the page. */
async function settled(page: Page) {
  await expect
    .soft(
      page.getByRole("status").filter({ hasText: /^Loading/ }),
      "Still loading: " + page.url(),
    )
    // Generous: the shared dev stack can be slow under load.
    .toHaveCount(0, { timeout: 60000 });
  await expect
    .soft(page.locator('[aria-busy="true"]'), "Still busy: " + page.url())
    .toHaveCount(0);
  // Let transitions (theme colours, popovers) finish.
  await page.waitForTimeout(250);
}

/** The page fits the viewport: nothing scrolls sideways. */
async function fits(page: Page, name: string) {
  const { scroll, client, wide } = await page.evaluate(() => {
    const client = document.documentElement.clientWidth;
    const wide = Array.from(document.querySelectorAll("body *"))
      .filter((element) => {
        if (element.getBoundingClientRect().right <= client + 1) return false;
        const parent = element.parentElement;
        return !parent || parent.getBoundingClientRect().right <= client + 1;
      })
      .slice(0, 4)
      .map(
        (element) =>
          element.tagName.toLowerCase() +
          "." +
          String(element.getAttribute("class")).slice(0, 60),
      );
    return {
      scroll: document.documentElement.scrollWidth,
      client,
      wide,
    };
  });
  expect
    .soft(scroll, name + " scrolls sideways at 375 px: " + wide.join(" | "))
    .toBeLessThanOrEqual(client);
}

type Result = Awaited<ReturnType<AxeBuilder["analyze"]>>["violations"][number];

function describe(violations: Result[]) {
  return violations.map(
    (v) =>
      v.id +
      " (" +
      String(v.impact) +
      "): " +
      v.nodes
        .slice(0, 4)
        .map(
          (n) => n.target.join(" ") + " — " + n.failureSummary?.split("\n")[1],
        )
        .join(" ; "),
  );
}

type Options = {
  /** Theme × width combinations; default all four. */
  widths?: number[];
  /** Keep the current viewport (open overlays). */
  keepViewport?: boolean;
  /** Scope the scan to this selector (open overlays). */
  include?: string;
};

const debug = process.env.BIGIT_A11Y_DEBUG
  ? (...parts: unknown[]) => {
      console.log(new Date().toISOString().slice(11, 19), ...parts);
    }
  : () => undefined;

/**
 * Runs axe on the current page in light and dark, at each width; records and
 * soft-asserts zero violations, and that the page never scrolls sideways at
 * 375 px.
 */
async function audit(page: Page, name: string, options: Options = {}) {
  debug("audit", name);
  const widths = options.keepViewport
    ? [page.viewportSize()?.width ?? 1280]
    : (options.widths ?? [1280, 375]);
  const shotsDir = process.env.BIGIT_A11Y_SHOTS;
  for (const width of widths) {
    if (!options.keepViewport)
      await page.setViewportSize({ width, height: 900 });
    for (const scheme of ["light", "dark"] as const) {
      await theme(page, scheme);
      await settled(page);
      if (width <= 375) await fits(page, name);
      let builder = new AxeBuilder({ page }).withTags(TAGS);
      if (options.include) builder = builder.include(options.include);
      const { violations } = await builder.analyze();
      audited += 1;
      violationCount += violations.length;
      const report = process.env.BIGIT_A11Y_REPORT;
      if (report)
        appendFileSync(
          report,
          JSON.stringify({
            page: name,
            theme: scheme,
            width,
            violations: violations.map((v) => ({
              rule: v.id,
              impact: v.impact,
              tags: v.tags,
              nodes: v.nodes.map((n) => n.target.join(" ")),
            })),
          }) + "\n",
        );
      expect
        .soft(
          describe(violations),
          name + " · " + scheme + " · " + String(width) + " px",
        )
        .toEqual([]);
      if (shotsDir) {
        mkdirSync(shotsDir, { recursive: true });
        await page.screenshot({
          path: join(
            shotsDir,
            name.replace(/[^a-z0-9-]+/gi, "_") +
              "-" +
              scheme +
              "-" +
              String(width) +
              ".png",
          ),
          fullPage: !options.keepViewport,
        });
      }
    }
  }
  await theme(page, "light");
  if (!options.keepViewport)
    await page.setViewportSize({ width: 1280, height: 900 });
}

async function visit(page: Page, path: string, name = path) {
  const response = await page.goto(path);
  expect.soft(response?.status(), "HTTP status of " + path).toBeLessThan(400);
  await expect(page.locator("main")).toBeVisible();
  await audit(page, name);
}

type Seed = {
  base: string;
  api: string;
  groupPath: string;
  namespaceId: number;
  emptyBase: string;
  projectId: number;
  issueIid: number;
  mrIid: number;
  pipelineId: number;
  jobId: number;
  commitSha: string;
  wikiSlug: string;
  snippetId: number;
  boardId: number;
  packageId?: number;
  milestoneId: number;
};

let page: Page;
let guest: Page;
let seed: Seed;
let base: string;
let api: string;
let groupPath: string;
let emptyBase: string;
let projectId: number;
let issueIid: number;
let mrIid: number;
let pipelineId: number;
let jobId: number;
let commitSha: string;
let wikiSlug: string;
let snippetId: number;
let boardId: number;
let packageId: number | undefined;
let milestoneId: number;
let namespaceId: number;
const errors: string[] = [];

/**
 * The seeded workspace is shared by the workers of one run (Playwright starts
 * a new worker after a failed test): ids and paths only, no credentials.
 */
const SEED_FILE = join(
  tmpdir(),
  "bigit-a11y-" + String(process.ppid) + ".json",
);

async function createSeed(
  s: Awaited<ReturnType<typeof setup>>,
  guestId: number,
): Promise<Seed> {
  const { page, api } = s;
  const projectId = s.project.id;
  // Content for the populated project.
  const label = await call<Schema["Label"]>(page, "POST", api + "/labels", {
    name: "bug",
    color: "#dc2626",
    description: "Something is broken",
  } satisfies Schema["CreateLabel"]);
  const milestone = await call<Schema["Milestone"]>(
    page,
    "POST",
    api + "/milestones",
    { title: "1.0" } satisfies Schema["CreateMilestone"],
  );
  const milestoneId = milestone.id;
  const issue = await call<Schema["Issue"]>(page, "POST", api + "/issues", {
    title: "Sign-in page is slow",
    description:
      "Steps:\n\n1. Open `/login`\n2. Wait\n\n- [ ] measure\n- [x] report",
    labels: ["bug"],
    milestone_id: milestone.id,
  } satisfies Schema["CreateIssue"]);
  const issueIid = issue.iid;
  await call(page, "POST", api + "/issues/" + String(issue.iid) + "/notes", {
    body: "I can reproduce this. See **the logs**.",
  } satisfies Schema["NoteBody"]);
  await call(
    page,
    "POST",
    api + "/repository/files/" + encodeURIComponent(".bigit-ci.yml"),
    {
      branch: "main",
      commit_message: "Add CI",
      // A tag no runner has: the job stays pending and the audit stays cheap.
      content:
        "stages: [build, test]\nbuild:\n  stage: build\n  tags: [a11y-nobody]\n  script: [echo build]\ntest:\n  stage: test\n  tags: [a11y-nobody]\n  needs: [build]\n  script: [echo test]\n",
    } satisfies Schema["CreateFile"],
  );
  await call(page, "POST", api + "/repository/branches", {
    name: "feature",
    ref_name: "main",
  } satisfies Schema["CreateRef"]);
  await call(
    page,
    "POST",
    api + "/repository/files/" + encodeURIComponent("src/app.ts"),
    {
      branch: "feature",
      commit_message: "Add the app",
      content:
        "export function greet(name: string) {\n  return `Hello, ${name}`;\n}\n",
    } satisfies Schema["CreateFile"],
  );
  const mr = await call<Schema["MergeRequest"]>(
    page,
    "POST",
    api + "/merge_requests",
    {
      source_branch: "feature",
      target_branch: "main",
      title: "Add the app",
      description: "Closes #" + String(issue.iid),
    } satisfies Schema["CreateMergeRequest"],
  );
  const mrIid = mr.iid;
  await call(
    page,
    "POST",
    api + "/merge_requests/" + String(mr.iid) + "/notes",
    {
      body: "Looks good to me.",
    } satisfies Schema["NoteBody"],
  );
  const pipeline = await call<Schema["Pipeline"]>(
    page,
    "POST",
    api + "/pipeline",
    { ref: "main" } satisfies Schema["CreatePipeline"],
    201,
  );
  const pipelineId = pipeline.id;
  const commitSha = pipeline.sha;
  const jobs = await call<Schema["Job"][]>(
    page,
    "GET",
    api + "/pipelines/" + String(pipeline.id) + "/jobs",
  );
  const jobId = jobs[0].id;
  const wiki = await call<Schema["WikiPage"]>(page, "POST", api + "/wikis", {
    title: "Setup guide",
    content: "# Setup\n\nInstall the tools, then run `make`.",
  } satisfies Schema["CreateWikiPage"]);
  const wikiSlug = wiki.slug;
  const snippet = await call<Schema["Snippet"]>(
    page,
    "POST",
    api + "/snippets",
    {
      title: "Deploy script",
      visibility: "private",
      files: [{ file_path: "deploy.sh", content: "#!/bin/sh\necho deploy\n" }],
    } satisfies Schema["CreateSnippet"],
  );
  const snippetId = snippet.id;
  await call(page, "POST", api + "/releases", {
    tag_name: "v1.0.0",
    ref: "main",
    name: "First release",
    description: "The **first** one.",
  } satisfies Schema["CreateRelease"]);
  const board = await call<Schema["Board"]>(page, "POST", api + "/boards", {
    name: "Development",
  } satisfies Schema["CreateBoard"]);
  const boardId = board.id;
  await call(page, "POST", api + "/boards/" + String(board.id) + "/lists", {
    label_id: label.id,
  } satisfies Schema["CreateBoardList"]);
  const token = personalToken(["write_package"]);
  const uploaded = await confidential("Generic upload", () =>
    fetch(
      "http://127.0.0.1:8080/api/v1/projects/" +
        String(projectId) +
        "/packages/generic/tool/1.0.0/tool.txt",
      { method: "PUT", headers: { "PRIVATE-TOKEN": token }, body: "tool\n" },
    ),
  );
  expect(uploaded.status).toBe(201);
  const packages = await call<Schema["Package"][]>(
    page,
    "GET",
    api + "/packages",
  );
  const packageId = packages.at(0)?.id;
  // The empty project, and the second pooled account as a Guest of both.
  const empty = await call<Schema["Project"]>(page, "POST", "/projects", {
    name: "Empty",
    path: "empty",
    visibility: "private",
    namespace_id: s.group.namespace_id,
    initialize_with_readme: false,
  } satisfies Schema["CreateProject"]);
  await call<Schema["Group"]>(page, "POST", "/groups", {
    name: "Platform",
    path: "platform",
    parent_id: s.group.id,
  } satisfies Schema["CreateGroup"]);
  for (const id of [projectId, empty.id])
    await call(page, "POST", "/projects/" + String(id) + "/members", {
      user_id: guestId,
      access_level: 10,
    } satisfies Schema["AddMember"]);
  return {
    base: s.base,
    api,
    groupPath: "/" + s.group.full_path,
    namespaceId: s.group.namespace_id,
    emptyBase: "/" + empty.full_path,
    projectId,
    issueIid,
    mrIid,
    pipelineId,
    jobId,
    commitSha,
    wikiSlug,
    snippetId,
    boardId,
    packageId,
    milestoneId,
  };
}

/** Signs in, retrying when a slow dev stack misses the session check. */
async function session(
  browser: Browser,
  baseURL: string,
  person: ReturnType<typeof pool>[number],
): Promise<Page> {
  for (let attempt = 1; ; attempt++)
    try {
      return await signedIn(browser, baseURL, person, "light");
    } catch (error) {
      if (attempt === 3) throw error;
      debug("sign-in check timed out, retrying");
    }
}

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(300000);
  const [owner, other] = pool();
  guest = await session(browser, String(baseURL), other);
  if (existsSync(SEED_FILE)) {
    debug("reusing the seeded workspace");
    seed = JSON.parse(readFileSync(SEED_FILE, "utf8")) as Seed;
    page = await session(browser, String(baseURL), owner);
  } else {
    debug("seeding");
    const s = await setup(browser, baseURL, "A11y");
    page = s.page;
    const me = await call<Schema["User"]>(guest, "GET", "/user");
    seed = await createSeed(s, me.id);
    writeFileSync(SEED_FILE, JSON.stringify(seed));
    debug("seeded");
  }
  ({
    base,
    api,
    groupPath,
    namespaceId,
    emptyBase,
    projectId,
    issueIid,
    mrIid,
    pipelineId,
    jobId,
    commitSha,
    wikiSlug,
    snippetId,
    boardId,
    packageId,
    milestoneId,
  } = seed);
  page.on("pageerror", (error) =>
    errors.push(page.url() + " " + error.message),
  );
  if (process.env.BIGIT_A11Y_DEBUG) {
    // Name slow requests, to tell a slow stack from a slow page.
    page.on("requestfinished", (request) => {
      const time = request.timing().responseEnd;
      if (time > 5000)
        debug("slow request", String(Math.round(time)), request.url());
    });
    page.on("requestfailed", (request) => {
      debug("failed request", request.url(), request.failure()?.errorText);
    });
  }
});

test.afterAll(async () => {
  console.log(
    "a11y (this worker): " +
      String(audited) +
      " scans, " +
      String(violationCount) +
      " violations",
  );
  await guest?.context().close();
  await page?.context().close();
});

test("signed-out pages", async ({ browser, baseURL }) => {
  const context = await browser.newContext({ baseURL });
  const anonymous = await context.newPage();
  // The help pages need a session: signed out they lead to the sign-in page.
  for (const path of ["/login", "/password/reset", "/-/help"]) {
    await anonymous.goto(path);
    await expect(anonymous.locator("main")).toBeVisible();
    await expect(anonymous.locator("h1").first()).toBeVisible();
    await audit(anonymous, "signed-out " + path);
  }
  await anonymous.goto("/invite/not-a-real-token");
  await audit(anonymous, "signed-out invitation (invalid)");
  await context.close();
});

test("dashboard, explore, search and to-dos", async () => {
  await visit(page, "/", "dashboard");
  await visit(page, "/-/help", "help");
  await visit(page, "/-/help/keyboard-shortcuts", "help article");
  await visit(page, "/explore", "explore");
  await visit(page, "/explore/snippets", "explore snippets");
  await visit(page, "/dashboard/todos", "to-dos");
  await visit(page, "/dashboard/todos?state=done", "to-dos done");
  await visit(page, "/search?search=app&scope=projects", "search projects");
  await visit(
    page,
    "/search?search=greet&scope=issues&project_id=" + String(projectId),
    "search issues in project",
  );
  await visit(page, "/-/snippets", "your snippets");
  await visit(page, "/-/snippets/new", "new personal snippet");
  await visit(page, "/groups/new", "new group");
  await visit(page, "/groups/restore", "restore group");
  await visit(page, "/projects/new", "new project");
  await visit(page, "/projects/restore", "restore project");
  await visit(page, "/projects/import", "import project");
});

test("profile and user settings", async () => {
  await visit(page, "/-/profile", "profile");
  for (const tab of [
    "account",
    "password",
    "security",
    "tokens",
    "ssh-keys",
    "gpg-keys",
    "notifications",
    "appearance",
    "sessions",
  ])
    await visit(page, "/-/profile/" + tab, "profile " + tab);
});

test("group pages", async () => {
  // The populated overview: "Subgroups and projects" with a subgroup and projects.
  await page.goto(groupPath);
  await expect(
    page
      .getByRole("list", { name: "Subgroups and projects" })
      .getByRole("link"),
  ).not.toHaveCount(0);
  await audit(page, "group overview");
  for (const sub of [
    "issues",
    "merge_requests",
    "labels",
    "milestones",
    "boards",
    "settings/members",
    "settings/general",
    "settings/ci_cd",
    "settings/registry",
    "settings/webhooks",
  ])
    await visit(page, groupPath + "/-/" + sub, "group " + sub);
  await expandAll(page, groupPath + "/-/settings/general");
  await audit(page, "group general settings expanded");
});

/** Opens a settings page with every Expand block open. */
async function expandAll(page: Page, path: string) {
  await page.goto(path);
  const expand = page
    .getByRole("main")
    .getByRole("button", { name: /^Expand / });
  await expect(expand.first()).toBeVisible();
  while ((await expand.count()) > 0) await expand.first().click();
}

test("project repository pages", async () => {
  await visit(page, base, "project overview");
  await visit(page, base + "/-/tree/main", "tree");
  await visit(page, base + "/-/tree/feature/src", "tree subdirectory");
  await visit(page, base + "/-/blob/main/README.md", "blob markdown");
  await visit(page, base + "/-/blob/feature/src/app.ts", "blob code");
  await visit(page, base + "/-/blame/feature/src/app.ts", "blame");
  await visit(page, base + "/-/commits/main", "commits");
  // Commit rows show the author's avatar, or initials for an unmatched Git identity.
  await expect(page.locator("main [data-avatar]").first()).toBeVisible();
  await visit(page, base + "/-/commit/" + commitSha, "commit");
  await visit(page, base + "/-/branches", "branches");
  await visit(page, base + "/-/tags", "tags");
  await visit(page, base + "/-/compare/main...feature", "compare");
  await visit(page, base + "/-/edit/main/README.md", "web editor edit");
  await visit(page, base + "/-/new/main", "web editor new file");
});

test("project planning pages", async () => {
  await visit(page, base + "/-/issues", "issues");
  await visit(page, base + "/-/issues/" + String(issueIid), "issue");
  await visit(page, base + "/-/issues/new", "new issue");
  await visit(page, base + "/-/labels", "labels");
  await visit(page, base + "/-/milestones", "milestones");
  await visit(page, base + "/-/milestones/" + String(milestoneId), "milestone");
  await visit(page, base + "/-/boards/" + String(boardId), "board");
  await visit(page, base + "/-/wikis/" + wikiSlug, "wiki page");
  await visit(page, base + "/-/wikis/pages", "wiki pages");
  await visit(page, base + "/-/wikis/new", "wiki new");
  await visit(page, base + "/-/wikis/" + wikiSlug + "/edit", "wiki edit");
  await visit(page, base + "/-/wikis/" + wikiSlug + "/history", "wiki history");
  await visit(page, base + "/-/wikis/git_access", "wiki git access");
});

test("merge request pages", async () => {
  const mr = base + "/-/merge_requests/" + String(mrIid);
  await visit(page, base + "/-/merge_requests", "merge requests");
  await visit(page, mr, "merge request overview");
  await visit(page, mr + "/commits", "merge request commits");
  await visit(page, mr + "/diffs", "merge request changes");
  await visit(page, mr + "/pipelines", "merge request pipelines");
  await visit(
    page,
    base +
      "/-/merge_requests/new?merge_request%5Bsource_branch%5D=feature&merge_request%5Btarget_branch%5D=main",
    "new merge request",
  );
});

test("CI/CD pages", async () => {
  const pipeline = base + "/-/pipelines/" + String(pipelineId);
  await visit(page, base + "/-/pipelines", "pipelines");
  await visit(page, pipeline, "pipeline");
  await visit(page, pipeline + "/builds", "pipeline jobs");
  await visit(page, pipeline + "/failures", "pipeline failures");
  await visit(page, base + "/-/jobs/" + String(jobId), "job");
  await visit(page, base + "/-/pipelines/new", "new pipeline");
  await visit(page, base + "/-/pipeline_schedules", "pipeline schedules");
  await visit(page, base + "/-/pipeline_schedules/new", "new schedule");
  await visit(page, base + "/-/ci/editor", "pipeline editor");
  await visit(page, base + "/-/ci/lint", "CI lint");
});

test("snippets, releases, registry and packages", async () => {
  await visit(page, base + "/-/snippets", "project snippets");
  await visit(page, base + "/-/snippets/" + String(snippetId), "snippet");
  await visit(page, base + "/-/snippets/new", "new project snippet");
  await visit(page, base + "/-/releases", "releases");
  await visit(page, base + "/-/releases/v1.0.0", "release");
  await visit(page, base + "/-/releases/v1.0.0/edit", "edit release");
  await visit(page, base + "/-/releases/new", "new release");
  await visit(page, base + "/-/container_registry", "container registry");
  await visit(page, base + "/-/packages", "packages");
  if (packageId !== undefined)
    await visit(page, base + "/-/packages/" + String(packageId), "package");
  await visit(page, base + "/-/ai/tasks", "AI tasks");
});

test("project settings", async () => {
  for (const sub of [
    "general",
    "members",
    "repository",
    "merge_requests",
    "ci_cd",
    "registry",
    "webhooks",
    "access_tokens",
    "mirroring",
    "ai",
  ])
    await visit(page, base + "/-/settings/" + sub, "settings " + sub);
  await visit(page, base + "/-/settings/webhooks", "webhooks");
  for (const sub of ["general", "repository"]) {
    await expandAll(page, base + "/-/settings/" + sub);
    await audit(page, "settings " + sub + " expanded");
  }
});

test("empty states, with the primary action only for those who may", async () => {
  const lists: [string, string, RegExp | undefined][] = [
    ["", "empty project", undefined],
    ["/-/issues", "empty issues", /new issue/i],
    ["/-/merge_requests", "empty merge requests", /new merge request/i],
    ["/-/pipelines", "empty pipelines", undefined],
    ["/-/boards", "empty boards", undefined],
    ["/-/wikis", "empty wiki", /create (your first )?page/i],
    ["/-/snippets", "empty snippets", /new snippet/i],
    ["/-/releases", "empty releases", /create a new release/i],
    ["/-/container_registry", "empty registry", undefined],
    ["/-/packages", "empty packages", undefined],
    ["/-/milestones", "empty milestones", /new milestone/i],
    ["/-/labels", "empty labels", /new label/i],
    ["/-/branches", "empty branches", undefined],
  ];
  for (const [sub, name, action] of lists) {
    await visit(page, emptyBase + sub, name);
    if (action) {
      await expect(
        page
          .locator("main")
          .getByRole("link", { name: action })
          .or(page.locator("main").getByRole("button", { name: action }))
          .first(),
        name + ": primary action for the owner",
      ).toBeVisible();
    }
  }
  // A Guest may not create merge requests, snippets, releases, wiki pages,
  // milestones or labels: the empty state shows no such action.
  for (const [sub, name, action] of lists) {
    if (!action || /issue/i.test(String(action))) continue;
    await guest.goto(emptyBase + sub);
    await settled(guest);
    await expect(
      guest.locator("main").getByRole("link", { name: action }),
      name + ": no primary action for a Guest",
    ).toHaveCount(0);
    await expect(
      guest.locator("main").getByRole("button", { name: action }),
    ).toHaveCount(0);
  }
  await guest.goto(emptyBase + "/-/issues");
  await audit(guest, "empty issues as Guest");
});

test("admin pages (sudo)", async ({ browser, baseURL }) => {
  const [owner] = pool();
  const admin = await signedIn(browser, String(baseURL), owner, "light", true);
  // Without sudo, an admin page asks for the password again. A fresh sign-in is still
  // inside its sudo window, so the page is shown an account whose window has ended.
  const account = "**/api/v1/user";
  await admin.route(account, async (route) => {
    const response = await route.fetch();
    const body = (await response.json()) as Record<string, unknown>;
    delete body.sudo_expires_at;
    await route.fulfill({ response, json: body });
  });
  await admin.goto("/-/admin/users");
  await expect(
    admin
      .locator("main")
      .getByLabel(/password/i)
      .first(),
  ).toBeVisible();
  await audit(admin, "admin sudo prompt");
  await admin.unroute(account);
  await confidential("Sudo", () =>
    call(admin, "POST", "/auth/sudo", { password: owner.password }, 204),
  );
  for (const sub of [
    "users",
    "users/new",
    "users/" + owner.username,
    "users/" + owner.username + "/edit",
    "settings",
    "settings/network",
    "audit",
    "runners",
    "ci_cd",
    "ai",
    "registry",
  ])
    await visit(admin, "/-/admin/" + sub, "admin " + sub);
  await admin.context().close();
});

test("open states: palette, shortcuts, menu, ref selector, dialog, toast", async () => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto(base);
  await settled(page);
  // Command palette.
  await page.keyboard.press("Control+k");
  const palette = page.getByRole("dialog");
  await expect(palette).toBeVisible();
  await page.keyboard.type("iss");
  await audit(page, "command palette", { keepViewport: true });
  await page.keyboard.press("Escape");
  await expect(palette).toHaveCount(0);
  // Shortcuts dialog.
  await page.locator("body").click({ position: { x: 5, y: 300 } });
  await page.keyboard.press("Shift+?");
  await expect(
    page.getByRole("dialog", { name: /keyboard shortcuts/i }),
  ).toBeVisible();
  await audit(page, "shortcuts dialog", { keepViewport: true });
  await page.keyboard.press("Escape");
  // Dropdown menu.
  const [owner] = pool();
  const menuButton = page.getByRole("button", {
    name: "User menu for @" + owner.username,
  });
  await menuButton.click();
  await expect(page.getByRole("menu")).toBeVisible();
  await audit(page, "user menu", { keepViewport: true });
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  await expect(menuButton).toBeFocused();
  // Ref selector dropdown of the repository pages, wide and on a phone.
  await page.goto(base + "/-/tree/main");
  await settled(page);
  for (const width of [1280, 375]) {
    await page.setViewportSize({ width, height: 900 });
    const search = await openRefSelector(page, "Switch branch or tag");
    await search.fill("ma");
    await expect(
      page.getByRole("option", { name: /^main( |$)/ }),
    ).toBeVisible();
    await audit(page, "ref selector " + String(width), { keepViewport: true });
    await page.keyboard.press("Escape");
    await expect(search).toHaveCount(0);
    await expect(refSelector(page, "Switch branch or tag")).toBeFocused();
  }
  // User picker (Add member): the list is open before anything is typed, at
  // desktop and phone widths, and Escape closes it with focus kept.
  for (const width of [1280, 375]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto(base + "/-/settings/members");
    await settled(page);
    const picker = await openUserPicker(page, "User");
    await audit(page, "user picker · " + String(width) + " px", {
      keepViewport: true,
    });
    await picker.field.press("Escape");
    await expect(picker.field).toHaveAttribute("aria-expanded", "false");
    await expect(picker.field).toBeFocused();
  }
  await page.setViewportSize({ width: 1280, height: 900 });
  // Modal dialog and toast: add a CI/CD variable.
  await page.goto(base + "/-/settings/ci_cd#variables");
  await settled(page);
  const add = page.getByRole("button", { name: "Add variable" }).first();
  await add.click();
  const dialog = page.getByRole("dialog", { name: "Add variable" });
  await expect(dialog).toBeVisible();
  await audit(page, "modal dialog", { keepViewport: true });
  await dialog
    .getByLabel("Key")
    .fill("A11Y_" + randomBytes(3).toString("hex").toUpperCase());
  await dialog.getByLabel("Value").fill("value-for-the-audit");
  await dialog.getByRole("button", { name: "Add variable" }).click();
  await expect(page.locator("[data-sonner-toast]").first()).toBeVisible();
  await audit(page, "toast", { keepViewport: true });
});

test("keyboard: overlays close on Escape and return focus", async () => {
  await page.goto(base + "/-/boards/" + String(boardId));
  await settled(page);
  // Board cards can be moved without a pointer.
  const card = page
    .getByRole("listitem")
    .filter({ hasText: "Sign-in page is slow" })
    .first();
  await expect(card.getByRole("button", { name: /move/i })).toBeVisible();
  // Escape closes the palette and focus returns to the trigger.
  const trigger = page.getByRole("button", { name: /^Commands/ });
  await trigger.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(trigger).toBeFocused();
  // The ref selector: arrow key opens it, typing searches, Enter switches the
  // ref and keeps the view.
  await page.goto(base + "/-/commits/main");
  await settled(page);
  await refSelector(page, "Switch branch or tag").focus();
  await page.keyboard.press("ArrowDown");
  const refSearch = page.getByRole("combobox", { name: /^Search branches/ });
  await expect(refSearch).toBeFocused();
  await page.keyboard.type("feature");
  await expect(refSearch).toHaveAttribute("aria-activedescendant", /option/);
  await page.keyboard.press("Enter");
  await page.waitForURL(base + "/-/commits/feature");
  // The skip link is the first stop and moves focus to the content.
  await page.goto(base);
  await settled(page);
  await page.keyboard.press("Tab");
  const skip = page.getByRole("link", { name: "Skip to content" });
  await expect(skip).toBeFocused();
  await expect(skip).toBeVisible();
  // The pipeline editor does not trap the keyboard: Escape then Tab leaves.
  await page.goto(base + "/-/ci/editor");
  await settled(page);
  const content = page.locator(".cm-content").first();
  await content.click();
  await page.keyboard.press("Escape");
  await page.keyboard.press("Tab");
  await expect(content).not.toBeFocused();
});

test("API failures show a message with a retry", async () => {
  const cases: [string, string, string][] = [
    [base + "/-/issues", "**/api/v1/projects/*/issues?*", "issues list"],
    [
      base + "/-/merge_requests/" + String(mrIid),
      "**/api/v1/projects/*/merge_requests/" + String(mrIid),
      "merge request",
    ],
    [base + "/-/pipelines", "**/api/v1/projects/*/pipelines?*", "pipelines"],
    [
      base + "/-/container_registry",
      "**/api/v1/projects/*/registry/repositories*",
      "registry",
    ],
    ["/search?search=app&scope=projects", "**/api/v1/search?*", "search"],
  ];
  for (const [path, pattern, name] of cases) {
    let failing = true;
    await page.route(pattern, (route) =>
      failing
        ? route.fulfill({
            status: 500,
            contentType: "application/problem+json",
            body: JSON.stringify({
              status: 500,
              title: "Internal Server Error",
            }),
          })
        : route.continue(),
    );
    await page.goto(path);
    const retry = page
      .locator("main")
      .getByRole("button", { name: "Try again" });
    await expect(retry, name + " offers a retry").toBeVisible();
    await expect(page.locator("main").getByRole("alert").first()).toBeVisible();
    await audit(page, "failure " + name, { widths: [1280] });
    failing = false;
    await retry.click();
    await expect(retry, name + " recovers on retry").toHaveCount(0);
    await page.unroute(pattern);
  }
});

test("hidden resources read the same as nonexistent ones", async () => {
  // The Guest is not a member of the group's other projects; make one.
  const hidden = await call<Schema["Project"]>(page, "POST", "/projects", {
    name: "Secret",
    path: "secret-" + randomBytes(3).toString("hex"),
    visibility: "private",
    namespace_id: namespaceId,
    initialize_with_readme: true,
  } satisfies Schema["CreateProject"]);
  const text = async (path: string) => {
    const response = await guest.goto(path);
    await settled(guest);
    return {
      status: response?.status(),
      text: (await guest.locator("main").innerText()).trim(),
    };
  };
  const secret = await text("/" + hidden.full_path + "/-/issues");
  const missing = await text(
    "/" + hidden.full_path.replace(/secret-/, "missing-") + "/-/issues",
  );
  expect(secret.text).toBe(missing.text);
  expect(secret.status).toBe(missing.status);
  await audit(guest, "not found");
});

test("no uncaught page errors", () => {
  expect(errors).toEqual([]);
});
