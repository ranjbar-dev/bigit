# BGit — Product Requirements Document

| | |
|---|---|
| **Product** | BGit — a secure, lean, self-hosted Git platform (GitLab alternative) |
| **Version** | 1.0 (initial PRD) |
| **Date** | 2026-12-13 |
| **Web / API / Git** | `https://bgit.nshub.net` |
| **Container registry** | `https://bigit-docker.nshub.net` |
| **Stack** | Rust (Axum) backend · Next.js (App Router) + shadcn/ui frontend · PostgreSQL · local disk storage · Caddy · Docker Compose |

---

## 1. Vision

BGit is a self-hosted DevOps platform with the parts of GitLab that a small team uses every day: repositories, merge requests, issues, CI/CD with a runner, and a container and package registry. It leaves out everything else. It favors:

1. **Security by default.** Memory-safe Rust, 2FA, passkeys, scoped tokens that expire, signed commits, an audit trail that can't be changed, and isolated CI.
2. **Fewer features, done well.** Every feature must work well. Nothing is half-built.
3. **Easy to run.** One `docker compose up` on one VPS, with automatic TLS.
4. **A modern UI.** Fast, keyboard-friendly, with dark and light modes and a command palette.

## 2. Goals and non-goals

### Goals
- Host Git repos over HTTPS and SSH, with Git LFS.
- Review code through merge requests (diffs, inline comments, approvals, merge strategies).
- Track work with issues, labels, milestones, and Kanban boards. Each project also gets a wiki and snippets.
- Run CI/CD from a GitLab-compatible `.bigit-ci.yml` file, using the `bigit-runner` with Docker and shell executors.
- Host an OCI/Docker registry at `bigit-docker.nshub.net`, with vulnerability scanning and cosign signature verification.
- Host npm, cargo, and generic package registries.
- Provide webhooks, email notifications, protected branches and tags, repo import and mirroring, and code search.

### Non-goals (v1)
- SSO, OIDC, LDAP, or SAML. Users sign in with local accounts plus 2FA or passkeys.
- A Kubernetes executor or a Helm chart.
- S3 or object storage. Everything lives on local disk, behind a storage interface so it can be swapped later.
- Public sign-up, billing, multi-tenancy, or horizontal scaling across many nodes.
- Epics, roadmaps, time tracking, Pages, environments and deployments dashboards, a security dashboard, a built-in LLM or hosted model (AI goes only through the CLIs, see §4.11), a Web IDE, or a GraphQL API.
- A complete clone of GitLab CI. BGit supports only the subset defined in `docs/CI_SPEC.md`.

## 3. Users and scale

- **Target:** one private instance for a small team of **fewer than 50 users**.
- **Registration is closed.** The instance admin creates users or sends email invitations. There is no self sign-up.
- **Roles:**
  - **Instance admin:** manages users, runners, settings, and the audit log.
  - **Group and project roles:** `Guest < Reporter < Developer < Maintainer < Owner`. Roles are inherited down the group tree.

### Personas
| Persona | Needs |
|---|---|
| Developer | Push code, open MRs, review, see CI status, pull images |
| Maintainer | Protect branches, manage CI variables, approve and merge, manage releases and images |
| Admin | Onboard users, register runners, enforce 2FA, read the audit log, back up the instance |

## 4. Functional requirements

Priority: **P0** is required for MVP, **P1** is required for v1.0, and **P2** is nice to have in v1.x.

### 4.1 Accounts and authentication
| ID | Requirement | P |
|---|---|---|
| AUTH-1 | Username/email + password login. Passwords are hashed with Argon2id. Password policy: at least 12 characters, checked against a breached-password list (local k-anonymity HIBP dataset optional). | P0 |
| AUTH-2 | TOTP 2FA (RFC 6238), with 10 one-time recovery codes that are stored hashed. | P0 |
| AUTH-3 | WebAuthn/passkeys, both as a second factor and for passwordless login. | P0 |
| AUTH-4 | The admin can **enforce 2FA** for the whole instance or for one group, with a configurable grace period. | P0 |
| AUTH-5 | Sessions live on the server in Postgres. The session cookie is `HttpOnly; Secure; SameSite=Lax`, has an idle timeout and an absolute timeout, and users can list and revoke their sessions. | P0 |
| AUTH-6 | Personal access tokens (PATs) with **scopes** (`read_api`, `api`, `read_repository`, `write_repository`, `read_registry`, `write_registry`, `read_package`, `write_package`). An expiry date is mandatory, up to 365 days. Only a hash is stored, and every token carries the prefix `bgt_`. | P0 |
| AUTH-7 | Project and group access tokens and deploy tokens (bot users with scopes). | P1 |
| AUTH-8 | SSH key management for users, plus deploy keys (read-only or read/write) per project. Ed25519 and ECDSA keys are accepted, and RSA keys only if they are 3072 bits or longer. | P0 |
| AUTH-9 | GPG and SSH **commit signature verification**, shown as a "Verified / Unverified" badge on commits. | P1 |
| AUTH-10 | Email verification, password reset, and the invitation flow, all over SMTP. | P0 |
| AUTH-11 | Rate limits and lockout on login, 2FA, and token endpoints. | P0 |

### 4.2 Groups, projects, and permissions
| ID | Requirement | P |
|---|---|---|
| GRP-1 | Groups can nest subgroups (maximum depth 10). Paths look like `group/sub/project`. | P0 |
| GRP-2 | Members have a role on a group or project. The effective role is the highest one inherited from any ancestor. | P0 |
| GRP-3 | Each project's visibility is `private` or `internal` (visible to any logged-in user). There is no public visibility in v1. | P0 |
| GRP-4 | Projects can be transferred and renamed. Old paths redirect, and Git clone URLs redirect too. | P1 |
| GRP-5 | Projects can be archived or deleted. Deletion is soft, with a 7-day restore window. | P1 |

### 4.3 Repositories
| ID | Requirement | P |
|---|---|---|
| REPO-1 | Create a project with an empty repo, or with a README, `.gitignore`, and license. | P0 |
| REPO-2 | Git over **smart HTTPS** (PAT or password + 2FA blocked → PAT required) and **SSH** (embedded SSH server). | P0 |
| REPO-3 | Browse the tree and files with syntax highlighting, and render Markdown. Also provide blame, history, compare, raw download, and archive download (zip/tar.gz). | P0 |
| REPO-4 | Branch and tag management, including creating and deleting from the UI. | P0 |
| REPO-5 | **Protected branches and tags**, with rules for who can push and merge, no force-push, no deletion, required signed commits, and required MR approvals. These rules are enforced in a pre-receive hook. | P0 |
| REPO-6 | Git LFS with the batch API and locking API, stored on local disk. | P1 |
| REPO-7 | Import a repo from a GitLab or GitHub URL, with optional credentials. Issues and MRs can also be imported from GitLab through its API. | P1 |
| REPO-8 | Pull mirroring on a schedule and push mirroring after each push, with credentials stored encrypted. | P1 |
| REPO-9 | Edit files in the web UI as a single-file commit. | P2 |
| REPO-10 | Releases: a release attaches notes and asset links to a tag. | P2 |

### 4.4 Merge requests and code review
| ID | Requirement | P |
|---|---|---|
| MR-1 | Create an MR from a source branch to a target branch (same project, or from a fork if forking is enabled). Each MR has a title, a Markdown description, draft status, assignees, reviewers, labels, and a milestone. | P0 |
| MR-2 | Diff view (unified and split) with syntax highlighting, a file tree, and per-file "viewed" state. | P0 |
| MR-3 | Inline comments on diff lines and line ranges, threaded discussions, resolvable threads, and suggestions ("apply suggestion"). | P0 |
| MR-4 | Approvals: the required count comes from the protected branch rule. Approvals reset when new commits are pushed (configurable). | P0 |
| MR-5 | Merge strategies: merge commit, squash, or fast-forward (rebase). "Merge when pipeline succeeds" is supported, and so is deleting the source branch after merge. | P0 |
| MR-6 | Merge-ability checks: conflicts, pipeline status, unresolved threads, approvals, and draft status. | P0 |
| MR-7 | MR pipeline status and job list shown inline. | P0 |
| MR-8 | MR versions: compare any two pushes. | P1 |
| MR-9 | Close or reopen MRs, and link MRs to issues with `Closes #12`. | P0 |

### 4.5 Issues, boards, wiki, and snippets
| ID | Requirement | P |
|---|---|---|
| ISS-1 | Issues have a title, Markdown description, assignees, labels (project- and group-level, including scoped `key::value` labels), a milestone, a due date, and can be confidential. | P0 |
| ISS-2 | Comments, an activity timeline, @mentions, `#ref` and `!ref` cross-links, and emoji reactions. | P0 |
| ISS-3 | Issue list with filters (author, assignee, label, milestone, state, text), saved sorts, and bulk edit. | P0 |
| ISS-4 | Milestones (project and group) with progress shown. | P1 |
| ISS-5 | **Kanban boards** built from label lists, with drag and drop to move issues between lists and to reorder them. Boards exist for both projects and groups. | P1 |
| ISS-6 | Issue templates and MR templates from `.bigit/issue_templates/*.md`. | P2 |
| WIKI-1 | Each project has a wiki backed by a separate Git repo (`project.wiki.git`), with Markdown pages, a sidebar, page history, and the ability to clone it. | P1 |
| SNIP-1 | Personal and project snippets with one or more files and syntax highlighting. Their visibility follows the project. | P1 |

### 4.6 CI/CD
| ID | Requirement | P |
|---|---|---|
| CI-1 | Pipelines are defined in `.bigit-ci.yml`, a **subset compatible with GitLab CI** (see `docs/CI_SPEC.md`). `.gitlab-ci.yml` is accepted as a fallback. | P0 |
| CI-2 | Triggers: push, MR (merge-request pipelines), tag, manual run from the UI, schedules (cron), and an API trigger token. | P0 (schedules P1) |
| CI-3 | Stages, `needs` (a DAG), `rules`, `when` (`on_success`, `manual`, `always`, `on_failure`), `allow_failure`, `retry`, `timeout`, `parallel: N`, `extends`, `include: local`, `default`, `variables`, `services`, `image`, `before_script`/`script`/`after_script`. | P0 |
| CI-4 | **Runner** (`bigit-runner`, a separate Rust binary) with a **Docker executor** and a **shell executor**. Each runner registers with a registration token, can run jobs concurrently, and carries tags. Runners can be instance-wide, group-level, or project-level. | P0 |
| CI-5 | Logs stream live to the UI with ANSI colors and collapsible sections, and masked variables are redacted. | P0 |
| CI-6 | **Artifacts** with `paths`, `expire_in`, `when`, and `reports: junit`. Artifacts can be downloaded and browsed. Jobs fetch artifacts from upstream jobs through `needs` or `dependencies`. | P0 |
| CI-7 | **Cache** with a key, paths, and a policy (`pull`, `push`, `pull-push`). The cache is stored on the server. | P1 |
| CI-8 | **CI/CD variables and secrets** at the project, group, and instance levels, with `masked`, `protected` (exposed only to protected refs), and `file`-type flags. Secrets are encrypted at rest. | P0 |
| CI-9 | `CI_JOB_TOKEN` is a short-lived token scoped to the job's project. It can clone repos, push and pull to the registry, publish packages, and download artifacts. | P0 |
| CI-10 | Pipeline status badges and commit status shown in MRs and on commits. | P1 |
| CI-11 | Retry and cancel jobs and pipelines. Manual jobs have a "Run" button. | P0 |
| CI-12 | JUnit test report summary on MRs. | P2 |

### 4.7 Container registry (`bigit-docker.nshub.net`)
| ID | Requirement | P |
|---|---|---|
| REG-1 | Conforms to the OCI Distribution Spec v1.1, including the referrers API, chunked and monolithic uploads, cross-repo mount, and manifest lists/indexes. | P0 |
| REG-2 | Image names follow the project path: `bigit-docker.nshub.net/group/sub/project[/name]:tag`. | P0 |
| REG-3 | Docker token auth. The flow is `docker login` (PAT, deploy token, or `CI_JOB_TOKEN`), then the API issues a short-lived JWT (ES256) holding repo and action scopes. | P0 |
| REG-4 | UI: lists repositories, tags, digests, sizes, and creation times, and lets users delete tags. | P0 |
| REG-5 | Tag **cleanup policies** (keep N, regex, older than) and **garbage collection** of unreferenced blobs, run by the admin or on a schedule. | P1 |
| REG-6 | **Vulnerability scanning** runs with Trivy (in server mode) on every push and on a nightly rescan. Results appear by severity in the UI, and the MR shows a summary when a pipeline pushes an image. | P1 |
| REG-7 | **Cosign signatures.** Signatures and attestations are stored as OCI referrers, and the UI shows a "Signed / Verified" badge checked against the project's trusted public keys. An optional project setting **blocks pulling unsigned images**. | P1 |

### 4.8 Package registries
| ID | Requirement | P |
|---|---|---|
| PKG-1 | **npm** registry, scoped per project or group, which supports `npm publish` and `npm install` with a token. | P1 |
| PKG-2 | **Cargo** registry: a sparse index (`sparse+https://bgit.nshub.net/api/v1/packages/cargo/{group}/index/`) plus publish, yank, and download. | P1 |
| PKG-3 | **Generic** packages: `PUT/GET /api/v1/projects/:id/packages/generic/:name/:version/:file`. | P1 |
| PKG-4 | Package UI showing versions, files, the README, and install instructions, with the ability to delete. | P1 |

### 4.9 Notifications, webhooks, and search
| ID | Requirement | P |
|---|---|---|
| NOT-1 | Email notifications over SMTP for mentions, assignments, review requests, MR and issue updates, failed pipelines, and security events (new login, 2FA change, new token). Users set their notification level per project and group. | P0 |
| NOT-2 | In-app notification inbox (to-do list). | P1 |
| NOT-3 | Telegram notifications: an administrator sets up a bot, users connect their Telegram account and choose the events they receive (pushes, pipelines, jobs, issues, merge requests, mentions, security alerts). | P1 |
| INT-1 | MCP server: AI clients (Claude, Codex) work with the instance as a user, through tokens with chosen permissions, selected projects and groups (all by default) and a mandatory IP allowlist. Never more access than the token's owner. | P1 |
| HOOK-1 | Project and group webhooks for push, tag, MR, issue, note, pipeline, job, and registry push events. Each delivery is signed with HMAC-SHA256 (`X-BiGit-Signature`), retried with backoff, and logged, and it can be re-delivered. | P0 |
| HOOK-2 | SSRF protection: webhook targets that resolve to private or loopback addresses are blocked unless the admin allowlists them. | P0 |
| SRCH-1 | Global search across projects, issues, MRs, and users, respecting permissions. | P1 |
| SRCH-2 | **Code search** over the default branch of each repo (Tantivy index), with filters for language and path. | P1 |

### 4.10 Administration
| ID | Requirement | P |
|---|---|---|
| ADM-1 | Admin area to manage users (create, invite, block, impersonate with an audit record, reset 2FA), groups, projects, and runners. | P0 |
| ADM-2 | **Audit log** that only grows (append-only, hash-chained rows) for authentication events, permission changes, token creation and revocation, settings changes, protected-branch changes, registry deletes, and admin actions. It is filterable and can be exported to CSV and JSON. | P0 |
| ADM-3 | Instance settings: SMTP, 2FA enforcement, default visibility, maximum artifact and LFS sizes, retention, and the webhook allowlist. | P0 |
| ADM-4 | System health page (DB, disk usage, background job queue, runner status, Trivy status). | P1 |
| ADM-5 | `bigit-admin` CLI for backup and restore (DB dump plus data directory), user recovery, and rotating secrets and keys. | P1 |

### 4.11 AI assist (Claude Code CLI / Codex CLI) — see `docs/AI_AGENTS.md`
AI tasks run as **jobs on a dedicated `agent` executor** in `bigit-runner`. The executor runs `claude -p` or `codex exec` in headless mode, inside a sandboxed container, using the CLI login that already exists on the runner host. Each project chooses its backend (`claude` or `codex`), and users can override the choice per request. The whole module sits behind a feature flag (`ai.enabled`).

| ID | Requirement | P |
|---|---|---|
| AI-1 | **AI MR review**: an automatic review when an MR is opened or marked ready (project setting), or on demand. `@bigit-bot` posts inline comments and a summary note, and never approves or merges. | P1 |
| AI-2 | **`@bigit-bot` mentions** in issue and MR comments. `@bigit-bot <question>` answers about the code, and `@bigit-bot implement` (on issues) creates branch `ai/issue-<iid>` and opens a **draft MR** that links the issue. Only users with Developer access or above can trigger it. | P1 |
| AI-3 | **Fix failed pipeline**: a "Fix with AI" button on failed jobs. The agent gets the job log and repo and opens a draft MR against the source branch. | P1 |
| AI-4 | **Writing helpers**: generate an MR title and description from the diff, generate release notes between tags, suggest issue labels and duplicates, convert `.gitlab-ci.yml` or a GitHub Actions workflow into `.bigit-ci.yml`, and open CVE-fix MRs from Trivy findings. | P2 |
| AI-5 | **Guardrails**: the bot is a real user (`bigit-bot`) with a job-scoped token. It can only comment and push to `ai/*` branches, so it can never push to protected branches (a chat's commit is made by the server as the member, AI-7). It never sees protected or masked CI secrets, and it treats issue and MR text as untrusted input. Every AI action is recorded in the audit log, and per-user and per-project quotas apply. | P1 |
| AI-6 | **AI tasks UI**: each task shows its live log, status, cost and duration if the CLI reports them, and links to the comments or MR it produced. Admins can see the agent runner's status and pause AI globally. | P1 |
| AI-7 | **AI chat**: a chat in each project, like the Claude Code or Codex CLI. The agent's change is committed to the default branch as the member who asked (they must be allowed to push there) and deployed by the project's pipeline. The chat shows the agent's steps, the commit, the pipeline and its manual jobs. The member chooses per message whether BGit also starts the deploy jobs; otherwise deployments wait for a person. The project's site can be opened next to the chat to use it and to put notes on elements and areas, which the agent gets with the message. A failed pipeline is repaired automatically up to three times. | P1 |

## 5. Non-functional requirements

### 5.1 Security (details in `docs/SECURITY.md`)
- `#![forbid(unsafe_code)]` in every first-party crate. Every PR runs `cargo audit` and `cargo deny`, and every PR runs `npm audit` / `pnpm audit` (moderate or above fails).
- Responses carry a CSP with nonces and no `unsafe-inline` scripts, plus HSTS (preload-ready), `X-Content-Type-Options`, `Referrer-Policy`, `Permissions-Policy`, and `frame-ancestors 'none'`.
- Every state-changing request using cookie authentication is protected against CSRF.
- Every input is validated at the API boundary, and SQL is parameterized only (SQLx compile-time checked queries).
- Secrets (CI variables, mirror credentials, webhook secrets, TOTP seeds) are encrypted at rest with XChaCha20-Poly1305 under a master key from env or file, with key versioning for rotation.
- User-generated Markdown is sanitized on the server (ammonia). Raw HTML is limited to an allowlist of harmless elements.
- Uploaded and raw files are served with `Content-Disposition: attachment` or from a sandboxed path, so stored XSS is not possible.
- CI jobs are isolated. Each Docker executor job gets a fresh container, runs as a non-root user by default, has privileged mode turned off, and has its own network. Privileged mode exists only as an explicit opt-in on the runner.

### 5.2 Performance (on a 4 vCPU / 8 GB VPS)
- p95 API latency under 150 ms for reads and under 300 ms for writes. A cold page load takes under 2 s, and route transitions take under 300 ms.
- Cloning a 1 GB repo is limited by network speed, not CPU.
- The instance handles 50 concurrent users and 10 concurrent CI jobs on separate runner hosts.
- **Performance is a first-class requirement.** The Rust backend and the PostgreSQL schema and queries must be fully optimized: no N+1 queries, every hot query backed by an index and checked with `EXPLAIN`, keyset pagination, bounded memory, streaming for large payloads, and no blocking work on the async runtime. See `docs/ARCHITECTURE.md` → "Performance engineering".

### 5.3 Reliability and operations
- `docker compose up -d` brings the whole stack up, and Caddy obtains TLS for both domains automatically.
- Database migrations run automatically at startup and only move forward.
- A nightly backup job runs, and there is a documented restore procedure that is tested in CI.
- Metrics are exposed in Prometheus format at `/metrics` (internal only). Logs are JSON (tracing).

### 5.4 UX
- **GitLab-familiar, modern look.** The information architecture, page structure, navigation, URL scheme, terminology, and workflows follow self-hosted GitLab, so anyone who has used GitLab can work in BGit without training. The visual design is modern and clean (shadcn/ui, Tailwind), not a copy of GitLab's styling or branding. See `docs/FRONTEND.md` → "GitLab-familiar structure".
- Next.js App Router with shadcn/ui and Tailwind. Dark and light modes follow the system setting.
- A command palette (⌘K / Ctrl+K) for navigation and actions, plus keyboard shortcuts (`g p`, `g i`, `g m`, `/` for search, `t` for the file finder).
- Responsive layout down to 375 px. Meets WCAG 2.1 AA.
- Real-time updates for pipelines, job logs, and MR status over SSE.

## 6. Success metrics (v1.0)
- Every P0 and P1 requirement is implemented, with e2e tests for the main user flows.
- The team migrates its real GitLab projects, including CI, with fewer than 5% of `.gitlab-ci.yml` files needing edits.
- There are no high or critical findings from `cargo audit`, `pnpm audit`, Trivy on the BGit images, or an OWASP ZAP baseline scan.

## 7. Milestones
See `docs/ROADMAP.md`. In short: **M0** scaffolding → **M1** auth and groups → **M2** Git hosting → **M3** MRs and issues → **M4** CI and runner → **M5** container registry → **M6** packages, webhooks, and search → **M7** boards, wiki, snippets, mirroring, and LFS → **M8** AI assist → **M9** hardening and release.

## 8. Related documents
- `docs/ARCHITECTURE.md`: system design, crates, request routing
- `docs/DATA_MODEL.md`: database schema
- `docs/API.md`: REST API conventions and endpoint catalog
- `docs/SECURITY.md`: threat model and controls
- `docs/CI_SPEC.md`: `.bigit-ci.yml` subset and the runner protocol
- `docs/REGISTRY.md`: OCI registry, token auth, scanning, signing
- `docs/FRONTEND.md`: UI architecture and design system
- `docs/DEPLOYMENT.md`: Docker Compose, Caddy, DNS, backups
- `docs/AI_AGENTS.md`: AI assist design (agent executor, bot, guardrails)
- `docs/ROADMAP.md`: milestones and task breakdown
- `AGENTS.md`: rules for coding agents working in this repo
