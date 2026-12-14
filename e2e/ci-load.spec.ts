import { expect, test } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { ciClient, ciExec, repository, RUNNER_REASON, runnerEnabled } from "./ci-client";
import { workspace, type Workspace } from "./m5-m6";

type Schema = components["schemas"];

/**
 * The M9 load line "10 concurrent CI jobs" (docs/ROADMAP.md) on the
 * development runner: one push creates a pipeline with ten parallel jobs
 * (`parallel: 10`, tagged `docker`). All of them must succeed, their logs must
 * grow while they run (polled as the job page does) and be complete at the
 * end, and the pipeline must finish without a stuck job. The runner takes at
 * most `concurrent` jobs at once (2 in the dev stack); the spec measures the
 * concurrency it saw and the timings and attaches them to the report.
 *
 *   BIGIT_E2E_RUNNER=1 pnpm -C e2e exec playwright test ci-load.spec.ts
 */
test.skip(!runnerEnabled, RUNNER_REASON);

const ALPINE =
  "alpine:3.21@sha256:bc21487101ae47172509130ee1092cc273a831968d64b617776d1f69c81e42ab";
const JOBS = 10;
const LINES = 8;
const TIMEOUT = 600_000;

const CONFIG = `stages: [load]
default:
  image: ${ALPINE}
  tags: [docker]
load:
  stage: load
  parallel: ${JOBS}
  script:
    - echo "start $CI_NODE_INDEX/$CI_NODE_TOTAL"
    - for i in $(seq 1 ${LINES}); do echo "node $CI_NODE_INDEX line $i"; sleep 1; done
    - echo "done $CI_NODE_INDEX"
`;

let w: Workspace;
let repo: Awaited<ReturnType<typeof repository>> | undefined;

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120_000);
  w = await workspace(browser, baseURL, "Load");
});

test.afterAll(async () => {
  await repo?.dispose();
  if (w) expect(w.errors, "Uncaught page errors").toEqual([]);
});

test("ten parallel jobs succeed with streamed, complete logs", async () => {
  test.setTimeout(TIMEOUT + 120_000);
  const ci = ciClient(w.page, w.project);
  const concurrent = Number(
    /^concurrent = (\d+)$/m.exec(ciExec("runner", ["cat", "/etc/bigit-runner/config.toml"]))?.[1] ??
      "0",
  );
  repo = await repository(w.page, w.project, w.owner.username, "Load push " + w.suffix);
  repo.write(".bigit-ci.yml", CONFIG);
  const started = Date.now();
  const sha = repo.push("Run ten jobs");
  const pipeline = await ci.pipelineFor(sha);
  const created = await ci.jobs(pipeline.id);
  expect(created).toHaveLength(JOBS);
  expect(created.map((j) => j.name).sort()).toEqual(
    Array.from({ length: JOBS }, (_, i) => "load " + String(i + 1) + "/" + String(JOBS)).sort(),
  );

  // Follow the log of the first job that runs, as the job page does.
  const sizes: number[] = [];
  let watched: number | undefined;
  let running = 0;
  const deadline = Date.now() + TIMEOUT;
  for (;;) {
    const jobs = await ci.jobs(pipeline.id);
    running = Math.max(running, jobs.filter((j) => j.status === "running").length);
    if (watched === undefined) watched = jobs.find((j) => j.status === "running")?.id;
    if (watched !== undefined) {
      const job = jobs.find((j) => j.id === watched);
      if (job?.status === "running") {
        const part = await ci.get<Schema["JobTrace"]>(
          ci.api + "/jobs/" + String(watched) + "/trace?offset=0&limit=1048576",
        );
        if (sizes.at(-1) !== part.size) sizes.push(part.size);
      }
    }
    if (jobs.every((j) => ["success", "failed", "canceled", "skipped"].includes(j.status))) break;
    expect(Date.now(), "the pipeline finishes (no stuck job)").toBeLessThan(deadline);
    await new Promise((resolve) => setTimeout(resolve, 700));
  }
  const done = await ci.finished(pipeline.id, 30_000);
  if (done.status !== "success")
    throw new Error("pipeline " + pipeline.id + " " + done.status + "\n" + (await ci.explain(pipeline.id)));
  const elapsed = Date.now() - started;

  // The log grew while the job ran.
  expect(sizes.length, "log sizes seen while running: " + sizes.join(", ")).toBeGreaterThan(2);
  const jobs = await ci.jobs(pipeline.id);
  for (const job of jobs) {
    expect(job.status).toBe("success");
    const log = await ci.trace(job.id);
    const node = /^load (\d+)\/10$/.exec(job.name)?.[1];
    expect(log).toContain("start " + node + "/" + String(JOBS));
    for (let i = 1; i <= LINES; i++) expect(log).toContain("node " + node + " line " + String(i));
    expect(log).toContain("done " + node);
  }

  // Concurrency actually reached, from the jobs' own start and end times.
  const spans = jobs.map((j) => [Date.parse(j.started_at ?? ""), Date.parse(j.finished_at ?? "")]);
  let overlap = 0;
  for (const [start] of spans)
    overlap = Math.max(overlap, spans.filter(([s, e]) => s <= start && start < e).length);
  expect(overlap).toBeGreaterThan(0);
  if (concurrent > 0) expect(overlap).toBeLessThanOrEqual(concurrent);
  const durations = jobs.map((j) => j.duration ?? 0);
  const queued = jobs.map((j) => j.queued_duration ?? 0);
  const summary = {
    jobs: JOBS,
    runner_concurrent: concurrent,
    max_overlap: overlap,
    max_running_seen: running,
    wall_seconds: Math.round(elapsed / 1000),
    pipeline_duration: done.duration,
    job_seconds: { min: Math.min(...durations), max: Math.max(...durations) },
    queued_seconds: { min: Math.min(...queued), max: Math.max(...queued) },
  };
  test.info().annotations.push({ type: "timings", description: JSON.stringify(summary) });
  console.log("ci-load " + JSON.stringify(summary));
});
