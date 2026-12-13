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
