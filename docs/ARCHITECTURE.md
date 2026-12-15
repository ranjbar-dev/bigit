# BiGit — Architecture

## 1. High-level overview

```
                    Internet
                       │
          ┌────────────┴─────────────┐
          │  Caddy (auto TLS, :443)  │   + host :22 → bigit-server SSH (:2222)
          └──┬──────────┬─────────┬──┘
 bigit.nshub.net        │         bigit-docker.nshub.net
   /           /api, /*.git, /-/  │
   ▼             ▼                ▼
┌────────┐  ┌──────────────┐  ┌────────────────┐
│ web    │  │ bigit-server │  │ bigit-registry │
│Next.js │─▶│ (Axum API,   │◀─│ (OCI dist.)    │
│ :3000  │  │ git HTTP/SSH,│  │ :5000          │
└────────┘  │ LFS, pkgs,   │  └───────┬────────┘
            │ SSE)  :8080  │          │
            └──┬───────┬───┘          │
               │       │              │
       ┌───────▼──┐ ┌──▼──────────────▼───┐     ┌──────────┐
       │ Postgres │ │ /data (local disk)  │     │ Trivy    │
       │  16      │ │ repos, lfs, artifacts│    │ server   │
       └──────────┘ │ registry blobs, pkgs │    └──────────┘
            ▲       │ cache, search index  │         ▲
            │       └──────────────────────┘         │
       ┌────┴───────────┐                            │
       │ bigit-worker   │── scans, GC, mirrors, ─────┘
       │ (bg jobs)      │   webhooks, email, index
       └────────────────┘

   Separate host(s):  bigit-runner  (docker | shell | agent executors)
                       └── polls https://bigit.nshub.net/api/v1/runner/*
```

## 2. Repository layout (monorepo)

```
bigit/
├── Cargo.toml                # workspace
├── crates/
│   ├── bigit-core/           # domain types, permissions, errors, validation (no IO)
│   ├── bigit-db/             # SQLx pool, migrations/, repositories (queries)
│   ├── bigit-crypto/         # argon2, token hashing, AEAD secrets, JWT (ES256), HMAC
│   ├── bigit-git/            # gix-based reads (tree/blob/log/diff/blame), git CLI wrappers
│   │                         #   (upload-pack/receive-pack), merge/rebase/squash, hooks
│   ├── bigit-ci/             # .bigit-ci.yml parser + validator, pipeline planner, scheduler
│   ├── bigit-storage/        # Storage trait + LocalDisk impl (content-addressed blobs)
│   ├── bigit-search/         # Tantivy indexes (code, issues, MRs)
│   ├── bigit-markdown/       # comrak + ammonia sanitizer, refs (#1, !2, @user)
│   ├── bigit-mail/           # lettre SMTP + templates
│   ├── bigit-server/         # bin: Axum HTTP API, git smart HTTP, SSH (russh), LFS, packages, SSE
│   ├── bigit-worker/         # bin: background job executor (Postgres queue)
│   ├── bigit-registry/       # bin: OCI distribution server
│   ├── bigit-runner/         # bin: CI runner (docker via bollard, shell, agent)
│   ├── bigit-hooks/          # bin: git pre-receive/post-receive hook → internal API
│   └── bigit-admin/          # bin: CLI (backup/restore, user recovery, key rotation)
├── web/                      # Next.js app (pnpm)
├── deploy/
│   ├── docker-compose.yml
│   ├── Caddyfile
│   ├── .env.example
│   └── docker/               # Dockerfiles (multi-stage, distroless/chainguard)
├── docs/
├── e2e/                      # Playwright tests
└── .bigit-ci.yml             # BiGit builds itself (dogfooding, later)
```

The binaries can also ship as **one image with multiple entrypoints** (`bigit server|worker|registry|admin`). That keeps the build simpler. `bigit-runner` gets its own image and a static musl binary.

## 3. Key technology choices

| Concern | Choice | Notes |
|---|---|---|
| HTTP | **Axum 0.8**, tower, tower-http | Middleware: tracing, request-id, timeouts, compression, body limits |
| Async | Tokio | |
| DB | **PostgreSQL 16** + **SQLx** (compile-time checked, `sqlx::migrate!`) | Offline mode (`.sqlx/`) committed for CI |
| Git reads | **gix (gitoxide)** | Tree, blob, log, refs, diff |
| Git wire protocol | `git upload-pack` / `git receive-pack` with `--stateless-rpc` (HTTP), or spawned over the SSH channel | Battle-tested and protocol v2 compatible. Git ≥ 2.45 in the image |
| Merge, rebase, conflicts | `git merge-tree --write-tree` (no worktree), `git` CLI in a temp worktree for rebase | |
| SSH server | **russh** | Public-key auth only. Execs `git-upload-pack` / `git-receive-pack` / `git-lfs-authenticate` |
| Hooks | `bigit-hooks` binary symlinked as `pre-receive` / `post-receive` | Calls `bigit-server` internal API over a Unix socket with a per-push token in env |
| Auth | argon2 (Argon2id), totp-rs, **webauthn-rs**, jsonwebtoken (ES256) | |
| Secrets AEAD | chacha20poly1305 (XChaCha20-Poly1305), key versioning | |
| Markdown | comrak (GFM) → ammonia sanitize | Rendered on the server, cached by content hash |
| Syntax highlight | Done in the frontend with **Shiki** | The server sends raw text |
| Search | **Tantivy** | Index lives on local disk under `/data/storage/search` (`BIGIT__SEARCH_ROOT`) |
| Background jobs | Postgres queue table + `FOR UPDATE SKIP LOCKED` | No Redis needed |
| Realtime | SSE from bigit-server, fed by Postgres `LISTEN/NOTIFY` (table triggers) | Live updates of every page: lists, repository, pipelines, job logs, MRs (§5) |
| API schema | **utoipa** → OpenAPI 3.1 → `openapi-typescript` for the web | Single source of truth |
| Email | lettre | |
| Docker (runner) | **bollard** | |
| Scanning | **Trivy** in server mode, as a sidecar container | |
| Signatures | **sigstore-rs** (cosign verification) | |
| Frontend | Next.js 15 (App Router, RSC), TypeScript strict, Tailwind v4, shadcn/ui, TanStack Query, react-hook-form + zod, cmdk, Shiki | See FRONTEND.md |

## 4. Request routing (Caddy)

`bigit.nshub.net`:
| Path | Upstream |
|---|---|
| `/api/*` | bigit-server:8080 |
| path matching regex `^/.+\.git(/.*)?$` (git smart HTTP and LFS) | bigit-server:8080 |
| `/-/*` (raw files, archives, avatars, uploads, SSE, health, `/-/oauth/token` for registry token) | bigit-server:8080 |
| `/*` (everything else) | web:3000 |

`bigit-docker.nshub.net`:
| Path | Upstream |
|---|---|
| `/v2/*` | bigit-registry:5000 (no request body limit, long timeouts, no buffering) |
| `/` | redirect to `https://bigit.nshub.net/-/registry-help` |

SSH: host port **22** maps to bigit-server **2222**. The host's admin sshd moves to another port, such as 2200. See DEPLOYMENT.md. Clone URLs look like `git@bigit.nshub.net:group/sub/project.git`.

## 5. Frontend ↔ backend
- The Next.js app runs on the same origin, so the browser calls `/api/v1/*` directly with the session cookie, plus the CSRF header on mutations.
- Server Components fetch data on the server by calling `http://bigit-server:8080/api/v1` and forwarding the user's cookie. This happens only on the internal network. `INTERNAL_API_URL` is set in env.
- The Next.js server never holds privileged credentials.

**Live updates.** Every open page follows the data it shows over one Server-Sent Events stream per browser tab (`GET /-/events/stream`, API.md "Event stream"):
- **Publishing.** Changes are published by the database itself: triggers on the written tables call `pg_notify('bigit_events', …)` inside the writing transaction, so an event exists only once the change committed, and every writer (API handlers, Git hooks over HTTP and SSH, web edits and merges, runner endpoints, `bigit-worker`, mirrors, imports, admin) is covered without code in the writer. Ref changes publish through the `events` push row that `bigit_db::git::pushed` records for every one of them; wiki pages, which live only in Git, publish from the wiki handlers and the wiki push hook (`live_publish`). The payload is ids and an area name only (`project:42:issues`, plus an item id for confidential issues, merge requests, pipelines, AI tasks and private snippets): never titles, contents, logs or secrets. Migration `20261214130000_live.sql` holds the triggers and the visibility functions.
- **Fan-out.** Each server process holds one dedicated `LISTEN` connection feeding an in-memory hub. The hub coalesces notifications per area for 150 ms (bounded; on overflow every stream gets `resync`), asks the database once per area which subscribed users may still read it (`live_visible`, and `live_gate` per item, the same rules as the read endpoints), and pushes into bounded per-stream queues without ever blocking: a slow stream gets `resync` instead of a backlog. Subscribers who lost access to an area are unsubscribed. If the listener connection drops, it reconnects and every stream gets `resync`.
- **Limits.** 50 topics per stream; 10 streams per user, 50 per client address, 5000 per process; 300 opens per session and minute (a refused open is logged with the cap that refused it); a tab whose replacement stream is refused closes its old stream and retries once; a 20 s heartbeat; streams end after 30 minutes and within 30 s of sign-out, session revocation or a blocked account; shutdown ends all streams.
- **Browser.** `web/src/features/live` keeps one `EventSource` per tab with reference-counted topics (changing topics opens the new stream before closing the old), reconnects with capped exponential backoff and jitter, refetches the followed areas after any gap (no replay), and closes the stream after 5 minutes in a hidden tab. The shell derives the topics from the route; a topic→query-key registry invalidates only active queries, at most once per topic per 250 ms, and holds the refetch while the page has unsaved input (offering a reload instead).

## 6. Background jobs (bigit-worker)
Queue table `jobs(id, kind, payload jsonb, run_at, attempts, max_attempts, locked_by, locked_until, last_error)`.
Job kinds: `send_email`, `deliver_webhook`, `index_repo`, `index_issue`, `mirror_pull`, `mirror_push`, `scan_image`, `registry_gc`, `cleanup_policy`, `artifact_expiry`, `lfs_gc`, `pipeline_schedule_tick`, `import_project`, `backup`, `audit_chain_verify`.
Workers use exponential backoff and send jobs that keep failing to a dead-letter state, which shows on the admin health page.

Mirrors and imports (M7) are not worker jobs: they read and write repositories, which only the server mounts (as for CI and the registry). The server runs them as tasks that claim rows of `mirrors` and `imports` with a lease (`FOR UPDATE SKIP LOCKED`, a per-project advisory lock, and a `run` counter that fences a lost lease), at most four mirror runs and two imports at a time per process, one run per project. Remote Git goes through `bigit_git::remote`: the URL is vetted with `SafeClient::vet` (same rules as every outbound request), Git is pinned to the vetted addresses with `http.curloptResolve`, never follows redirects, only speaks HTTPS (HTTP for allowlisted destinations), runs without system or global configuration, credential helpers, proxies or submodules, gets credentials in a header through the environment, and is killed on a deadline or when the received pack exceeds the size limit. A pull mirror's ref changes, and an import's default branch, then go through the same post-receive bookkeeping as a push (pipelines only when the mirror asks for them).

## 7. Git push flow
1. The client pushes over HTTPS (PAT, job token, or deploy token) or SSH (key).
2. bigit-server authorizes the user for `write_repository`, sets env `BIGIT_PUSH_TOKEN`, `BIGIT_USER_ID`, `BIGIT_PROJECT_ID`, and spawns `git receive-pack`.
3. The `pre-receive` hook (bigit-hooks) sends ref updates to `POST /internal/hooks/pre-receive`. The server checks protected-branch rules, force-push and delete rules, and signed-commit requirements, then answers allow or deny with a message.
4. The `post-receive` hook calls `/internal/hooks/post-receive`, which enqueues: create pipelines, update MRs (new version, reset approvals, re-check mergeability), webhooks, search indexing, push mirrors, and the activity feed.
5. Wiki (`<project>.wiki.git`) and snippet (`snippets/<id>.git`, `<project>/snippets/<id>.git`) repositories use the same transport and hook RPC, but accept only passwords and personal access tokens, authorize against the wiki's or snippet's own permissions, and their hooks only allow creating or fast-forwarding `main` with a valid tree (wiki pages and attachments; one to ten flat snippet files). A snippet's post-receive records its files; nothing else (pipelines, webhooks, events) runs for them.

Git LFS (M7) is served beside smart HTTP under `/<full_path>.git/info/lfs/` (batch, `basic` transfer, verify, locks), outside the API body limit. Objects are stored content addressed (`lfs/sha256/<aa>/<bb>/<oid>` in the storage volume) and linked per project; transfer actions carry a 30-minute `RemoteAuth` token sealed with the instance key for one project, user and operation. Over SSH, `git-lfs-authenticate` returns the same token.

## 8. CI flow (summary; full detail in CI_SPEC.md)
A push or MR creates a pipeline. The planner parses `.bigit-ci.yml` at the commit, evaluates `rules`, and builds a job DAG stored in `ci_jobs` with status `created`. The scheduler marks jobs `pending` once their needs and stage dependencies are met. A runner long-polls `POST /api/v1/runner/jobs/request`. When it gets a job it streams the log with `PATCH .../trace`, uploads artifacts, and finishes with `PUT .../jobs/:id`. Each status change fires `NOTIFY`, which feeds the SSE stream.

## 9. Registry flow (summary; full detail in REGISTRY.md)
1. `docker login bigit-docker.nshub.net` sends the user to the realm `https://bigit.nshub.net/-/registry/token`.
2. bigit-server checks the credentials and issues an ES256 JWT that holds `access: [{type:repository,name,actions}]`.
3. bigit-registry verifies the JWT with the public key and stores blobs under `/data/registry`.
4. Each push notifies bigit-server over an internal webhook. The server records the tag and enqueues `scan_image`.

## 10. AI assist flow (summary; full detail in AI_AGENTS.md)
An AI trigger (MR opened, an `@bigit-bot` mention, "Fix with AI", or a helper button) creates an `ai_task` row and a special CI job with `executor: agent`. A runner registered with the `agent` executor runs `claude -p` or `codex exec` in a sandbox container. The agent's output is applied through the API as `bigit-bot`, either as comments or as a push to `ai/*` followed by a draft MR.

## 11. Storage layout (`/data`)
```
/data/repos/<shard>/<project_id>.git         # bare repos, path independent (renames are cheap)
/data/repos/<shard>/<project_id>.wiki.git    # project wiki (branch main), created on first write
/data/repos/snippets/<shard>/<snippet_id>.git # one small repo per snippet (branch main)
/data/lfs/sha256/<aa>/<bb>/<oid>
/data/repos/<shard>/<project_id>.wiki.git
/data/storage/lfs/sha256/<aa>/<bb>/<oid>       # Git LFS objects, linked per project
/data/artifacts/<project_id>/<job_id>/artifacts.zip | metadata.json
/data/cache/<project_id>/<key-hash>.tar.zst
/data/registry/blobs/sha256/<aa>/<digest>
/data/packages/<type>/<project_id>/<name>/<version>/<file>
/data/uploads/<project_id>/<uuid>/<filename>
/data/storage/search/VERSION, entities/, code/    # Tantivy; rebuildable from Postgres and the repos
```
Everything is accessed through the `Storage` trait in `bigit-storage`, so an S3 implementation can be added later without touching callers.

Backups are not written under `/data`. `deploy/backup.sh` on the host dumps the database and archives the `repos` and `storage` volumes (without `search/`) into age-encrypted files in `/var/backups/bigit`, and `deploy/restore.sh` restores them into an empty stack (docs/admin/BACKUP.md). The `backup` job kind is not used.

**Metrics.** `bigit-server` serves Prometheus metrics on a separate listener (`BIGIT__METRICS__LISTEN`) that is reachable only on the internal network. It reports request histograms labelled by route template, pool, queue and disk gauges (docs/admin/MONITORING.md).

## 12. Performance engineering
Performance is a core product requirement (PRD §5.2). Every backend change must keep it.

**Rust backend**
- Never block the Tokio runtime: git, filesystem, hashing, compression, and CPU-heavy work go in `spawn_blocking` or a bounded worker pool.
- Stream large bodies (blobs, archives, raw files, job logs, registry blobs, LFS objects) instead of buffering them in memory. Bound every request and response size.
- Avoid needless allocation and cloning on hot paths: borrow, use `Bytes`/`Arc` for shared data, and preallocate collections.
- Reuse expensive resources: one `PgPool` (sized to the host), one `SafeClient`, cached gix repository handles, and compiled templates and regexes (`LazyLock`).
- Cache hot, rarely changing data (permissions per request, project lookups, ref lists, rendered Markdown, resolved paths) with explicit invalidation; set HTTP `ETag`/`Cache-Control` on immutable content (blobs by SHA, avatars, registry blobs).
- The workspace release profile must use `opt-level = 3`, thin LTO, and `codegen-units = 1` (add it to the root `Cargo.toml` when release images are tuned).
- Measure: `tracing` spans with durations on handlers and DB calls, Prometheus histograms, and `criterion` benchmarks for hot code (diff, markdown, permission checks, CI YAML parsing). A change that regresses a benchmark or p95 budget needs a justification in `docs/DECISIONS.md`.

**PostgreSQL**
- No N+1 queries: load related data with joins or batched `= ANY($1)` queries.
- Every query used by a list page, API list endpoint, or job loop is backed by an index; check new hot queries with `EXPLAIN (ANALYZE, BUFFERS)` against realistic data.
- Keyset (cursor) pagination for lists; no `OFFSET` on large tables and no unbounded `SELECT`.
- Select only needed columns; no `SELECT *` in hot paths.
- Use partial and covering (`INCLUDE`) indexes for hot filters, and denormalized counters (open issues, open MRs, stars) maintained transactionally instead of `COUNT(*)` on page loads.
- Keep transactions short; never hold a transaction across git or network I/O. Use `FOR UPDATE SKIP LOCKED` for queue claims.
- Batch writes (`UNNEST` inserts) for bulk operations such as imports, CI job creation, and audit events.
- Partition or prune append-heavy tables (audit events, job logs metadata, webhook deliveries) by time.
- No write on every read request: credential bookkeeping (`last_used_at`, `last_seen_at`) is throttled and folded into the statement that resolves the credential, because a per-request `UPDATE` serialises concurrent requests of one token or session on a row lock.
- Policy SQL functions called once per request or per row (`effective_level`, `issue_visible`, `mr_visible`) are PL/pgSQL so their plan is cached per connection; a non-inlinable `LANGUAGE sql` function is planned on every call.
- Resolve "id or path" lookups to an id before joining (`p.id = CASE … END`), never with `OR` across a join, which forces a scan of the whole table.
- Statement budgets: `perf_tests::within` asserts how many SQL statements a request may run (it counts SQLx's `sqlx::query` events). The hot read endpoints have budgets in `perf_tests.rs` and `merge_requests/tests/budgets.rs`; a new hot endpoint gets one, and a budget is raised only with a reason.

## 13. Configuration
The config comes from a TOML file (`/etc/bigit/bigit.toml`), with env overrides (`BIGIT__SECTION__KEY`). Secrets can only come from env or `*_FILE` paths. Required keys: `external_url`, `registry_url`, `database_url`, `data_dir`, `secret_key_file` (master AEAD key), `jwt_signing_key_file`, `smtp.*`, `ssh.host_key_file`, `ssh.port`, `ai.enabled`.
