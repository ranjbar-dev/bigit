# Decisions (ADR-lite)

Format: `## NNN — Title (date)` then **Context**, **Decision**, **Consequences**.

## 001 — Initial product decisions (2026-12-13)
**Context:** These were chosen with the product owner before implementation started.
**Decision:**
- Organization model: nested groups and subgroups (GitLab-style), with role inheritance.
- Storage: PostgreSQL plus local disk (`/data`), behind a `Storage` trait so S3 can be added later.
- Deployment: Docker Compose on one VPS, with Caddy providing automatic TLS for `bigit.nshub.net` and `bigit-docker.nshub.net`.
- Scale: a small private team (fewer than 50 users), invite-only, no SSO/OIDC in v1.
- CI format: a GitLab-compatible subset in `.bigit-ci.yml`, with `.gitlab-ci.yml` as a fallback.
- Runner executors: Docker and shell (no Kubernetes), plus an internal `agent` executor for AI.
- Registry: OCI with Trivy scanning and cosign verification, plus npm, cargo, and generic packages.
- Security must-haves: TOTP and passkeys, signed commits and SSH keys, an audit log, and scoped expiring tokens.
- Extras: webhooks and email, protected branches and tags, import and mirroring, code search, and LFS.
- UI: shadcn/ui and Tailwind.
- AI: Claude Code CLI and Codex CLI, selectable per project, with all features (MR review, `@bigit-bot`, fix pipeline, writing helpers).
- Git SSH listens on host port 22, and the host's admin sshd moves to port 2200.
**Consequences:** See PRD.md non-goals. Anything outside this list needs a new ADR.

## 002 — M0 startup and public routes (2026-12-13)

**Context** The stack needs a working pool before the M1 admin initializer exists. The UI and API both use paths starting with `/-/`.

**Decision** Generate independent random database credentials once in scoped volumes. Keep runtime and migration connections separate. Route Git, API, and explicit backend paths through Caddy while preserving web profile and admin routes. Liveness and schema metadata are public through the policy extractor. Sign-in controls stay disabled until M1.

**Consequences** The dev stack can bootstrap without checked-in passwords. Operators must retain the credential volumes. API documentation UI access still requires authentication. The worker claims only registered kinds, with no handlers registered in M0.

## 003 — Local tooling and verification (2026-12-13)

**Context** This Windows host has no Docker daemon, usable WSL installation, MSVC linker or permission to create the symlinks required by the default pnpm layout during standalone packaging.

**Decision** Use native GNU Rust, local PostgreSQL 16, a hoisted pnpm layout and Chrome for independent verification. Use a repository-local Codex author because Git had no identity or upstream. Keep unpublished workspace crates private pending a project license. Cargo Deny checks third-party licenses. Pin a patched PostCSS dependency for Next.js 15 and use SQLx 0.9.1.

**Consequences** Native checks do not establish container readiness. The Compose gate remains mandatory before M1. No vulnerability advisory is suppressed.

## 004 — Isolate the migration credential (2026-12-13)

**Context** Dropping the migration pool still left a readable owner credential in the API container.

**Decision** Run the migration command in a short-lived container on the internal network. The API waits for its success and refuses owner credentials in serve mode. Native startup without a subcommand retains the combined flow.

**Consequences** Migration failure blocks API startup. The API and worker run without the owner volume. The same server image supplies both commands.

## 005 — GitLab-familiar UI and performance-first backend (2026-12-13)

**Context** Most BiGit users come from self-hosted GitLab. Performance on a small VPS is a key reason to choose BiGit.

**Decision** The UI follows GitLab's information architecture, URLs, terminology, and workflows, with a modern visual design of BiGit's own (no GitLab branding or assets). The Rust backend and the PostgreSQL schema follow the performance rules in `ARCHITECTURE.md` §12.

**Consequences** New pages are checked against GitLab's structure. New queries need supporting indexes and keyset pagination. Hot paths need benchmark or tracing evidence, and regressions need a recorded justification.

## 006 — Open-source GitLab as the reference implementation (2026-12-13)

**Context** BiGit should behave like self-hosted GitLab, and GitLab's Community Edition source is public under the MIT license.

**Decision** Agents consult the GitLab FOSS source and docs for behavior, schema, API shapes, CI semantics, and UX before implementing a feature. Only MIT-licensed CE code is used; `ee/` and `jh/` directories are off limits. Logic is reimplemented in Rust and TypeScript, and any verbatim copy keeps the MIT notice in `THIRD_PARTY_NOTICES.md`.

**Consequences** Features match GitLab users' expectations with less guesswork. Our own specs still take precedence, and deliberate differences are recorded here.
