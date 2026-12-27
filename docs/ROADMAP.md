# BGit — Roadmap & Task Breakdown

Each milestone ends with a **gate**. Every gate requires:
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace`
- `pnpm lint`, `pnpm typecheck`, `pnpm test`, and the milestone's Playwright e2e specs
- `docker compose up` working locally

Workstreams (used for parallel agents): **BE** (backend core/API), **GIT**, **CI** (planner + runner), **REG** (registry + packages), **FE** (web), **OPS** (deploy, CI, security tooling).

---

## M0 — Scaffolding (foundation, done first and sequentially)
- [x] OPS: Cargo workspace with all crates from ARCHITECTURE.md §2 as stubs, `rust-toolchain.toml` (stable), `deny.toml`, `#![forbid(unsafe_code)]`
- [x] OPS: `web/` Next.js 15 + TS strict + Tailwind v4 + shadcn/ui init, ESLint and Prettier, Vitest, Playwright in `/e2e`
- [x] OPS: `deploy/docker-compose.dev.yml` (postgres, trivy, mailpit), plus `deploy/docker-compose.yml` and `Caddyfile` for production
- [x] OPS: Dockerfiles (multi-stage, non-root) for `bigit` and `bigit-web` and for `bigit-runner` + helper
- [x] OPS: GitHub/BGit CI pipeline running all gates, `cargo deny`, `cargo audit`, and `pnpm audit`
- [x] BE: config loading (TOML + env + `_FILE` secrets), tracing, error type → problem+json, Axum app skeleton with middleware stack (request-id, timeouts, body limit, security headers), `/-/health`
- [x] BE: SQLx pool + first migration + `jobs` queue + worker loop skeleton
- [x] BE: utoipa OpenAPI generation, then FE: `pnpm gen:api` typed client
- [x] FE: BGit mark, wordmark, app icons and plain-text mail branding
- [x] FE: app shell (top bar, sidebar, theme toggle, command palette stub), login page layout
- **Gate:** `docker compose -f deploy/docker-compose.dev.yml up` starts the stack. Health is green, and the web shell renders.

## M1 — Identity, groups, projects, admin basics
- [x] BE: users, sessions, login, logout, CSRF, password hashing, rate limiting
- [x] BE: TOTP, recovery codes, WebAuthn (register, login, passwordless), sudo mode, 2FA enforcement
- [x] BE: PATs with scopes and expiry, SSH key CRUD, GPG key CRUD
- [x] BE: namespaces and groups (nested), projects CRUD, members, the policy engine with a permission matrix test
- [x] BE: audit log (hash chain, trigger) wired into every auth and admin action
- [x] BE: SMTP mailer, invitations, password reset, email verification, security notification emails
- [x] BE: admin users, settings, and audit endpoints, plus the `bigit admin create-admin|init` CLI
- [x] BE: deploy keys, group settings/rename/transfer/delete/restore, self-service TOTP disable and recovery code regeneration, user picker
- [x] FE: login + 2FA + passkey flows, profile pages (security, tokens, keys, sessions), group and project creation, members UI, admin users, settings, and audit
- **Gate:** e2e covers invite → accept → enroll TOTP → create group/subgroup/project → add member. The authz matrix tests pass.

## M2 — Git hosting
- [x] GIT: bare repo init and storage layout, gix read API (tree, blob, commits, diff, blame, compare, refs), archive generation
- [x] GIT: smart HTTP (upload-pack/receive-pack, protocol v2), auth (PAT, job token, deploy token)
- [x] GIT: embedded SSH server (russh), key auth, and command routing
- [x] GIT: `bigit-hooks` + internal pre/post-receive API, protected branches and tags enforcement, push size limits
- [x] GIT: commit signature verification (GPG via rPGP, SSH sigs)
- [x] BE: branches, tags, and protected-refs API, and project redirects on rename
- [x] FE: repo overview, tree, blob (Shiki), blame, commits, commit view, compare, branches, tags, protected branch settings, clone box, file finder
- **Gate:** e2e covers clone, push over HTTPS and SSH, a protected branch rejecting a force-push, browsing a file, and a verified signed commit badge.

## M3 — Merge requests & issues
- [x] BE: Markdown pipeline (comrak + ammonia, refs, mentions), uploads
- [x] BE: issues, labels (scoped), milestones, assignees, notes and discussions, reactions, to-dos, cross-references
- [x] BE + GIT: MRs with versions, diff API (with positions), mergeability checks (merge-tree), merge, squash, and FF/rebase, approvals, suggestions apply, `Closes #` on merge
- [x] BE: email notifications plus notification settings, and the SSE event stream
- [x] BE, FE: Telegram notifications with per-event choices (NOT-3)
- [x] FE: issue list and detail, MR list, create, and detail (overview, commits, changes), the diff viewer with inline comments and suggestions, the merge widget, the Markdown editor, and the to-do inbox
- **Gate:** e2e covers opening an MR, commenting inline, applying a suggestion, approving, merging (all 3 methods), and the linked issue closing.

## M4 — CI/CD & runner
- [x] CI: YAML parser + validator (full CI_SPEC §2 subset), includes, extends, rules engine, parallel and matrix, a lint API, fuzz targets
- [x] CI: pipeline creation on push, MR, tag, web, and API trigger, the scheduler, status aggregation, interruptible, resource_group
- [x] CI: runner API (register, request, trace, state, artifacts, cache), job token
- [x] CI: `bigit-runner` with docker executor (bollard, services, helper image) and shell executor, masking, graceful shutdown
- [x] BE: CI variables (instance, group, project; masked, protected, file), schedules (cron), trigger tokens, commit statuses, badges, artifact expiry job
- [x] FE: pipeline list and graph, job log (live ANSI, sections), artifacts browser, CI variables settings, runners pages, CI editor with lint, MR pipeline widget
- [x] BE, FE: Admin CI/CD runner workload and instance-wide Pipelines and Jobs lists
- **Gate:** e2e covers a push that runs a 3-stage pipeline with a service and artifacts on a real runner, a masked secret hidden in the log, "merge when pipeline succeeds", and a scheduled pipeline firing.

## M5 — Container registry
- [x] REG: OCI distribution server (all endpoints, chunked upload, mount, referrers), with storage and blob links
- [x] BE: the token endpoint (JWT ES256, JWKS), registry events (in-process, see DECISIONS.md), the registry API for the UI, and cleanup policies + GC jobs
- [x] REG: Trivy scan job and reports, plus cosign verification (RustCrypto, see DECISIONS.md), trusted keys, and `require_signed_images` enforcement
- [x] FE: registry pages, scan and signature badges, CVE drawer, cleanup policy settings, signing keys settings
- [x] OPS: run the OCI conformance suite in CI
- **Gate:** the conformance suite passes. `docker login/push/pull` with a PAT and with `CI_JOB_TOKEN` (Kaniko in a pipeline) work. A scan appears, and an unsigned pull is blocked when the policy is on.

## M6 — Packages, webhooks, search
- [x] REG: npm, cargo (sparse index), and generic package registries (backend, UI API and real-client tests)
- [x] FE: packages UI (list, package page with files, README, install snippets, delete, settings)
- [x] BE: webhooks (events, HMAC, retries, delivery log, redeliver) with SafeClient SSRF protection
- [x] BE: Tantivy search (projects, issues, MRs, users, code on the default branch), index jobs
- [x] FE: webhook settings and delivery log, global search page and palette integration, code search results with highlights
- **Gate:** `npm publish/install` and `cargo publish` plus a dependency fetch work against BGit, a webhook delivery is verified with its HMAC, and code search finds symbols.

## M7 — Boards, wiki, snippets, mirroring, LFS, import
- [x] BE + FE: Kanban boards (project and group, label lists, drag and drop, reorder)
- [x] GIT + FE: wiki (git-backed, pages, sidebar, history, clone)
- [x] BE + FE: snippets (multi-file, versioned)
- [x] GIT: Git LFS (batch, transfer, locks, SSH `git-lfs-authenticate`)
- [x] GIT + BE: pull and push mirroring, plus import from a GitLab or GitHub URL (repo) and the GitLab API (issues, MRs, labels, milestones) (API and background runs; settings and import pages are FE work)
- [x] BE + FE: releases (P2) and web file edit (P2), if time allows
- **Gate:** e2e covers the board drag and drop, a wiki edit, an LFS push and pull, a GitLab project import with its issues, and a pull mirror syncing.

## M8 — AI assist
- [x] CI: `agent` executor in `bigit-runner` (sandbox image, CLI config mounts, egress allowlist, structured output validation)
- [x] BE: `bigit-bot` user, `ai_tasks`, quotas, AI job token restrictions, mention parsing, triggers, and the results applier (discussions, `ai/*` branch, draft MR)
- [x] BE: prompt templates for each kind with untrusted-content fencing, and output JSON schemas
- [x] BE, CI, FE: AI chat (AI-7): conversations whose changes are committed to the default branch as the requester, live steps, manual jobs in the chat, automatic repair of failed pipelines
- [x] BE, FE, OPS: AI chat (AI-7): the project's site next to the chat with notes on elements and areas, commit only or commit and deploy per message, search, rename and delete of chats
- [x] FE: AI buttons (MR review, implement, fix job, generate description and release notes, CI convert, CVE fix), the AI tasks page, project and admin AI settings
- **Gate:** with a stub "fake-agent" backend in tests, every kind produces the right output. A manual smoke test runs with the real `claude` and `codex` on the agent runner. A prompt-injection test confirms that issue text cannot make the bot push to `main` or read variables.

## M9 — Hardening & 1.0 release
- [x] INT-1: choose projects and groups per MCP token on create and edit, defaulting to all accessible resources
- [ ] OPS: OWASP ZAP baseline in CI, fuzzing run, Trivy on own images, cosign-signed release images, SBOM
- [x] OPS: backup and restore commands plus a restore test in CI, `bigit admin rotate-key`, the monitoring profile (restore test passed locally; the hosted CI job has not run yet)
- [ ] BE: performance pass (query plans, indexes, N+1 checks), load test with k6 (50 users, 10 concurrent jobs)
- [x] Docs: user guide (`/-/help` rendered from `docs/user/*.md`), admin guide, migration-from-GitLab guide
- [x] FE: accessibility audit (axe in Playwright), responsive pass, empty and error states, keyboard shortcuts help (`?`)
### Settings parity with GitLab CE (owner request, 2026-12-15)
Audit of every project and group settings page against GitLab Community Edition. Paid-only GitLab features and recorded omissions (public visibility, forks, Service Desk, Pages, OAuth applications) stay out.

Frontend on existing endpoints:
- [x] FE-S1: group Settings → General page (`/<group>/-/settings/general`, 404 today): name, path with redirect warning, description; sidebar entry and header button
- [x] FE-S2: group General → Permissions: two-factor policy moved from the group overview (sudo kept)
- [x] FE-S3: group General → Advanced: transfer, delete (type the path, password), restore page `/groups/restore`
- [x] FE-S4: project General restructure: open to Maintainers with Owner-only blocks, Expand sections, path under Advanced, danger zone, stay on page with a toast, delete for archived projects
- [x] FE-S5: project features block: wiki and snippets switches, registry/packages/LFS switches; sidebar hides disabled features
- [x] FE-S6: Repository settings as its own page (out of the code browser): protected branches and protected tags split, dead "Require Code Owner approval" control removed
- [x] FE-S7: deploy keys UI (AUTH-8)
- [x] FE-S8: deploy tokens moved from Access tokens to Repository settings
- [x] FE-S9: quick fixes: registry quota meter, clone URLs from the API, mirroring cross-link, uniform role gating and headings on settings pages

Backend contracts, then UI:
- [ ] BE-S10 + FE-S11: project `description`, `default_branch`, `issues_enabled`, `merge_requests_enabled`, `jobs_enabled` on PATCH and in responses; UI for each
- [ ] S12: group `visibility` in responses and on create (frontend discriminator first); rule for projects inside private groups
- [ ] S13: registry push webhook events (HOOK-1)
- [ ] S14 + S15: group access tokens and group deploy tokens (AUTH-7), with pages
- [ ] S16: verify CI cache isolation between protected and unprotected branches; `ci_separated_caches` if needed
- [ ] S17: CI defaults: git strategy and depth, keep latest artifacts, public pipelines (or ADR)
- [ ] S18: merge, squash and suggestion commit message templates; auto-resolve outdated threads; auto-close referenced issues
- [ ] S19: semi-linear merge method; merge request link printed on push
- [ ] S20: project and group avatars (done 2026-12-19); topics (open)
- [ ] S21: group defaults: default branch name, default branch protection, project creation level (ADR for subgroup creation level)
- [ ] S22: usage quotas pages and project housekeeping
- [ ] S23: duplicate-package setting and package/container protection rules
- [ ] S24: ADR on badges (conflicts with CSP `img-src 'self'`) and on integrations


- [x] BE/FE: live updates on every page: area topics on the event stream published by database triggers from every writer, one shared `EventSource` per tab, route-derived subscriptions and query invalidation (API.md "Page areas", ARCHITECTURE.md §5)
- **Gate:** every P0 and P1 requirement in PRD.md is checked off and every security checklist item in SECURITY.md is verified. Tag `v1.0.0`.
