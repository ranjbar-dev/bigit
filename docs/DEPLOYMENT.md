# BiGit — Deployment (Docker Compose + Caddy)

## M0 implementation status

The deployment below describes the target release. The current Compose files build the server, worker and web shell from source. The registry, Git transport, administrator CLI and runner are unavailable until their milestones. Do not expose the M0 stack publicly.

Compose generates random database credentials in two persistent volumes on first launch. PostgreSQL provisions the login before migrations grant table permissions. A one-shot `bigit-server migrate` container receives the owner URL on the internal network. Compose starts `bigit-server serve` only after migration succeeds. The API and worker receive only the application volume. Preserve both volumes with the database. The remaining release secrets belong to the M1 admin initializer.

Native services read `BIGIT_CONFIG` (default `/etc/bigit/bigit.toml`). M0 recognizes `listen`, `owner_url_file` and `database_url_file`. Environment equivalents use the `BIGIT__` prefix and uppercase names. A direct URL can be supplied through the environment without the `_FILE` suffix. Configuring both sources for one secret is an error. Never put a database URL in TOML.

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
```
/opt/bigit/
├── docker-compose.yml
├── Caddyfile
├── .env                     # non-secret config
├── secrets/                 # chmod 700; files chmod 600
│   ├── secret_key           # 32 random bytes (openssl rand -out secret_key 32)
│   ├── jwt_signing_key.pem  # openssl ecparam -name prime256v1 -genkey -noout
│   ├── ssh_host_ed25519_key # ssh-keygen -t ed25519 -N "" -f ...
│   ├── db_password
│   ├── smtp_password
│   └── backup_age_pubkey
└── data/                    # bind-mounted /data (or a named volume)
```
`bigit-admin init` generates all of these secrets.

## 3. docker-compose.yml (reference)
```yaml
name: bigit
x-app: &app
  image: ghcr.io/<you>/bigit:${BIGIT_VERSION:-latest}
  restart: unless-stopped
  env_file: .env
  read_only: true
  security_opt: ["no-new-privileges:true"]
  cap_drop: [ALL]
  user: "10001:10001"
  tmpfs: [/tmp]
  volumes:
    - ./data:/data
  secrets: [secret_key, jwt_signing_key, db_password, smtp_password, ssh_host_key]
  networks: [internal]
  depends_on:
    postgres: {condition: service_healthy}

services:
  caddy:
    image: caddy:2-alpine
    restart: unless-stopped
    ports: ["80:80", "443:443", "443:443/udp"]
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - caddy_data:/data
      - caddy_config:/config
    networks: [internal, public]

  server:
    <<: *app
    command: ["bigit", "server"]
    ports: ["22:2222"]              # Git over SSH
    healthcheck: {test: ["CMD", "bigit", "healthcheck"], interval: 10s}

  worker:
    <<: *app
    command: ["bigit", "worker"]

  registry:
    <<: *app
    command: ["bigit", "registry"]

  web:
    image: ghcr.io/<you>/bigit-web:${BIGIT_VERSION:-latest}
    restart: unless-stopped
    read_only: true
    user: "10001:10001"
    tmpfs: [/tmp, /app/.next/cache]
    environment:
      INTERNAL_API_URL: http://server:8080/api/v1
      NEXT_PUBLIC_EXTERNAL_URL: https://bigit.nshub.net
      NEXT_PUBLIC_REGISTRY_HOST: bigit-docker.nshub.net
    networks: [internal]

  postgres:
    image: postgres:16-alpine
    restart: unless-stopped
    environment:
      POSTGRES_DB: bigit
      POSTGRES_USER: bigit_owner
      POSTGRES_PASSWORD_FILE: /run/secrets/db_password
    secrets: [db_password]
    volumes: [pg_data:/var/lib/postgresql/data]
    healthcheck: {test: ["CMD-SHELL", "pg_isready -U bigit_owner"], interval: 5s}
    networks: [internal]

  trivy:
    image: aquasec/trivy:latest
    command: ["server", "--listen", "0.0.0.0:4954", "--cache-dir", "/cache"]
    restart: unless-stopped
    volumes: [trivy_cache:/cache]
    networks: [internal, public]    # needs egress to download vuln DB

networks:
  internal: {internal: true}
  public: {}
volumes: {pg_data: {}, caddy_data: {}, caddy_config: {}, trivy_cache: {}}
secrets:
  secret_key: {file: ./secrets/secret_key}
  jwt_signing_key: {file: ./secrets/jwt_signing_key.pem}
  db_password: {file: ./secrets/db_password}
  smtp_password: {file: ./secrets/smtp_password}
  ssh_host_key: {file: ./secrets/ssh_host_ed25519_key}
```
Notes:
- The `server` and `worker` containers also need outbound access (SMTP, webhooks, mirrors, imports). Attach them to `public` as well. All outbound HTTP goes through SafeClient, which applies SSRF rules.
- On first start, `server` runs migrations using the owner role and then drops to the app role (`bigit_app`). It creates that role if it is missing.

## 4. Caddyfile
```caddy
{
	email admin@nshub.net
	servers {
		timeouts {
			read_body 0
			write 0
			idle 5m
		}
	}
}

bigit.nshub.net {
	encode zstd gzip
	request_body {
		max_size 5GB
	}

	@backend {
		path /api/* /-/*
	}
	@git path_regexp git ^/.+\.git(/.*)?$

	handle @git {
		reverse_proxy server:8080 {
			flush_interval -1
			transport http {
				read_timeout 0
				write_timeout 0
			}
		}
	}
	handle @backend {
		reverse_proxy server:8080 {
			flush_interval -1        # SSE + log streaming
		}
	}
	handle {
		reverse_proxy web:3000
	}

	header {
		Strict-Transport-Security "max-age=63072000; includeSubDomains; preload"
		-Server
	}
}

bigit-docker.nshub.net {
	request_body {
		max_size 0
	}
	handle /v2/* {
		reverse_proxy registry:5000 {
			flush_interval -1
			transport http {
				read_timeout 0
				write_timeout 0
			}
		}
	}
	handle {
		redir https://bigit.nshub.net/-/registry-help 302
	}
	header Strict-Transport-Security "max-age=63072000; includeSubDomains"
}
```
The app sets its own CSP and other security headers. Caddy only adds HSTS as a safety net.

## 5. .env (non-secret)
```
BIGIT_VERSION=1.0.0
BIGIT__EXTERNAL_URL=https://bigit.nshub.net
BIGIT__REGISTRY_URL=https://bigit-docker.nshub.net
BIGIT__SSH__PORT=2222
BIGIT__SSH__PUBLIC_PORT=22
BIGIT__DATA_DIR=/data
BIGIT__DATABASE__HOST=postgres
BIGIT__DATABASE__NAME=bigit
BIGIT__SMTP__HOST=smtp.example.com
BIGIT__SMTP__PORT=587
BIGIT__SMTP__USERNAME=bigit@nshub.net
BIGIT__SMTP__FROM="BiGit <bigit@nshub.net>"
BIGIT__TRIVY__URL=http://trivy:4954
BIGIT__AI__ENABLED=true
RUST_LOG=info
```

## 6. First run
```bash
cd /opt/bigit
docker compose run --rm server bigit admin init          # generate secrets (if not done)
docker compose up -d
docker compose exec server bigit admin create-admin --username admin --email you@nshub.net
# → prints a one-time setup link for password + 2FA enrollment
```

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
