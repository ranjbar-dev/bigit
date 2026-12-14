# Load test (k6)

`deploy/loadtest/` holds a k6 load test for a **throw-away** stack. Never point it at production: it creates an administrator and data.

| File | Purpose |
|---|---|
| `seed.sh BASE_URL OUT_DIR` | Creates the administrator `load-admin` (through `bigit-admin create-admin` in the Compose project's `server`), a personal access token, and the group `load` with eight group labels. The group gets `PROJECTS` projects (default 5), each with 10 commits of 40 files, `MERGE_REQUESTS` merge requests (default 5, each with a diff and a discussion) and `ISSUES` issues (default 30, each with two labels; the first `COMMENTED` get `COMMENTS` comments). It also creates `load/ci`, which has a `.bigit-ci.yml` (5 jobs in 3 stages) and `PIPELINES` pipelines. `SCALE=large` seeds the performance-pass data set: 50 projects over `load` and five `load/team-N/sub` subgroup chains, 2000 issues with 4000 comments, 300 merge requests, `load/big` (5000 commits, a 2000-file tree ten directories deep, built with `history.py | git fast-import`) and 30 pipelines; the writes are shared by `SEED_USERS` administrators so the per-user write limits stay in force (about 13 minutes on a workstation). The script header lists every size variable. Writes `OUT_DIR/config.json`, which contains the test credentials: delete it after the run |
| `history.py COMMITS` | Writes a deterministic `git fast-import` stream for `load/big` |
| `browse.js` | 50 virtual users (`VUS`) browse through the API with the token: current user, projects, issues, issue discussions, merge requests, MR changes and discussions, group issues, tree, file and commits (also of `load/big`: deep tree, deep file, history) and pipelines with their jobs. When the web service runs, they also open the matching web pages with one shared session. The run ramps up for 30 s, holds for `DURATION` (default 3 min) and ramps down for 15 s |
| `pipelines.js` | Optional. 10 concurrent pipelines on `load/ci`. Needs a registered runner tagged `docker` that runs at least 10 jobs at once. Measures the time to start and to finish |
| `run.sh PROJECT OUT_DIR [browse\|pipelines]` | Runs k6 (pinned image) on the project's internal network against `http://server:8080` and `http://web:3000`. At the end it saves `summary.json` and the server's `/metrics` scrape (`server-metrics.txt`) |
| `server-timings.py FILE [TOP]` | Server-side p95 and mean per route template from the metrics scrape |

Thresholds (the run fails if any is missed):

- fewer than 1% failed requests;
- API p95 below 500 ms and p99 below 1.5 s;
- page p95 below 1.5 s;
- more than 99% of checks passing.

They are budgets for the 4 vCPU / 8 GB production size (PRD §5.2), not for a shared workstation.

To compare two builds, restart `server` before each run (so caches and pools start cold the same way) and reset `pg_stat_statements` if it is loaded. `server-timings.py` reads only the server's own histogram, so it excludes k6 and network time. The results of the M9 performance pass, and how they were measured, are in DECISIONS.md ("Performance pass").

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
