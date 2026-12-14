# Load test (k6)

`deploy/loadtest/` holds a k6 load test for a **throw-away** stack. Never point it at production: it creates an administrator and data.

| File | Purpose |
|---|---|
| `seed.sh BASE_URL OUT_DIR` | Creates the administrator `load-admin` (through `bigit-admin create-admin` in the Compose project's `server`), a personal access token, and the group `load`. The group gets `PROJECTS` projects (default 5), each with 10 commits of 40 files, `MERGE_REQUESTS` merge requests (default 5) and `ISSUES` issues (default 30, the first 10 with a comment). It also creates `load/ci`, which has a `.bigit-ci.yml`. Writes `OUT_DIR/config.json`, which contains the test credentials: delete it after the run |
| `browse.js` | 50 virtual users (`VUS`) browse through the API: projects, issues, issue discussions, merge requests, MR changes, tree, file and commits (`GET /user` is not in the API mix: it accepts only a session, not a token). When the web service runs, they also open the matching web pages with one shared session. The run ramps up for 30 s, holds for `DURATION` (default 3 min) and ramps down for 15 s |
| `pipelines.js` | Optional. 10 concurrent pipelines on `load/ci`. Needs a registered runner tagged `docker` that runs at least 10 jobs at once. Measures the time to start and to finish |
| `run.sh PROJECT OUT_DIR [browse\|pipelines]` | Runs k6 (pinned image) on the project's internal network against `http://server:8080` and `http://web:3000`. At the end it saves `summary.json` and the server's `/metrics` scrape (`server-metrics.txt`) |
| `server-timings.py FILE [TOP]` | Server-side p95 and mean per route template from the metrics scrape |

Thresholds (the run fails if any is missed):

- fewer than 1% failed requests;
- API p95 below 500 ms and p99 below 1.5 s;
- page p95 below 1.5 s;
- more than 99% of checks passing.

They are budgets for the 4 vCPU / 8 GB production size (PRD §5.2), not for a shared workstation.

## Running it

```bash
# A throw-away project from the development Compose file, with its own images and ports
# (see deploy/backup-restore-test.sh for an override that sets them).
export COMPOSE_FILE=deploy/docker-compose.dev.yml,deploy/.test/load/override.yml COMPOSE_PROJECT_NAME=bigit-load
docker compose up -d server worker web
deploy/loadtest/seed.sh http://localhost:24080 deploy/.test/load/out
VUS=50 DURATION=3m deploy/loadtest/run.sh bigit-load deploy/.test/load/out browse
python3 deploy/loadtest/server-timings.py deploy/.test/load/out/server-metrics.txt
docker compose down -v
```
