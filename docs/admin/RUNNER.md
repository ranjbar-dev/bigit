# CI runner on the BGit server (rootless Docker)

Production runs `bigit-runner` on the BGit server itself, under the dedicated user `bigit-runner`, with that user's own **rootless** Docker daemon (DECISIONS.md, "Operator decisions"). Jobs never reach the rootful Docker daemon that runs BGit, and no Docker socket is mounted into any container. A job that escapes its container lands in an unprivileged user account, not as root on the host. For the AI agent executor on the same runner, see [AI_AGENTS.md §3](../AI_AGENTS.md#3-agent-runner-host-setup); this page covers the parts the two share.

Run every command below as root on the server unless it says otherwise. `R` is the runner user's UID.

## 1. User and rootless Docker

```bash
apt-get install -y uidmap dbus-user-session slirp4netns docker-ce-rootless-extras
useradd --system --create-home --home-dir /home/bigit-runner --shell /usr/sbin/nologin bigit-runner
grep bigit-runner /etc/subuid /etc/subgid    # needs a subordinate ID range; add one with usermod --add-subuids/--add-subgids
loginctl enable-linger bigit-runner           # its user services run without a login session
R=$(id -u bigit-runner)
sudo -iu bigit-runner env XDG_RUNTIME_DIR=/run/user/$R dockerd-rootless-setuptool.sh install --skip-iptables
sudo -iu bigit-runner env XDG_RUNTIME_DIR=/run/user/$R systemctl --user enable --now docker
sudo -u bigit-runner env DOCKER_HOST=unix:///run/user/$R/docker.sock docker info --format '{{.SecurityOptions}}'   # must list rootless
```

The rootless daemon stores images and volumes under `/home/bigit-runner/.local/share/docker`. Put that directory on a disk with room for job images and caches. It is not part of BGit's volumes and is not backed up.

## 2. Runner binary and helper image

Both are built from the same checkout as the deployed release, so they match the server's runner protocol. The rootful daemon builds them; the helper image is then copied into the rootless daemon, which never pulls it (`helper_pull_policy = "never"` is the default).

```bash
cd /opt/bigit
SHA=$(git rev-parse HEAD)
docker build -f deploy/docker/runner.Dockerfile --target runner -t bigit-runner:$SHA .
docker build -f deploy/docker/runner.Dockerfile --target helper -t bigit-runner-helper:$SHA .

# The binary (static, musl) goes to /usr/local/bin.
id=$(docker create bigit-runner:$SHA) && docker cp "$id:/usr/local/bin/bigit-runner" /usr/local/bin/bigit-runner && docker rm "$id"
chown root:root /usr/local/bin/bigit-runner && chmod 0755 /usr/local/bin/bigit-runner

# The helper image goes into the runner user's daemon under the default name.
docker save bigit-runner-helper:$SHA |
  sudo -u bigit-runner env DOCKER_HOST=unix:///run/user/$R/docker.sock docker load
sudo -u bigit-runner env DOCKER_HOST=unix:///run/user/$R/docker.sock \
  docker tag bigit-runner-helper:$SHA bigit-runner-helper:latest
```

Repeat this section after each release that changes `crates/bigit-runner`, then restart the runner (`systemctl restart bigit-runner`).

## 3. Registration

Create a registration token with `release.sh compose exec server bigit admin runner-registration-token`. Write it to a root-only file. The token is never accepted on the command line, because command lines are visible to other users.

```bash
install -d -m 0700 -o bigit-runner -g bigit-runner /etc/bigit-runner
install -m 0600 -o bigit-runner -g bigit-runner /dev/null /etc/bigit-runner/registration-token
${EDITOR:-vi} /etc/bigit-runner/registration-token        # paste the bgrt_… token
sudo -u bigit-runner /usr/local/bin/bigit-runner register \
  --url https://bgit.nshub.net \
  --registration-token-file /etc/bigit-runner/registration-token \
  --executor docker --tags docker,linux --description build-01 \
  --docker-host unix:///run/user/$R/docker.sock --concurrent 4
shred -u /etc/bigit-runner/registration-token
sudo -u bigit-runner /usr/local/bin/bigit-runner verify
```

`register` writes `/etc/bigit-runner/config.toml` and the runner token file. Both are mode 0600 and owned by `bigit-runner`. Review the `[runners.docker]` limits (`memory`, `cpus`, `allowed_images`, `allowed_services`; see CI_SPEC.md §6) before the first job.

**Agent runners.** An `--executor agent` runner takes its provider credentials from files only: `--anthropic-api-key-file`, `--claude-oauth-token-file` and `--openai-api-key-file` (`[runners.agent]` `anthropic_api_key_file`, `claude_oauth_token_file`, `openai_api_key_file`). Each file holds one value, is owned by `bigit-runner` and has mode 0600; the runner refuses it otherwise. The credentials stay in the job's credential gateway and never enter the agent sandbox. The older `--claude-config`/`--codex-config` login directories (`claude_config`, `codex_config`) are refused unless `allow_credential_in_sandbox = true`, which is unsafe. Setup steps for both CLIs, and how to move off a login made with `claude /login` or `codex login`, are in [AI_AGENTS.md §3.1](../AI_AGENTS.md#31-provider-credentials-step-by-step). `egress_allow` takes public `host:port` names only; a host on a private network goes in `egress_allow_private`.

**Private access.** When production access is limited to the operator's address (DEPLOYMENT.md §4.1), the runner and the job helper containers must be allowed too, otherwise they cannot fetch jobs or clone. They connect to `https://bgit.nshub.net` from the server itself. Caddy sees that traffic either from the server's public address or, when Docker's userland proxy forwards it, from the gateway address of the Compose `edge` network (`docker network inspect bigit_edge --format '{{(index .IPAM.Config 0).Gateway}}'`). Add the address that applies to `private-access`. Then `sudo -u bigit-runner bigit-runner verify` must succeed.

## 4. systemd unit

`/etc/systemd/system/bigit-runner.service`:

```ini
[Unit]
Description=BGit CI runner
Documentation=https://github.com/ranjbar-dev/bigit/blob/master/docs/admin/RUNNER.md
# Replace 999 here and below with the runner user's UID (id -u bigit-runner).
After=network-online.target user@999.service
Wants=network-online.target

[Service]
Type=simple
User=bigit-runner
Group=bigit-runner
Environment=DOCKER_HOST=unix:///run/user/999/docker.sock
ExecStart=/usr/local/bin/bigit-runner run
Restart=on-failure
RestartSec=5s
# The runner talks to its Docker daemon over the socket; it needs no privileges itself.
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=read-only
ReadWritePaths=/etc/bigit-runner
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictSUIDSGID=yes
LockPersonality=yes
CapabilityBoundingSet=
UMask=0077

[Install]
WantedBy=multi-user.target
```

```bash
systemctl daemon-reload && systemctl enable --now bigit-runner
journalctl -u bigit-runner -f
```

The user's Docker daemon must be running before the runner starts. Lingering (§1) starts it at boot, and `Restart=on-failure` restarts the runner if it stops because the daemon was not ready.

## 5. Updating and removing

- **Update:** repeat §2, then run `systemctl restart bigit-runner`. Restart when no job is running, because a restart interrupts running jobs. If the server also has a shell runner (`bigit-runner-shell`), it uses the same binary: restart it too.
- **Remove:** `sudo -u bigit-runner bigit-runner unregister --name build-01`, then `systemctl disable --now bigit-runner`. To delete everything, run `loginctl disable-linger bigit-runner` and `userdel -r bigit-runner`.
