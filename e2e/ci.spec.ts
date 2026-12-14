import { spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import type { Account } from "./account";
import { gitClient, mutate, origin } from "./git-client";
import { pool, signedIn } from "./pool";

type Schema = components["schemas"];

/**
 * The M4 gate (docs/ROADMAP.md): a push runs a three-stage pipeline with a
 * service and artifacts on a real runner, a masked secret is hidden in the
 * log, "merge when pipeline succeeds" merges a merge request, and a pipeline
 * schedule fires on its own.
 *
 * It needs the development runner (Docker-in-Docker), which is not part of the
 * default stack:
 *
 *   docker compose -f deploy/docker-compose.dev.yml --profile ci up -d --build
 *   BIGIT_E2E_RUNNER=1 pnpm -C e2e exec playwright test ci.spec.ts
 *
 * Setup goes through the API from the signed-in page (the same requests the
 * UI makes); assertions read API state and the raw job logs, so assertions on
 * the CI pages can be added next to them. Jobs carry the `docker` tag, which
 * only the development runner has.
 */
const enabled = process.env.BIGIT_E2E_RUNNER === "1";
test.skip(
  !enabled,
  "Needs the development CI runner: start the stack with `--profile ci` and set BIGIT_E2E_RUNNER=1",
);
test.describe.configure({ mode: "serial" });

const compose = resolve(__dirname, "../deploy/docker-compose.dev.yml");
const ALPINE =
  "alpine:3.21@sha256:bc21487101ae47172509130ee1092cc273a831968d64b617776d1f69c81e42ab";
const NGINX =
  "nginxinc/nginx-unprivileged:1.29-alpine@sha256:0c79d56aee561a1d81c63f00eee5fb5fe29279560cdc55e91425133104c7fbe6";
const PIPELINE_TIMEOUT = 300_000;
const FINISHED = ["success", "failed", "canceled", "skipped"];

const CONFIG = `stages: [build, test, deploy]
default:
  image: ${ALPINE}
  tags: [docker]
variables:
  GREETING: hello from bigit
build:
  stage: build
  script:
    - echo "uid=$(id -u) gid=$(id -g)"
    - echo "secret=$DEPLOY_SECRET"
    - test -f "$SETTINGS_FILE"
    - echo "file variable says $(cat "$SETTINGS_FILE")"
    - mkdir -p out cache
    - echo "$GREETING $CI_COMMIT_SHORT_SHA" > out/app.txt
    - echo "cached by job $CI_JOB_ID" > cache/stamp.txt
  after_script:
    - echo "after_script ran as uid $(id -u)"
  cache:
    key: e2e-$CI_COMMIT_REF_SLUG
    paths: [cache/]
  artifacts:
    paths: [out/]
    expire_in: 1 day
test:
  stage: test
  needs: [build]
  services:
    - name: ${NGINX}
      alias: web
  cache:
    key: e2e-$CI_COMMIT_REF_SLUG
    paths: [cache/]
    policy: pull
  script:
    - echo "artifact says $(cat out/app.txt)"
    - echo "cache says $(cat cache/stamp.txt)"
    - wget -q -O - http://web:8080/ | grep -o "Welcome to nginx"
    - echo "service web reached"
deploy:
  stage: deploy
  dependencies: [build]
  script:
    - echo "deployed $(cat out/app.txt)"
release:
  stage: deploy
  when: manual
  script:
    - echo released
`;

let author: Account;
let page: Page;
let project: Schema["Project"];
let api: string;
let root: string;
let git: ReturnType<typeof gitClient>;
let schedule: Schema["PipelineSchedule"] | undefined;
const secret = "bigit-" + randomBytes(12).toString("hex");
const settings = "settings-" + randomBytes(6).toString("hex");

async function get<T>(endpoint: string): Promise<T> {
  const response = await page.request.get("/api/v1" + endpoint);
  expect(response.status(), "GET " + endpoint).toBe(200);
  return response.json();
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

async function pipelinesFor(sha: string) {
  return get<Schema["Pipeline"][]>(
    api + "/pipelines?sha=" + sha + "&per_page=100",
  );
}

/** The first pipeline for `sha` (and `source`), once it exists. */
async function pipelineFor(sha: string, source = "push") {
  let found: Schema["Pipeline"] | undefined;
  await expect
    .poll(
      async () => {
        found = (await pipelinesFor(sha)).find((p) => p.source === source);
        return found?.id;
      },
      { timeout: 60_000, message: "pipeline for " + sha },
    )
    .toBeDefined();
  return found as Schema["Pipeline"];
}

async function finished(id: number) {
  let pipeline: Schema["Pipeline"] | undefined;
  await expect
    .poll(
      async () => {
        pipeline = await get<Schema["Pipeline"]>(api + "/pipelines/" + id);
        return pipeline.status;
      },
      {
        timeout: PIPELINE_TIMEOUT,
        intervals: [1000, 2000, 3000],
        message: "pipeline " + id + " finishes",
      },
    )
    .toMatch(new RegExp("^(" + FINISHED.join("|") + ")$"));
  return pipeline as Schema["Pipeline"];
}

async function jobs(pipeline: number) {
  const list = await get<Schema["Job"][]>(
    api + "/pipelines/" + pipeline + "/jobs",
  );
  return (name: string) => {
    const job = list.find((j) => j.name === name);
    expect(job, "job " + name).toBeDefined();
    return job as Schema["Job"];
  };
}

/** The complete raw log of a job. */
async function trace(job: number) {
  let text = "";
  let offset = 0;
  for (;;) {
    const part = await get<Schema["JobTrace"]>(
      api + "/jobs/" + job + "/trace?offset=" + offset + "&limit=1048576",
    );
    text += part.content;
    if (part.next_offset >= part.size) return text;
    offset = part.next_offset;
  }
}

/** Runs `docker` inside the runner's own daemon (never the host's). */
function dind(args: string[]) {
  const result = spawnSync(
    "docker",
    [
      "compose",
      "-f",
      compose,
      "--profile",
      "ci",
      "exec",
      "-T",
      "runner-docker",
      "docker",
      ...args,
    ],
    { encoding: "utf8", timeout: 30_000 },
  );
  expect(result.status, "docker " + args.join(" ")).toBe(0);
  return result.stdout.trim();
}

/** Asserts that `a` ended before `b` started. */
function ranBefore(a: Schema["Job"], b: Schema["Job"]) {
  expect(a.finished_at && b.started_at).toBeTruthy();
  expect(Date.parse(a.finished_at as string)).toBeLessThanOrEqual(
    Date.parse(b.started_at as string),
  );
}

async function expectGreenRun(pipeline: Schema["Pipeline"], sha: string) {
  const done = await finished(pipeline.id);
  if (done.status !== "success") {
    // Show why: each job's status and the end of its log (the test secret redacted).
    const list = await get<Schema["Job"][]>(
      api + "/pipelines/" + pipeline.id + "/jobs",
    );
    const details = [];
    for (const j of list) {
      const log = j.trace_size > 0 ? (await trace(j.id)).slice(-3000) : "";
      details.push(
        [j.name, j.status, j.failure_reason ?? ""].join(" ") +
          "\n" +
          log.replaceAll(secret, "<secret>"),
      );
    }
    throw new Error(
      "pipeline " + pipeline.id + " " + done.status + "\n" + details.join("\n"),
    );
  }
  const detail = await get<Schema["Pipeline"]>(
    api + "/pipelines/" + pipeline.id,
  );
  expect(detail.stages?.map((s) => [s.name, s.status])).toEqual([
    ["build", "success"],
    ["test", "success"],
    ["deploy", "success"],
  ]);
  const job = await jobs(pipeline.id);
  const [build, check, deploy, release] = [
    job("build"),
    job("test"),
    job("deploy"),
    job("release"),
  ];
  expect([build, check, deploy].map((j) => j.status)).toEqual([
    "success",
    "success",
    "success",
  ]);
  // The manual job waits; it does not hold the pipeline back.
  expect(release.status).toBe("manual");
  ranBefore(build, check);
  ranBefore(check, deploy);
  for (const j of [build, check, deploy]) {
    expect(j.runner?.description).toContain("development runner");
    expect(j.pipeline.sha).toBe(sha);
  }
  return { build, check, deploy };
}

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120_000);
  if (baseURL !== origin) throw new Error("The CI gate needs local Compose");
  [author] = pool();
  page = await signedIn(browser, baseURL, author);
  const suffix = randomBytes(5).toString("hex");
  const group = await mutate<Schema["Group"]>(page, "/groups", {
    name: "CI " + suffix,
    path: "ci-" + suffix,
  } satisfies Schema["CreateGroup"]);
  project = await mutate<Schema["Project"]>(page, "/projects", {
    name: "Pipelines",
    path: "pipelines",
    visibility: "private",
    namespace_id: group.namespace_id,
    initialize_with_readme: true,
  } satisfies Schema["CreateProject"]);
  api = "/projects/" + String(project.id);
  const masked = await mutate<Schema["CiVariable"]>(
    page,
    api + "/variables",
    {
      key: "DEPLOY_SECRET",
      value: secret,
      masked: true,
    } satisfies Schema["CiVariableInput"],
    "POST",
    201,
  );
  expect(masked.masked).toBe(true);
  await mutate(
    page,
    api + "/variables",
    {
      key: "SETTINGS_FILE",
      value: settings,
      variable_type: "file",
    } satisfies Schema["CiVariableInput"],
    "POST",
    201,
  );
  const issued = await mutate<Schema["IssuedToken"]>(page, "/user/tokens", {
    name: "CI pushes " + suffix,
    scopes: ["read_repository", "write_repository"],
    expires_at: new Date(Date.now() + 3600000).toISOString(),
  } satisfies Schema["CreateToken"]);
  root = mkdtempSync(join(tmpdir(), "bigit-ci-"));
  git = gitClient(root, author.username, issued.token);
  git("", [
    "clone",
    "https://localhost:8443/" + project.full_path + ".git",
    "https",
  ]);
});

test.afterAll(async () => {
  // Never leave an every-minute schedule behind.
  if (schedule && page)
    await mutate(
      page,
      api + "/pipeline_schedules/" + schedule.id,
      {},
      "DELETE",
      204,
    );
  if (root) rmSync(root, { recursive: true, force: true });
  await page?.context().close();
});

test("a push runs a three-stage pipeline with a service, artifacts and a cache on the real runner", async () => {
  test.setTimeout(PIPELINE_TIMEOUT + 60_000);
  writeFileSync(join(root, "https", ".bigit-ci.yml"), CONFIG);
  const sha = commit("Add the CI configuration");
  git("https", ["push", "origin", "main"]);
  const pipeline = await pipelineFor(sha);
  expect(pipeline.ref).toBe("main");
  const { build, check, deploy } = await expectGreenRun(pipeline, sha);

  const buildLog = await trace(build.id);
  // The script ran as the unprivileged default user, never root.
  expect(buildLog).toContain("uid=1000 gid=1000");
  expect(buildLog).toContain("after_script ran as uid 1000");
  // The runner masks the secret before the log leaves it.
  expect(buildLog).toContain("secret=[MASKED]");
  expect(buildLog).not.toContain(secret);
  expect(buildLog).toContain("file variable says " + settings);

  // The artifact exists and its tree lists the file.
  expect(build.artifacts_file?.size).toBeGreaterThan(0);
  const top = await get<Schema["ArtifactTree"]>(
    api + "/jobs/" + build.id + "/artifacts/tree",
  );
  expect(top.entries.map((e) => [e.name, e.type])).toContainEqual([
    "out",
    "directory",
  ]);
  const out = await get<Schema["ArtifactTree"]>(
    api + "/jobs/" + build.id + "/artifacts/tree?path=out",
  );
  expect(out.entries.map((e) => e.path)).toContain("out/app.txt");

  // The test job got the artifact through `needs`, the cache from the build
  // job, and reached the service by its alias.
  const short = sha.slice(0, 8);
  const testLog = await trace(check.id);
  expect(testLog).toContain("artifact says hello from bigit " + short);
  expect(testLog).toContain("cache says cached by job " + build.id);
  expect(testLog).toContain("Welcome to nginx");
  expect(testLog).toContain("service web reached");
  expect(testLog).not.toContain(secret);
  // `dependencies` hands the same artifact to the deploy stage.
  expect(await trace(deploy.id)).toContain(
    "deployed hello from bigit " + short,
  );
});

test("merge when pipeline succeeds merges after the pipeline passes", async () => {
  test.setTimeout(PIPELINE_TIMEOUT + 60_000);
  git("https", ["checkout", "-b", "feature"]);
  writeFileSync(join(root, "https", "feature.txt"), "a feature\n");
  const sha = commit("Add a feature");
  git("https", ["push", "origin", "feature"]);
  const mr = await mutate<Schema["MergeRequest"]>(
    page,
    api + "/merge_requests",
    {
      source_branch: "feature",
      target_branch: "main",
      title: "Add a feature",
    } satisfies Schema["CreateMergeRequest"],
  );
  const pipeline = await pipelineFor(sha);
  // The pipeline is still running: the merge has to wait for it.
  await mutate(
    page,
    api + "/merge_requests/" + mr.iid + "/merge_when_pipeline_succeeds",
    {},
    "POST",
    204,
  );
  expect(
    (await get<Schema["MergeRequest"]>(api + "/merge_requests/" + mr.iid))
      .state,
  ).toBe("opened");
  await expectGreenRun(pipeline, sha);
  await expect
    .poll(
      async () =>
        (await get<Schema["MergeRequest"]>(api + "/merge_requests/" + mr.iid))
          .state,
      { timeout: 30_000, message: "the merge request merges" },
    )
    .toBe("merged");
  git("https", ["fetch", "origin"]);
  expect(
    git("https", ["merge-base", "--is-ancestor", sha, "origin/main"]),
  ).toBe("");
});

test("a pipeline schedule fires on its own", async () => {
  test.setTimeout(PIPELINE_TIMEOUT + 180_000);
  schedule = await mutate<Schema["PipelineSchedule"]>(
    page,
    api + "/pipeline_schedules",
    {
      description: "Every minute",
      ref: "main",
      cron: "* * * * *",
      cron_timezone: "UTC",
      active: true,
    } satisfies Schema["PipelineScheduleInput"],
    "POST",
    201,
  );
  expect(schedule.next_run_at).toBeTruthy();
  const due = Date.parse(schedule.next_run_at as string);
  const id = schedule.id;
  const scheduled = async () =>
    (await get<Schema["Pipeline"][]>(api + "/pipelines?source=schedule"))
      .filter((p) => p.schedule_id === id)
      .filter((p) => Date.parse(p.created_at) >= due - 1000);
  // Nobody presses "play": the scheduler creates the pipeline when the cron
  // slot comes.
  await expect
    .poll(async () => (await scheduled()).length, {
      timeout: 150_000,
      intervals: [2000],
      message: "the schedule fires",
    })
    .toBeGreaterThan(0);
  const [fired] = await scheduled();
  expect(fired.source).toBe("schedule");
  const main = git("https", ["rev-parse", "origin/main"]);
  // Stop it before it fires again.
  schedule = await mutate<Schema["PipelineSchedule"]>(
    page,
    api + "/pipeline_schedules/" + id,
    { active: false } satisfies Schema["PipelineScheduleInput"],
    "PUT",
  );
  expect(schedule.active).toBe(false);
  await expectGreenRun(fired, main);
});

test("the runner leaves no containers, networks or volumes behind", async () => {
  test.setTimeout(120_000);
  // Every pipeline of the project is finished (manual jobs never started).
  await expect
    .poll(
      async () =>
        (
          await get<Schema["Pipeline"][]>(api + "/pipelines?per_page=100")
        ).filter((p) => !FINISHED.includes(p.status)).length,
      { timeout: 90_000, message: "all pipelines finished" },
    )
    .toBe(0);
  const label = "label=net.nshub.bigit.managed=true";
  await expect
    .poll(
      () =>
        [
          dind(["ps", "-aq", "--filter", label]),
          dind(["network", "ls", "-q", "--filter", label]),
          dind(["volume", "ls", "-q", "--filter", label]),
        ].join(""),
      { timeout: 30_000, message: "job objects are removed" },
    )
    .toBe("");
});
