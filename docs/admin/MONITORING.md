# Monitoring

BiGit's server exposes Prometheus metrics on a separate listener. The optional Compose profile `monitoring` adds Prometheus and Grafana with a starter dashboard and alert rules. Neither of them is reachable from the internet.

## Metrics endpoint

`BIGIT__METRICS__LISTEN` (Compose: `0.0.0.0:9464`) starts a second HTTP listener in the server. It answers only `GET /metrics` and returns 404 for everything else. The port is not published and Caddy does not route to it, so only containers on the internal Compose network can reach it. That network placement is its only protection, as for `/internal/*`. Without the variable, the listener is off.

| Metric | Meaning |
|---|---|
| `bigit_http_request_duration_seconds{method,route,status}` | Histogram of request durations. `route` is the route template (`/api/v1/projects/{id}/issues`), never the concrete path. Git transport is `git`, and requests that match no route are `unmatched` |
| `bigit_http_requests_in_flight` | Requests being served |
| `bigit_db_up` | 1 if the server could query PostgreSQL during this scrape |
| `bigit_db_pool_connections{state="idle"\|"in_use"}`, `bigit_db_pool_max_connections` | The server's connection pool |
| `bigit_jobs{state="queued"\|"running"}`, `bigit_jobs_oldest_due_seconds` | Background jobs that are due and not yet done, and the age of the oldest one |
| `bigit_search_queue` | Search index updates waiting to be applied |
| `bigit_volume_available_bytes{volume="repos"\|"storage"}`, `bigit_volume_size_bytes{…}` | Free and total space of the file systems holding repositories and storage |
| `bigit_build_info{version}`, `process_start_time_seconds` | Version and start time |
| `bigit_git_remote_supported` | 1 if the installed Git (2.37 or newer) can pin the vetted addresses of a remote; at 0, pull and push mirrors and imports by URL are refused, and the server logs an error at startup |

The worker and the runner do not expose metrics. Queue metrics come from the database, so the server reports them for the worker.

## Enabling the profile

```bash
cd /opt/bigit/deploy
# Once: create secrets/grafana_admin_password (mode 0600, never printed).
sudo docker compose --profile setup run --rm --no-deps --build monitoring-setup
# Add the profile to every release: put COMPOSE_PROFILES=monitoring in .env.
echo COMPOSE_PROFILES=monitoring | sudo tee -a .env
sudo ./release.sh compose up -d --no-build prometheus grafana
```

Both images are pinned by digest. Both containers run with:

- a read-only root filesystem;
- no capabilities and `no-new-privileges`;
- log rotation and memory limits.

Prometheus has only the internal network, so it has no internet access. It keeps 30 days or 5 GB of data in the `prometheus` volume. Grafana runs as UID 10001 and keeps its database in the `grafana` volume. It joins the internal network to reach Prometheus and a separate `monitoring_edge` network that exists only to publish its port, on **127.0.0.1:3001** only (`BIGIT_GRAFANA_PORT`). These Grafana features are off:

- sign-up and organization creation;
- anonymous access and basic auth on the API;
- update checks, analytics, the news feed and plugin pre-installation.

Grafana provisions the Prometheus data source and the "BiGit overview" dashboard read-only.

To open Grafana, use an SSH tunnel from the operator's machine (the host's admin SSH runs on port 2200):

```bash
ssh -p 2200 -L 3001:127.0.0.1:3001 admin@bigit.nshub.net
# then browse http://localhost:3001, user "admin", password: sudo cat /opt/bigit/deploy/secrets/grafana_admin_password
```

To change the password, write a new value to the file, then recreate Grafana with `release.sh compose up -d --force-recreate grafana`. Grafana applies the file only when it creates its database, so after the first start also run `release.sh compose exec grafana grafana cli admin reset-admin-password "$(cat secrets/grafana_admin_password)"`. Run it in a root shell, not through `sudo` on a shared terminal.

## Dashboard

"BiGit overview" ([deploy/monitoring/grafana/dashboards/bigit.json](../../deploy/monitoring/grafana/dashboards/bigit.json)) shows:

- whether the server is up and the database is reachable;
- the 5xx ratio and requests in flight;
- request rate by status;
- p50, p95 and p99 latency, excluding runner long polls, job logs, artifact transfers and event streams;
- the 15 slowest routes;
- the job and search queues;
- the database pool;
- free disk space per volume.

## Alerts

[deploy/monitoring/alerts.yml](../../deploy/monitoring/alerts.yml):

| Alert | Condition |
|---|---|
| `BigitServerDown` | The metrics scrape fails for 2 minutes |
| `BigitDatabaseUnreachable` | `bigit_db_up == 0` for 2 minutes |
| `BigitHighErrorRate` | More than 5% of requests answer 5xx for 10 minutes (with at least some traffic) |
| `BigitSlowApi` | API p95 above 2 s for 15 minutes |
| `BigitJobBacklog` | The oldest due job is older than 15 minutes, or more than 1000 jobs are queued |
| `BigitSearchBacklog` | More than 5000 search updates queued for 30 minutes |
| `BigitDiskLow` / `BigitDiskCritical` | Less than 10% / 5% free on the repos or storage file system |
| `BigitDatabasePoolExhausted` | Every pool connection in use for 10 minutes |

No Alertmanager is configured, because BiGit has no paging target. Firing alerts appear in Prometheus (`release.sh compose exec prometheus wget -qO- localhost:9090/api/v1/alerts`) and in Grafana under Alerting. To be notified, add a Grafana contact point (email through an external SMTP server, or a webhook).

`BigitJobBacklog` fires in production for as long as the worker stays disabled (DEPLOYMENT.md §5.1). That is expected until outbound mail is verified.

## Logs and health

- Logs are JSON on stdout: `release.sh compose logs -f server`. Every container uses Docker's `local` log driver with at most 5 × 20 MB per container.
- `GET https://bigit.nshub.net/-/health` returns liveness. The admin area shows deep health.
