# Progress log

| Date | Milestone | Task | Agent | Status | Notes |
|---|---|---|---|---|---|
| 2026-12-13 | — | Specs written (PRD + docs) | planning | done | Ready for M0 |
| 2026-12-13 | M0 | Workspace, configuration, API, migrations, jobs and worker skeleton | Codex | Native checks passed | All 15 crates. Formatting, Clippy with warnings denied, workspace tests including PostgreSQL 16, SQLx prepare and metadata check, Cargo Deny and Cargo Audit passed. |
| 2026-12-13 | M0 | OpenAPI client, Next.js shell and login layout | Codex | Native checks passed | Offline schema generation, lint, strict types, Vitest, standalone build, both pnpm audits and three Playwright tests against native services passed. Chrome tested at 375 and 1280 px. Temporary services stopped. |
| 2026-12-13 | M0 | Compose, Caddy, images and CI | Codex | Static checks passed | Both Compose configs, Caddy validation and Actionlint passed. No image builds or hosted CI run verified. |
| 2026-12-13 | M0 | Full gate | Codex | BLOCKED | Need a running Linux Docker Engine 27+ reachable by Compose. The Windows docker_engine pipe is absent and WSL reports REGDB_E_CLASSNOTREG. Standalone Compose up failed before image builds. Run the README smoke test and full gates including both runner image targets on a Docker host. Leave milestone checkboxes open until verified. M1–M9 have not started. |
| 2026-12-13 | M0 | Full gate | Codex | Passed locally | Docker Desktop Linux Engine 29.10.1 and Compose 5.8.1 available. Verified migration exit 0, isolated runtime mounts, PostgreSQL 16, health and three Playwright checks in Compose. Both runner targets built. Caddy validation, formatting, Clippy, workspace tests, SQLx metadata, Cargo Deny and Audit, TS generation, lint, typecheck, Vitest, web build and both pnpm audits passed. Hosted CI has not run. |
