// k6 load test: users browsing projects, issues, merge requests and repository pages
// through the API and the web app (docs/admin/LOADTEST.md). Run with deploy/loadtest/run.sh.
// With a `SCALE=large` seed it also reads the long-history repository, pipelines and the
// group issue list.
//
// Environment: BASE (API origin, e.g. http://server:8080), WEB (web origin, e.g.
// http://web:3000, optional), VUS (default 50), DURATION (steady phase, default 3m),
// METRICS (metrics URL of the server, optional; saved for server-side timings).
import http from "k6/http";
import { check, group } from "k6";
import { SharedArray } from "k6/data";

const config = JSON.parse(open("/load/config.json"));
const BASE = __ENV.BASE || config.base;
const WEB = __ENV.WEB || "";
const VUS = Number(__ENV.VUS || 50);
const projects = new SharedArray("projects", () => config.projects);
const pipelines = config.pipelines || [];
const big = config.big || null;

export const options = {
  scenarios: {
    browse: {
      executor: "ramping-vus",
      startVUs: 0,
      stages: [
        { duration: "30s", target: VUS },
        { duration: __ENV.DURATION || "3m", target: VUS },
        { duration: "15s", target: 0 },
      ],
      gracefulRampDown: "10s",
    },
  },
  thresholds: {
    // Budgets for one 4 vCPU / 8 GB server (PRD §5.2); a shared workstation is noisier.
    http_req_failed: ["rate<0.01"],
    "http_req_duration{kind:api}": ["p(95)<500", "p(99)<1500"],
    "http_req_duration{kind:page}": ["p(95)<1500"],
    checks: ["rate>0.99"],
  },
  summaryTrendStats: ["avg", "med", "p(90)", "p(95)", "p(99)", "max"],
};

const api = { headers: { Authorization: `Bearer ${config.token}` } };

function get(name, url, params, kind) {
  const res = http.get(url, { ...params, tags: { name, kind } });
  check(res, { [`${name} 200`]: (r) => r.status === 200 });
  return res;
}

export function setup() {
  if (!WEB) return { cookie: "" };
  // One session for all users: sign-in is rate limited per address and account.
  const res = http.post(
    `${BASE}/api/v1/auth/login`,
    JSON.stringify({ login: config.username, password: config.password }),
    { headers: { "Content-Type": "application/json", Origin: config.origin }, tags: { name: "login" } },
  );
  const session = res.cookies["__Host-bigit_session"];
  if (res.status !== 200 || !session) throw new Error(`sign-in failed: ${res.status}`);
  return { cookie: `__Host-bigit_session=${session[0].value}` };
}

const pick = (list) => list[Math.floor(Math.random() * list.length)];

export default function (data) {
  const p = pick(projects);
  const issue = pick(p.issues);
  const mr = pick(p.merge_requests);
  const file = pick(p.files);
  const id = p.id;
  group("api", () => {
    get("GET /projects", `${BASE}/api/v1/projects?per_page=20`, api, "api");
    get("GET /projects/{id}", `${BASE}/api/v1/projects/${id}`, api, "api");
    get("GET /projects/{id}/issues", `${BASE}/api/v1/projects/${id}/issues?state=opened&per_page=20`, api, "api");
    get("GET /projects/{id}/issues/{iid}", `${BASE}/api/v1/projects/${id}/issues/${issue}`, api, "api");
    get("GET /projects/{id}/issues/{iid}/discussions", `${BASE}/api/v1/projects/${id}/issues/${issue}/discussions`, api, "api");
    get("GET /projects/{id}/merge_requests", `${BASE}/api/v1/projects/${id}/merge_requests?state=opened&per_page=20`, api, "api");
    get("GET /projects/{id}/merge_requests/{iid}", `${BASE}/api/v1/projects/${id}/merge_requests/${mr}`, api, "api");
    get("GET /projects/{id}/merge_requests/{iid}/changes", `${BASE}/api/v1/projects/${id}/merge_requests/${mr}/changes`, api, "api");
    get("GET /projects/{id}/repository/tree", `${BASE}/api/v1/projects/${id}/repository/tree?ref=main`, api, "api");
    get("GET /projects/{id}/repository/files/{path}", `${BASE}/api/v1/projects/${id}/repository/files/${encodeURIComponent(file)}?ref=main`, api, "api");
    get("GET /projects/{id}/repository/commits", `${BASE}/api/v1/projects/${id}/repository/commits?ref=main`, api, "api");
    get("GET /user", `${BASE}/api/v1/user`, api, "api");
    get("GET /projects/{id}/merge_requests/{iid}/discussions", `${BASE}/api/v1/projects/${id}/merge_requests/${mr}/discussions`, api, "api");
    if (config.group_id) {
      get("GET /groups/{id}/issues", `${BASE}/api/v1/groups/${config.group_id}/issues?state=opened&per_page=20`, api, "api");
    }
    if (big) {
      // The long-history repository: deep tree, a deep file and history pages.
      get("GET big tree (deep path)", `${BASE}/api/v1/projects/${big.id}/repository/tree?ref=main&path=${encodeURIComponent(big.deep_dir)}`, api, "api");
      get("GET big file (deep path)", `${BASE}/api/v1/projects/${big.id}/repository/files/${encodeURIComponent(big.deep_file)}?ref=main`, api, "api");
      get("GET big commits", `${BASE}/api/v1/projects/${big.id}/repository/commits?ref=main&per_page=20`, api, "api");
    }
    if (pipelines.length) {
      const pid = pick(pipelines);
      get("GET /projects/{id}/pipelines", `${BASE}/api/v1/projects/${config.ci_project}/pipelines?per_page=20`, api, "api");
      get("GET /projects/{id}/pipelines/{pid}", `${BASE}/api/v1/projects/${config.ci_project}/pipelines/${pid}`, api, "api");
      get("GET /projects/{id}/pipelines/{pid}/jobs", `${BASE}/api/v1/projects/${config.ci_project}/pipelines/${pid}/jobs`, api, "api");
    }
  });
  if (WEB) {
    const page = { headers: { Cookie: data.cookie } };
    group("pages", () => {
      get("page project", `${WEB}/${p.path}`, page, "page");
      get("page issues", `${WEB}/${p.path}/-/issues`, page, "page");
      get("page issue", `${WEB}/${p.path}/-/issues/${issue}`, page, "page");
      get("page merge requests", `${WEB}/${p.path}/-/merge_requests`, page, "page");
      get("page merge request", `${WEB}/${p.path}/-/merge_requests/${mr}`, page, "page");
      get("page tree", `${WEB}/${p.path}/-/tree/main`, page, "page");
    });
  }
}

export function handleSummary(data) {
  const out = { "/load/summary.json": JSON.stringify(data, null, 2) };
  if (__ENV.METRICS) {
    const res = http.get(__ENV.METRICS);
    if (res.status === 200) out["/load/server-metrics.txt"] = res.body;
  }
  const rows = Object.entries(data.metrics)
    .filter(([k]) => k.startsWith("http_req_duration{"))
    .map(([k, v]) => `${k}: p95=${v.values["p(95)"].toFixed(1)}ms avg=${v.values.avg.toFixed(1)}ms`);
  out.stdout =
    `requests: ${data.metrics.http_reqs.values.count} (${data.metrics.http_reqs.values.rate.toFixed(1)}/s), ` +
    `failed: ${(data.metrics.http_req_failed.values.rate * 100).toFixed(2)}%, ` +
    `p95: ${data.metrics.http_req_duration.values["p(95)"].toFixed(1)}ms\n${rows.join("\n")}\n`;
  return out;
}
