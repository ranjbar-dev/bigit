// Optional k6 scenario: 10 concurrent CI pipelines (docs/admin/LOADTEST.md). Needs a
// registered runner with the `docker` tag that runs at least 10 jobs at once, and a project
// whose .bigit-ci.yml has one job tagged `docker` (seed.sh writes one into ci_project).
// Measures time from creation to start and to success of each pipeline while the browse
// scenario runs.
import http from "k6/http";
import { check, sleep } from "k6";
import { Trend } from "k6/metrics";

const config = JSON.parse(open("/load/config.json"));
const BASE = __ENV.BASE || config.base;
const headers = { Authorization: `Bearer ${config.token}`, "Content-Type": "application/json" };
const queued = new Trend("pipeline_time_to_start", true);
const total = new Trend("pipeline_duration_total", true);

export const options = {
  scenarios: {
    pipelines: { executor: "per-vu-iterations", vus: 10, iterations: 1, maxDuration: "15m" },
  },
  thresholds: {
    checks: ["rate==1"],
    pipeline_time_to_start: ["p(95)<60000"],
  },
};

export default function () {
  const project = config.ci_project;
  const created = http.post(
    `${BASE}/api/v1/projects/${project}/pipeline`,
    JSON.stringify({ ref: "main" }),
    { headers, tags: { name: "POST /projects/{id}/pipeline" } },
  );
  if (!check(created, { "pipeline created": (r) => r.status === 201 || r.status === 200 })) return;
  const id = created.json("id");
  const start = Date.now();
  let started = 0;
  for (;;) {
    const res = http.get(`${BASE}/api/v1/projects/${project}/pipelines/${id}`, {
      headers,
      tags: { name: "GET /projects/{id}/pipelines/{pid}" },
    });
    const status = res.json("status");
    if (!started && status !== "created" && status !== "pending") {
      started = Date.now();
      queued.add(started - start);
    }
    if (["success", "failed", "canceled", "skipped"].includes(status)) {
      total.add(Date.now() - start);
      check(res, { "pipeline succeeded": () => status === "success" });
      return;
    }
    if (Date.now() - start > 14 * 60 * 1000) {
      check(res, { "pipeline finished in time": () => false });
      return;
    }
    sleep(2);
  }
}
