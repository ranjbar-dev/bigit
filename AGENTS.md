# AGENTS.md — Rules for coding agents working on BiGit

Read this file in full before you write any code. The specs in `PRD.md` and `docs/*.md` are the source of truth. If the code and the docs disagree, fix the code, or record a decision in `docs/DECISIONS.md` and update the doc.

## Project in one paragraph
BiGit is a secure, lean, self-hosted GitLab alternative. The backend is Rust (Axum, SQLx/Postgres, gix, russh) in a Cargo workspace under `crates/`. The frontend is Next.js 15, TypeScript, shadcn/ui, and Tailwind in `web/`. The CI runner is a separate Rust binary (`crates/bigit-runner`). It deploys with Docker Compose and Caddy: the web app, API, and Git at `bigit.nshub.net`, and the OCI registry at `bigit-docker.nshub.net`.

## Where things are
| Read this | For |
|---|---|
| `PRD.md` | What to build, IDs (AUTH-1, MR-3, …), and priorities |
| `docs/ARCHITECTURE.md` | Crates, routing, flows, storage layout |
| `docs/DATA_MODEL.md` | Tables and columns (migrations must match) |
| `docs/API.md` | Endpoints and conventions |
| `docs/SECURITY.md` | Mandatory controls. **Non-negotiable** |
| `docs/CI_SPEC.md` | CI YAML subset, runner protocol |
| `docs/REGISTRY.md` | OCI registry, token auth, scanning, signing, packages |
| `docs/AI_AGENTS.md` | AI assist (agent executor, bot, guardrails) |
| `docs/FRONTEND.md` | UI stack, routes, components |
| `docs/DEPLOYMENT.md` | Compose, Caddy, env |
| `docs/ROADMAP.md` | Milestones and the task checklist (tick boxes as you finish) |
| GitLab FOSS source (external) | Reference implementation for any feature BiGit needs (see below) |

## Use open-source GitLab as the reference implementation
GitLab's open-source edition is public, so use it as the reference when you implement a feature: <https://gitlab.com/gitlab-org/gitlab-foss> (Community Edition, MIT), or the CE parts of <https://gitlab.com/gitlab-org/gitlab>. Before you design a feature, look at how GitLab does it, then build the BiGit version in Rust and Next.js following our specs.
- **What to look at:**
  - Behavior and edge cases: `app/models`, `app/services`, `lib/gitlab` (merge checks, permissions, CI rules).
  - Database design and indexes: `db/structure.sql`, `db/migrate`.
  - REST API shapes and field names: `lib/api`, and the API docs in `doc/api`.
  - CI YAML semantics: `lib/gitlab/ci`, `doc/ci/yaml`.
  - Page structure, navigation, and UX flows: `app/views`, `app/assets/javascripts`, and the public docs at <https://docs.gitlab.com>.
  - Tests: the `spec/` directory shows which cases matter.
- **Rules:**
  - Our docs win. Use GitLab to fill gaps and match familiar behavior, but follow `PRD.md` and `docs/*.md`. Where we deliberately differ, record it in `docs/DECISIONS.md`.
  - Use only MIT-licensed CE code. **Never use anything under `ee/` or `jh/`.** That code is proprietary (GitLab EE license).
  - Port ideas, logic, and algorithms into idiomatic, optimized Rust and TypeScript. Do not translate the Ruby line by line or copy its performance problems.
  - If you copy a non-trivial piece of code or an asset verbatim (for example a regex, an algorithm, or a fixture), keep GitLab's MIT copyright notice and add it to `THIRD_PARTY_NOTICES.md`.
  - Do not use GitLab's name, logos, or brand assets in the product (see `docs/FRONTEND.md`).

## Commands
```bash
# backend
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo sqlx prepare --workspace        # after changing queries; commit .sqlx/
cargo deny check && cargo audit

# frontend
cd web && pnpm install && pnpm gen:api && pnpm lint && pnpm typecheck && pnpm test && pnpm build

# e2e (needs dev stack)
docker compose -f deploy/docker-compose.dev.yml up -d
cd e2e && pnpm playwright test
```

## Non-negotiable rules
1. **Security first.** Follow `docs/SECURITY.md`.
   - Never disable a control to make a test pass.
   - Every new endpoint must go through the policy extractor (`Authorized<…>`) and have an authz test covering anonymous, no-access, and the lowest allowed role.
   - Hidden resources return 404, not 403.
2. `#![forbid(unsafe_code)]` stays in every first-party crate.
3. **No secrets in code, logs, or fixtures.** Tokens are stored only as hashes. Redact secrets in `Debug` impls with `secrecy::SecretString`.
4. **SQL only through SQLx macros** (`query!`/`query_as!`). Never build SQL by string concatenation.
5. **Migrations only move forward.** Never edit a migration that has been merged; add a new one.
6. **Every outbound HTTP call** goes through `SafeClient` (SSRF guard).
7. **Every user path** (repo path, file path, archive entry) is validated. Storage paths come from IDs and hashes only.
8. **Never invent an API shape.** Change `docs/API.md` and the utoipa annotations together, then regenerate the TS client (`pnpm gen:api`). The frontend uses only the generated client.
9. **No placeholder code** in merged work: no `todo!()`, `unimplemented!()`, fake data in the UI, or `// TODO implement`. If something is out of scope, leave it out and record it in `docs/DECISIONS.md`.
10. **Tests ship with the feature:**
    - Rust: unit tests plus integration tests against a real Postgres (testcontainers or the dev compose).
    - Web: component tests for complex components, and Playwright for the flows in each milestone gate.
11. **Performance matters.** The Rust backend and the database must be fully optimized: follow `docs/ARCHITECTURE.md` §12 (no N+1 queries, indexed and `EXPLAIN`-checked hot queries, keyset pagination, streaming, no blocking on the async runtime).
12. **GitLab-familiar UI.** Pages, navigation, URLs, and terminology follow self-hosted GitLab so GitLab users feel at home, with a modern look. See `docs/FRONTEND.md` → "GitLab-familiar structure".

## Code conventions
- **Rust:**
  - Errors: `thiserror` in libraries, one `AppError` in the server mapped to problem+json, and `anyhow` only in binaries and tests.
  - Logging: `tracing` with structured fields. Never log request bodies or tokens.
  - Handlers stay thin. Logic lives in `bigit-core` (pure) or in service modules, and DB access lives in `bigit-db` repository functions.
  - Async: Tokio. Blocking git or file work goes in `spawn_blocking` or a subprocess.
  - Naming: crates are `bigit-*`, modules are snake_case, API JSON is snake_case.
- **TypeScript:**
  - Use `strict` and avoid `any`. Server Components are the default, and `"use client"` is added only where needed.
  - Use shadcn/ui components from `web/src/components/ui`, and put feature components in `web/src/features/<area>/`.
  - Validate forms with zod schemas, deriving them from the generated API types where possible.
- **Git:** small commits in Conventional Commits format (`feat(ci): …`, `fix(auth): …`), and one roadmap task per commit or a few commits per task.
- **Commit, push and deploy after every task:** when a feature or task is done (its gates pass), commit it and push to `origin` (`https://github.com/ranjbar-dev/bigit.git`) right away. Do not leave finished work uncommitted or unpushed. Run `git pull --rebase` before pushing, and never force-push shared branches. Then deploy the pushed commit to production; the owner has approved this for every finished change, so do not ask again:
  ```bash
  ssh bigit "set -e; cd /opt/bigit; git fetch -q origin; git checkout -q --detach <SHA>; deploy/release.sh"
  ```
  Deploy only commits whose gates pass. Afterwards check that `https://bigit.nshub.net/-/health` returns 200 and that the containers run the new SHA. If the release is unhealthy, run `deploy/release.sh rollback` and report it. `release.sh` does not update the CI runner or its helper and agent images.

## Parallel work (multiple agents)
- **Ownership by workstream:**
  - **BE**: `crates/bigit-{core,db,crypto,server,worker,mail,markdown,search,admin}`
  - **GIT**: `crates/bigit-git`, `crates/bigit-hooks`, and the git and SSH modules of the server
  - **CI**: `crates/bigit-ci`, `crates/bigit-runner`, and the CI modules of the server
  - **REG**: `crates/bigit-registry` and the package and registry modules of the server
  - **FE**: `web/`
  - **OPS**: `deploy/`, `.github/` or `.bigit-ci.yml`, `e2e/` infrastructure, Dockerfiles
- **Shared files** (`Cargo.toml` workspace members, `crates/bigit-db/migrations/`, `crates/bigit-server/src/routes.rs`, `docs/API.md`) are edited only for your own feature. Pull and rebase before changing them.
- **Migration numbering:** use a timestamp prefix (`YYYYMMDDHHMMSS_name.sql`) to avoid collisions.
- **Contract first:** a backend agent lands the migration, the OpenAPI types, and the endpoint before the frontend agent builds the UI that uses them. The frontend may build against the generated types while the endpoint is in progress, but must not merge fake data.
- Log progress in `docs/PROGRESS.md` (date, milestone, task, agent, status, notes). Log decisions and assumptions in `docs/DECISIONS.md` (ADR-lite: context, decision, consequences).

## Definition of done (per task)
- The code is implemented to the spec, with all gates in ROADMAP.md passing locally.
- Tests are added, and the authz tests cover any new endpoints.
- The OpenAPI and TS client are regenerated if the API changed, and the docs are updated if behavior differs from the spec.
- The roadmap checkbox is ticked and a `docs/PROGRESS.md` entry is added.
- The work is committed, pushed to `origin` and deployed to production, and the deployment is verified.
