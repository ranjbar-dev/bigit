# BiGit — Deployment (Docker Compose + Caddy)

## M1 implementation status

The current stack builds the server, worker, admin CLI and web app from source. Keep it private during development. Git transport, registry, runners, automated backups and release operations in §§7–10 are later milestones.

For local development, run these commands from the repository root in a private terminal.

```bash
docker compose -f deploy/docker-compose.dev.yml up -d --build
docker compose -f deploy/docker-compose.dev.yml exec server bigit admin create-admin --username admin --email admin@example.test
```

Open the one-time link printed by the second command. The local site runs at http://localhost:3000 and Mailpit at http://localhost:8025 receives subsequent invitations. Development generates credentials automatically. Preserve the `owner`, `app` and `keys` volumes alongside `pg`.

## 1. Prerequisites
- One Linux VPS (Ubuntu 24.04 / Debian 12) with at least 4 vCPU, 8 GB RAM, and an SSD sized for repos, registry, and artifacts (≥ 200 GB recommended).
- Docker Engine 27+ and the Compose plugin.
- DNS A/AAAA records:
  - `bigit.nshub.net` → VPS IP
  - `bigit-docker.nshub.net` → VPS IP
  - If you use Cloudflare, set both to **DNS only (grey cloud)**. Caddy needs to obtain its own certificates, and both Git SSH and large pushes need direct access.
- Firewall: allow 80 and 443 (Caddy) and 22 (Git SSH, BiGit). Move host admin SSH to **2200** first (`/etc/ssh/sshd_config: Port 2200`) and allow it.
- CI runners and the AI agent runner run on **separate hosts** (recommended) with Docker installed.

## 2. Layout on the server

Check out the repository under `/opt/bigit`. Run the production Compose commands from `/opt/bigit/deploy`. Keep `.env` and `secrets/` out of version control and image builds. Reserve persistent storage for PostgreSQL, Caddy, Trivy and the future shared `/data` mount.

## 3. Service isolation

[Production Compose](../deploy/docker-compose.yml) and [development Compose](../deploy/docker-compose.dev.yml) share [service definitions](../deploy/docker-compose.common.yml). Only Caddy publishes ports in the production configuration. The release will also map Git SSH port 22 to the server on 2222.

* PostgreSQL provisions `bigit_app` on a fresh database using the generated app password. Only the one-shot migration container receives the owner URL. It runs on the internal network and must succeed before the API starts.
* The API and worker use `app_url` and the 32-byte master key mounted at `/run/secrets/bigit_secret_key` in production. Only the worker receives SMTP credentials. Both services have egress for integrations. Outbound HTTP must use SafeClient.
* Native services read `BIGIT_CONFIG` (default `/etc/bigit/bigit.toml`). Use `owner_url_file` for migrations and `database_url_file` for runtime. Environment equivalents have uppercase names prefixed with `BIGIT__`. Configuring a URL and its file simultaneously fails. Never write a database URL to TOML.

## 4. Caddy

[The Caddyfile](../deploy/Caddyfile) routes API, streaming and Git requests to the server and page requests to Next.js. The registry hostname reserves `/v2/*` for the future registry service on port 5000. Preserve streaming and long push timeouts. Caddy adds HSTS and the app supplies CSP and other response headers.

## 5. First-time secret generation and SMTP

On a fresh Linux host with rootful Docker and standard UID mappings, use a trusted operator account. The setup profile invokes `bigit admin init` offline with a read-only root filesystem and an empty writable directory. The standalone binary also accepts `bigit-admin init` in the deployment directory.

```bash
cd /opt/bigit/deploy
cp .env.example .env
sudo install -d -m 0700 -o 10001 -g 10001 secrets
docker compose --profile setup run --rm --no-deps --build init
sudo chown 70:70 secrets/db_password secrets/app_password
```

The initializer refuses existing files, symlink directories and insecure Unix permissions. Keep every file mode 0600. The pinned PostgreSQL Alpine image reads both password files as UID 70. Leave all other files owned by UID 10001 for the non-root BiGit processes. Compose binds individual files read-only and preserves host ownership. If Docker remaps UIDs, use the corresponding host IDs.

* Store `backup_age_identity` in secure offline storage, verify recovery and remove the private identity from the host. Keep `backup_age_pubkey` for age encryption. Reserve `jwt_signing_key.pem` (P-256) and `ssh_host_ed25519_key` for the registry and SSH services.
* Securely back up the remaining credentials separately from the database. Preserve the master key across upgrades. Regeneration would prevent decryption of existing records. If initialization fails partway through, secure the incomplete directory and retry with a fresh empty directory before the first database startup.
* Set `BIGIT__EXTERNAL_URL`, `BIGIT__SMTP__HOST`, `BIGIT__SMTP__PORT` (default 587), `BIGIT__SMTP__USERNAME` and `BIGIT__SMTP__FROM` in `.env`. Configure the generated password on the relay or use a secret manager to replace `secrets/smtp_password` with the relay credential before startup. Preserve mode 0600 and UID 10001. Keep passwords out of shell arguments, logs and `.env`. Production submission requires STARTTLS.

## 6. First administrator

Run these commands in a private terminal. Substitute the administrator's mailbox.

```bash
docker compose up -d --build
docker compose exec server bigit admin create-admin --username admin --email you@nshub.net
```

The command creates a pending administrator and prints a single-use setup URL valid for 24 hours. Deliver it privately. Open the link, set a password and enroll a second factor under profile security. Invite other users from the admin area and verify delivery through the configured relay.

## 7. Runners
On each runner host:
```bash
curl -fsSL https://bigit.nshub.net/-/runner/install.sh | sh     # installs bigit-runner (signed binary, checksum verified)
sudo bigit-runner register --url https://bigit.nshub.net --registration-token bgrt_... \
     --executor docker --tags docker,linux --description build-01
sudo systemctl enable --now bigit-runner
```
For the AI agent runner, see AI_AGENTS.md §3 (`--executor agent --tags ai`).

## 8. Backups and restore
- The nightly worker job `backup` (default 02:00) runs `pg_dump -Fc`, then tars `data/` (excluding `cache/` and the `search/` indexes, which can be rebuilt), encrypts with age, writes to `data/backups/`, and keeps 7 daily and 4 weekly backups.
- Copy backups off the server (rsync or rclone) with a cron job on the host.
- Restore: `bigit admin restore --file backup-2026-12-13.tar.age --identity key.txt` restores the DB and data, then rebuilds the search indexes and verifies the audit chain.
- CI runs a restore test against a fresh compose stack.

## 9. Upgrades
`docker compose pull && docker compose up -d`. Migrations only move forward and run at startup inside a transaction, and the release notes flag any migration that needs downtime. Pin `BIGIT_VERSION`.

## 10. Monitoring
- Each binary exposes `/metrics` on the internal network only. An optional Prometheus and Grafana compose profile (`--profile monitoring`) is available.
- Logs are JSON on stdout, viewed with `docker compose logs -f server`.
- Health: `GET https://bigit.nshub.net/-/health` returns liveness. The admin page shows deep health.

### Proxy and session configuration

The production Compose file reserves 172.29.244.0/24 for the internal network. Caddy has a separate edge network and overwrites X-BiGit-Client-IP with its TCP peer. The API accepts a single literal client address only from BIGIT__TRUSTED_PROXY_IP (172.29.244.254). If that subnet overlaps a local route, change the subnet, Caddy address and trusted peer together. Leave this setting unset for direct connections. BIGIT__SESSION_IDLE_DAYS defaults to 7 and accepts 1 through 30. The absolute session lifetime is 30 days.
