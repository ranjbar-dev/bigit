# Requirements status

Traceability for every requirement in `PRD.md`. Statuses: NOT STARTED, IN PROGRESS, IMPLEMENTED, VERIFIED, BLOCKED.

A requirement is VERIFIED only after its behavior was tested in the current assignment (automated gate or a real client), with the commit named. IMPLEMENTED means the code exists and the previous session reported passing gates, but it has not been re-verified here yet.

Last updated: 2026-12-14, at commit `7f44437`.

## 4.1 Accounts and authentication

| ID | P | M | Status | Implementation | API / routes | Tests | Remaining work | Commit |
|---|---|---|---|---|---|---|---|---|
| AUTH-1 | P0 | M1 | IMPLEMENTED | `bigit-server/src/identity`, `bigit-crypto` | `POST /auth/login`, `/login` | identity tests, `e2e/identity.spec.ts` | Re-run gates | 2a6bdc1 |
| AUTH-2 | P0 | M1 | IMPLEMENTED | `identity` | `/user/totp/*`, `/-/profile/security` | identity tests, e2e | Re-run gates | 2a6bdc1 |
| AUTH-3 | P0 | M1 | IMPLEMENTED | `identity/passkeys.rs` | `/auth/webauthn/*`, `/user/webauthn/*` | `e2e/passkeys.spec.ts` | Re-run gates | 2a6bdc1 |
| AUTH-4 | P0 | M1 | IMPLEMENTED | `identity`, `admin.rs` | `/admin/settings`, group PATCH | enforcement tests | Re-run gates | c036e7d |
| AUTH-5 | P0 | M1 | VERIFIED (local) | `identity`, `identity/profile.rs`, `bigit-db/src/profile.rs` | `/user`, `/user/sessions`, `/-/profile/*` | profile and identity tests, `e2e/profile.spec.ts` (17/17 suite) | Production deployment | 753779e, f0f62ae |
| AUTH-6 | P0 | M1 | IMPLEMENTED | `tokens.rs` | `/user/tokens`, `/-/profile/tokens` | token tests | Re-run gates | 26ff2ad |
| AUTH-7 | P1 | M2 | IMPLEMENTED | `repo_tokens.rs` | `/projects/:id/access_tokens`, `/deploy_tokens` | transport tests | Group access tokens; re-run gates | 1b32661 |
| AUTH-8 | P0 | M1/M2 | IMPLEMENTED | `ssh_keys.rs` | `/user/ssh_keys`, `/-/profile/ssh-keys` | key tests | Deploy keys per project (verify) | 26ff2ad |
| AUTH-9 | P1 | M2 | VERIFIED (local) | `bigit-git/src/openpgp.rs` (rPGP), `signatures.rs` | commit signature endpoint | `bigit-git/tests/openpgp.rs`, `signatures::tests`, `e2e/pgp.spec.ts` on the rebuilt Compose stack | Production deployment | 53e8135 |
| AUTH-10 | P0 | M1 | IMPLEMENTED | `identity`, `bigit-mail`, `bigit-worker` | `/auth/password/*`, `/auth/invitations/*`, `/user/email*`, `PUT /user/password` | identity and profile tests, `e2e/profile.spec.ts` (email and password change through Mailpit) | Production mail relay delivery to the internet is untested | 753779e |
| AUTH-11 | P0 | M1 | IMPLEMENTED | `identity` rate limiter | login, MFA, token endpoints | identity tests | Re-run gates | 2a6bdc1 |

## 4.2 Groups, projects, and permissions

| ID | P | M | Status | Implementation | API / routes | Tests | Remaining work | Commit |
|---|---|---|---|---|---|---|---|---|
| GRP-1 | P0 | M1 | IMPLEMENTED | `namespaces.rs` | `/groups`, `/groups/new` | namespace tests, e2e | Re-run gates | 53ff7ef |
| GRP-2 | P0 | M1 | IMPLEMENTED | `bigit-core` policy | members endpoints | permission matrix | Re-run gates | 53ff7ef |
| GRP-3 | P0 | M1 | IMPLEMENTED | `namespaces.rs` | `/projects` | authz tests | Re-run gates | 53ff7ef |
| GRP-4 | P1 | M1/M2 | IMPLEMENTED | `namespaces/lifecycle.rs`, `transport.rs` | transfer, rename, redirects | lifecycle tests, `e2e/git.spec.ts` | Re-run gates | 0f69ce2 |
| GRP-5 | P1 | M1 | IMPLEMENTED | `namespaces/lifecycle.rs` | archive, delete, restore | lifecycle tests | Purge job after 7 days (verify) | 28d2933 |

## 4.3 Repositories

| ID | P | M | Status | Implementation | API / routes | Tests | Remaining work | Commit |
|---|---|---|---|---|---|---|---|---|
| REPO-1 | P0 | M2 | IMPLEMENTED | `repository.rs`, `bigit-git` | project create | browse tests | Re-run gates | 6dd0e08 |
| REPO-2 | P0 | M2 | IMPLEMENTED | `transport.rs`, `transport/ssh.rs` | smart HTTP, SSH | `e2e/git.spec.ts` | Re-run gates | 0f69ce2 |
| REPO-3 | P0 | M2 | IMPLEMENTED | `browse.rs`, `web` repo pages | repository endpoints, `/-/tree`, `/-/blob` | browse tests | Re-run gates | 4e1a508 |
| REPO-4 | P0 | M2 | IMPLEMENTED | `refs.rs` | branches, tags | refs tests | Re-run gates | 1b32661 |
| REPO-5 | P0 | M2 | IMPLEMENTED | `refs/hooks.rs`, `bigit-hooks` | protected_refs | refs tests, e2e | Required MR approvals depend on M3 | 1b32661 |
| REPO-6 | P1 | M7 | NOT STARTED | | | | Git LFS batch, transfer, locks | |
| REPO-7 | P1 | M7 | NOT STARTED | | | | Import from GitLab and GitHub | |
| REPO-8 | P1 | M7 | NOT STARTED | | | | Pull and push mirroring | |
| REPO-9 | P2 | M7 | NOT STARTED | | | | Web file edit | |
| REPO-10 | P2 | M7 | NOT STARTED | | | | Releases | |

## 4.4 Merge requests and code review

| ID | P | M | Status | Remaining work |
|---|---|---|---|---|
| MR-1 | P0 | M3 | VERIFIED (local) | Create with metadata; `e2e/merge-requests.spec.ts`; 50a27ff |
| MR-2 | P0 | M3 | VERIFIED (local) | Diff viewer, file tree, viewed state; e2e; 50a27ff |
| MR-3 | P0 | M3 | VERIFIED (local) | Inline comments, threads, suggestions applied as commits; e2e; 50a27ff |
| MR-4 | P0 | M3 | VERIFIED (local) | Approvals, reset on push, protected-branch approval rule; e2e; faa3504 |
| MR-5 | P0 | M3/M4 | VERIFIED (local) | Merge, squash, fast-forward, rebase; merge when pipeline succeeds verified on a real runner (`e2e/ci.spec.ts`); 3d26255 |
| MR-6 | P0 | M3 | VERIFIED (local) | Mergeability checks incl. `ci_must_pass`; server tests and e2e; 3d26255 |
| MR-7 | P0 | M4 | IN PROGRESS | Backend done (head pipeline, SSE); pipeline widget UI in progress |
| MR-8 | P1 | M3 | IMPLEMENTED | Versions and version compare; server tests; UI compare not browser-tested |
| MR-9 | P0 | M3 | VERIFIED (local) | Close, reopen, `Closes #` on merge; e2e; faa3504 |

## 4.5 Issues, boards, wiki, and snippets

| ID | P | M | Status | Remaining work |
|---|---|---|---|---|
| ISS-1 | P0 | M3 | VERIFIED (local) | Issues, scoped labels, milestones, confidentiality; `e2e/issues.spec.ts`; 3b893a5 |
| ISS-2 | P0 | M3 | VERIFIED (local) | Comments, threads, mentions, references, reactions; e2e; 3b893a5 |
| ISS-3 | P0 | M3 | VERIFIED (local) | Filters, sorts, bulk edit, group lists; e2e; 3741131 |
| ISS-4 | P1 | M3 | VERIFIED (local) | Milestones with progress; e2e; 3b893a5 |
| ISS-5 | P1 | M7 | NOT STARTED | Kanban boards |
| ISS-6 | P2 | M7 | NOT STARTED | Issue and MR templates |
| WIKI-1 | P1 | M7 | NOT STARTED | Git-backed wiki |
| SNIP-1 | P1 | M7 | NOT STARTED | Snippets |

## 4.6 CI/CD

| ID | P | M | Status | Remaining work |
|---|---|---|---|---|
| CI-1 | P0 | M4 | IMPLEMENTED | `bigit-ci` parser and validator, 117 tests; fuzz targets not yet run; 56fe2dc |
| CI-2 | P0/P1 | M4 | VERIFIED (local) | Push, MR, tag, web, API, trigger token, schedules; schedule fired on its own in `e2e/ci.spec.ts`; push options not tested with a real Git client; 3d26255 |
| CI-3 | P0 | M4 | IMPLEMENTED | Keyword semantics in `bigit-ci` plan/process tests; a subset exercised on the real runner |
| CI-4 | P0 | M4 | VERIFIED (local) | Docker executor verified on a real runner in an isolated daemon (non-root jobs, services, cleanup); shell executor unit-tested on Unix only; rootless Docker untested; 3d26255 |
| CI-5 | P0 | M4 | IN PROGRESS | Trace, sections and masking verified at the API (`[MASKED]` in the real trace); log viewer UI in progress |
| CI-6 | P0 | M4 | IN PROGRESS | Upload, tree, archive and single-file download, expiry, JUnit reports implemented and tested; browser UI in progress |
| CI-7 | P1 | M4 | VERIFIED (local) | Cache used by the real-runner gate pipeline; 3d26255 |
| CI-8 | P0 | M4 | IN PROGRESS | Sealed variables, masked/protected/file verified on the real runner; settings UI in progress |
| CI-9 | P0 | M4 | VERIFIED (local) | Job token clones the job project read-only (incl. admin-triggered jobs); transport tests and real runner; 3d26255 |
| CI-10 | P1 | M4 | IMPLEMENTED | Badges and commit statuses; server tests; UI in progress |
| CI-11 | P0 | M4 | IN PROGRESS | Retry, cancel, play endpoints tested; UI in progress |
| CI-12 | P2 | M4 | IN PROGRESS | JUnit parsing and MR summary endpoint tested; UI in progress |

## 4.7 Container registry

| ID | P | M | Status | Remaining work |
|---|---|---|---|---|
| REG-1 | P0 | M5 | NOT STARTED | OCI Distribution 1.1 conformance |
| REG-2 | P0 | M5 | NOT STARTED | Project-path naming |
| REG-3 | P0 | M5 | NOT STARTED | Token auth (ES256) |
| REG-4 | P0 | M5 | NOT STARTED | Registry UI |
| REG-5 | P1 | M5 | NOT STARTED | Cleanup policies and GC |
| REG-6 | P1 | M5 | NOT STARTED | Trivy scanning |
| REG-7 | P1 | M5 | NOT STARTED | Cosign verification and pull block |

## 4.8 Package registries

| ID | P | M | Status | Remaining work |
|---|---|---|---|---|
| PKG-1 | P1 | M6 | NOT STARTED | npm |
| PKG-2 | P1 | M6 | NOT STARTED | Cargo sparse index |
| PKG-3 | P1 | M6 | NOT STARTED | Generic packages |
| PKG-4 | P1 | M6 | NOT STARTED | Package UI |

## 4.9 Notifications, webhooks, and search

| ID | P | M | Status | Remaining work |
|---|---|---|---|---|
| NOT-1 | P0 | M1/M3 | IMPLEMENTED | Security emails, notification levels, issue/MR/pipeline emails through the worker (tests against Mailpit); production delivery untested; b67c11f |
| NOT-2 | P1 | M3 | VERIFIED (local) | To-do inbox; `e2e/issues.spec.ts`; 3b893a5 |
| NOT-3 | P1 | M3 | IMPLEMENTED | Telegram notifications; worker tests against a fake Bot API, authz matrix; not yet run against the real Telegram |
| INT-1 | P1 | INT | IMPLEMENTED | MCP server with per-token project and group selection. Access, address, permission and role tests in `mcp::tests`, search filters in `bigit-search` and editor tests in `mcp.test.tsx`. |
| HOOK-1 | P0 | M6 | IN PROGRESS | Backend done (project and group hooks for push, tag, issue, confidential issue, MR, note, pipeline and job events; HMAC V1 and V2 signatures; retries with backoff; auto-disable; delivery log; redeliver; test). Remaining: registry push events (after the registry lands), the FE settings and delivery-log pages, the M6 e2e gate |
| HOOK-2 | P0 | M6 | IMPLEMENTED | `bigit-core::net::SafeClient` (resolve-then-pin, per-hop redirect checks) and the admin outbound allowlist; FE admin page remaining |
| SRCH-1 | P1 | M6 | IN PROGRESS | Backend done (`GET /search`, Tantivy index with ACL filter and Postgres re-check). Remaining: FE search page and palette |
| SRCH-2 | P1 | M6 | IN PROGRESS | Backend done (default branch, incremental on push, `filename:`/`path:`/`extension:`/`lang:` filters, highlights). Remaining: FE results view |

## 4.10 Administration

| ID | P | M | Status | Remaining work |
|---|---|---|---|---|
| ADM-1 | P0 | M1 | IMPLEMENTED | Users done; admin groups, projects and runners pages remain |
| ADM-2 | P0 | M1 | IMPLEMENTED | Re-run gates; later milestones add their events |
| ADM-3 | P0 | M1 | IN PROGRESS | SMTP, size limits, retention and webhook allowlist settings remain |
| ADM-4 | P1 | M9 | NOT STARTED | Health page |
| ADM-5 | P1 | M9 | IN PROGRESS | `init` and `create-admin` exist; backup, restore, recovery, key rotation remain |

## 4.11 AI assist

| ID | P | M | Status | Remaining work |
|---|---|---|---|---|
| AI-1 | P1 | M8 | NOT STARTED | MR review |
| AI-2 | P1 | M8 | NOT STARTED | Bot mentions and implement |
| AI-3 | P1 | M8 | NOT STARTED | Fix failed pipeline |
| AI-4 | P2 | M8 | NOT STARTED | Writing helpers |
| AI-5 | P1 | M8 | NOT STARTED | Guardrails |
| AI-6 | P1 | M8 | NOT STARTED | AI tasks UI |

## 5. Non-functional

| Area | Status | Remaining work |
|---|---|---|
| 5.1 Security controls | IN PROGRESS | Pure-Rust OpenPGP; hosted CI is red on every run; controls for M3 through M9 features; ZAP, fuzzing, image scan and signing in M9 |
| 5.2 Performance | IN PROGRESS | Query plans recorded for M1 and M2; k6 load test in M9 |
| 5.3 Reliability and operations | IN PROGRESS | Worker disabled in production; metrics, monitoring profile, backup and restore commands |
| 5.4 UX | IN PROGRESS | Profile experience implemented and browser-tested at 375 and 1280 px; shell polish, accessibility audit, responsive pass |

## Production

| Item | State |
|---|---|
| Deployed version | `40e6652` (file copy, images tagged `latest`; move to commit-tagged releases) |
| Migrations applied | 12 of 13 (profile migration pending) |
| Services | caddy, postgres, server, web. Worker, registry, Trivy, runners not deployed |
| Access | Operator IP only |
| Registry DNS | Not created |
