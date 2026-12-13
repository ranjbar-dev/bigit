# BiGit

A secure, lean, self-hosted Git platform: repositories, merge requests, issues and boards, CI/CD with its own runner, a container and package registry, and AI assist through the Claude Code and Codex CLIs.

- Web / API / Git: **https://bigit.nshub.net**
- Container registry: **https://bigit-docker.nshub.net**
- Stack: Rust (Axum, SQLx, gix, russh) · Next.js 15 + shadcn/ui · PostgreSQL 16 · Caddy · Docker Compose

## Documents
- [PRD.md](PRD.md): product requirements
- [AGENTS.md](AGENTS.md): rules for coding agents and contributors
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) · [DATA_MODEL](docs/DATA_MODEL.md) · [API](docs/API.md) · [SECURITY](docs/SECURITY.md)
- [docs/CI_SPEC.md](docs/CI_SPEC.md) · [REGISTRY](docs/REGISTRY.md) · [AI_AGENTS](docs/AI_AGENTS.md) · [FRONTEND](docs/FRONTEND.md)
- [docs/DEPLOYMENT.md](docs/DEPLOYMENT.md) · [ROADMAP](docs/ROADMAP.md)
- [CODEX_PROMPT.md](CODEX_PROMPT.md): the kickoff prompt for Codex CLI

## Status
Pre-implementation. See [docs/ROADMAP.md](docs/ROADMAP.md).
