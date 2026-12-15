# <img src="web/src/app/icon.svg" alt="" width="36" height="36" align="absmiddle"> BiGit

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
M0 passed locally. M1 adds account security, invitations, groups, project metadata and administration. Git hosting is scheduled for M2. See [the progress log](docs/PROGRESS.md) for verification results.

Open `http://localhost:3000` for development. Create the first administrator with `docker compose -f deploy/docker-compose.dev.yml exec server bigit-admin create-admin --username admin --email admin@example.test`. Open the one-time URL privately. Mailpit captures development mail at `http://localhost:8025`.

## Local smoke test

With Docker Engine 27+, Compose, Node 24, and pnpm 10.34.10, run from the repository root

```sh
docker compose -f deploy/docker-compose.dev.yml up -d --build
curl --fail --retry 30 --retry-all-errors http://127.0.0.1:8080/-/health
pnpm -C e2e install --frozen-lockfile
pnpm -C e2e exec playwright install chromium
pnpm -C e2e exec playwright test
```

Open [sign in](http://localhost:3000/login). Ctrl+K or ⌘K opens theme commands. Dev ports bind to loopback. PostgreSQL data and generated credentials live in separate named volumes. Preserve them together when stopping or moving the stack.

For a native build, use stable Rust and PostgreSQL 16. Set `DATABASE_URL` to a disposable migrated database with permission to create test databases. Use `cargo sqlx migrate run --source crates/bigit-db/migrations` on an empty database. Refresh checked query metadata with `cargo sqlx prepare --workspace -- --all-targets`. The server takes separate `BIGIT__OWNER_URL_FILE` and `BIGIT__DATABASE_URL_FILE` values. The worker needs only the latter. See [deployment notes](docs/DEPLOYMENT.md).

Install web dependencies with `pnpm -C web install --frozen-lockfile`. Run `pnpm -C web gen:api` to regenerate the schema and client from the Rust binary. The committed SQLx metadata supports offline compilation.
