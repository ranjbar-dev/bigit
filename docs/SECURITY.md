# BGit — Security Design

Security is the reason BGit exists. Any feature that cannot meet these controls does not ship.

## 1. Threat model (summary)
| Asset | Threats | Primary controls |
|---|---|---|
| Source code | Unauthorized read and write, ref tampering | Permission checks on every path (404 on deny), protected refs in pre-receive, signed commits |
| Credentials (passwords, tokens, keys) | Theft, brute force, replay | Argon2id, hashed tokens, mandatory expiry, rate limits, 2FA and passkeys, session revocation |
| CI secrets | Exfiltration from jobs or logs, use from forks or MRs | Encrypted at rest, masked in logs, `protected` secrets reach protected refs only, never given to fork MRs or AI tasks |
| Default branch | An AI chat is steered by text it reads and commits unreviewed | Only who may push can chat; the server commits as them through their own push rules, the agent never can; limits in `AI_AGENTS.md` §6.5 |
| Runner hosts | Container escape, cross-job contamination | Fresh container per job, non-root, no privileged mode by default, per-job network, cleanup |
| Container images | Supply chain (malicious or vulnerable images) | Trivy scanning, cosign verification, optional pull block for unsigned images |
| Instance | XSS, CSRF, SSRF, SQLi, path traversal, DoS | CSP, sanitized Markdown, CSRF tokens, SSRF guard, SQLx, path canonicalization, body and time limits |
| Audit trail | Tampering to hide actions | Append-only, hash-chained, DB role lacks UPDATE and DELETE |
| AI agents | Prompt injection through issues, MRs, or code; secret exfiltration; destructive actions | All repository and user content is untrusted; the boundary is the AI job token and the sandbox, never the prompt. No CI variables or credentials reach the agent; the token reads one project and pushes only the task's own `ai/` branch; no API, registry, packages or pipeline triggers; egress allowlist through a proxy on an internal network; strict output schemas validated by runner and server; bot output never notifies or triggers; draft MRs need a human (AI_AGENTS.md §4) |

## 2. Authentication
- **Passwords:** Argon2id with `m=64MiB, t=3, p=1`, parameters versioned in the hash string, and rehash on login if the parameters change. At least 12 characters and at most 128, plus a check against the top-100k breached password list bundled in the binary.
- **Login:** responses take a constant time (dummy hash for unknown users) and never reveal whether a user exists.
  - Rate limits: 10 attempts per 15 minutes per IP plus username. After 20 failures the account is soft-locked for 30 minutes, and the user gets an email.
  - Git and LFS over HTTPS send the password with every request, so there only failed attempts use up the limit. An attempt is taken before the password is checked and returned when it is accepted, so parallel guesses stay within the limit; once it is used up, even the correct password is refused until the window ends.
- **TOTP:** SHA-1, 6 digits, 30 s period, ±1 step accepted. Each code is single-use, tracked by the last used step. The secret is AEAD-encrypted. There are 10 recovery codes, hashed.
- **WebAuthn:** webauthn-rs with RP ID `bgit.nshub.net`. Discoverable credentials are used for passkeys, and user verification is preferred.
- **2FA enforcement:** the instance or group flag forces users through 2FA setup after the grace period. While 2FA is enabled, Git over HTTPS refuses passwords and requires a PAT.
- **Sessions:**
  - Stored as a 256-bit random token in a cookie, with only its hash in the DB.
  - The cookie is `__Host-bigit_session; Secure; HttpOnly; SameSite=Lax; Path=/`.
  - Idle timeout is 7 days (configurable) and the absolute limit is 30 days. The session ID rotates on login, privilege change, and 2FA step.
  - Sensitive actions require **re-authentication (sudo mode, 10 min)**: changing the password, 2FA, or email, creating tokens, deleting projects, and any admin action.
    - Re-authentication proves the signed-in user's current password (taken exactly as typed, verified by user id like sign-in) on a session that has already passed its second factor; it does not ask for the second factor again. It shares the sign-in rate limit and counts towards the soft lock. Because the caller is already signed in, its refusals are told apart (`wrong_password`, `account_locked` with the time left, `rate_limited`, `session_expired`, `sudo_required`, …; API.md "Errors") and logged with the reason, user id and request id, never the password, token or cookie.
- **Tokens:** `bgt_` (PAT), `bgp_` (project token), `bgd_` (deploy token), `bgr_` (runner), and `bgj_` (job token).
  - Each token is 32 random bytes in base62 with a CRC32 checksum suffix, which lets secret scanners recognize them.
  - Only SHA-256 hashes are stored. Expiry is mandatory, and users get an email 7 days before a token expires.
  - Scopes are checked on every endpoint through a typed `RequireScope` extractor. On the REST API a PAT is accepted by the `Authorized` extractors (identity and namespace) in one place: `read_api` or `api` for `GET`/`HEAD`, `api` otherwise. A PAT is never sudo and never passes CSRF-protected session-only routes (sign-in, sessions, password, email, 2FA and passkey changes, token, SSH and GPG key management, notification settings, the event stream, every administrator route): those answer a token as if it were anonymous. A request that carries a session cookie is authenticated by the session only. Project and deploy tokens work only on the Git, LFS, registry and package protocols. Use of a token is recorded at most once every 10 minutes (`last_used_at`), not on every request (DECISIONS.md, "Personal access tokens on the REST API"). A route-walk test (`authorization_tests::tokens`) sends every OpenAPI operation with anonymous, session, each scope, expired, revoked and malformed tokens.
- **SSH:** public-key auth only. DSA keys and RSA keys under 3072 bits are rejected. The host key is Ed25519, and its fingerprint is published on the `/-/ssh-help` page.

## 3. Authorization
- One central policy module, `bigit-core::policy`, provides `can(actor, Action, Resource) -> bool`. Handlers **must** call it through an extractor such as `Authorized<Project, ReadCode>`. No handler does its own checks.
- The effective role is the maximum role across the namespace ancestors and the project, and it is cached per request.
- A resource the actor cannot read returns 404, and one they can read but not modify returns 403.
- **Limited group visibility** (GitLab CE `GroupPolicy` `has_projects`): a signed-in, non-bot person with no role in a group who is a direct, unexpired member of a project (not pending deletion; archived counts) or a group somewhere below it sees that group and each ancestor on the path to it in a limited way (`bigit_core::policy::GroupView::Limited`, SQL `member_paths` plus a strict full-path prefix test). It is not a role: the effective level stays 0, every role check (`effective_level`, `group_grants`, `readable`) is unchanged, and nothing is inherited by the group's other projects or subgroups. It reveals the group's name, path, description and 2FA policy; the subgroups and projects the person may see anyway; the group's direct members and picker users (GitLab `read_group_member`); and the group's issues, merge requests, labels, milestones and boards, with every issue, merge request and count filtered per project by the person's own access. It never reveals other projects or subgroups, settings, CI/CD variables, runners, webhooks, signing keys, tokens, audit data, realtime group events, or counts of hidden things (the group payload carries none). Group changes answer 404; planning objects (labels, milestones, boards) answer 403 like for a Guest. Losing the last membership inside the group hides it on the next request. The endpoint table is in API.md "Limited group visibility".
- Confidential issues are visible only to Reporter+ users and the issue's author and assignees.
- `CI_JOB_TOKEN` is scoped to the job's project. Its permissions are those of the user who triggered the job, capped at Developer with no admin actions, and it is valid only while the job is running.
- Admin impersonation needs sudo mode. It is written to the audit log and shown to the user in their sessions list.
- Admin user management (`/admin/users/:id`): an administrator can't remove their own administrator access, block or delete themself; the last active administrator is never demoted, blocked or deleted (the check and the write run in one transaction that locks the active administrator rows); bot accounts and the Ghost User are never edited, made administrators or deleted. Removing administrator access ends the user's sudo window and every impersonation they started. Access-level changes are audited and emailed to the user; an email address set by an administrator signs the user out everywhere, spends pending reset and invitation links and notifies both addresses. Deleting a user keeps the audit log untouched (the actor id stays; the foreign key was dropped so no audit row is ever rewritten).

## 4. Web security
- **Headers:**
  - `Content-Security-Policy: default-src 'self'; script-src 'self' 'nonce-…' 'strict-dynamic'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'`; pages of the web app also carry `frame-src 'self' https://*.<preview host>` when the instance has one
  - `Strict-Transport-Security: max-age=63072000; includeSubDomains; preload`
  - `X-Content-Type-Options: nosniff`, `Referrer-Policy: strict-origin-when-cross-origin`, `Permissions-Policy` (camera, mic, and geolocation off), `Cross-Origin-Opener-Policy: same-origin`
- **CSRF:** a synchronizer token (double-submit cookie `__Host-bigit_csrf` plus header) on all cookie-authenticated mutations, and the `Origin` header is verified as well.
- **Markdown and user content:** comrak converts it on the server and links get `rel="nofollow noopener noreferrer"`. Raw HTML is never passed through: its tags are read and written again, only known elements with a few harmless attributes, balanced per block, never `class`, `data-*` or `input`. ammonia then sanitizes the whole result with an allowlist and is the security boundary. Mermaid is rendered on the client in a sandboxed iframe.
  - Images load from this origin only. Remote ones go through the image proxy (`GET /api/v1/markdown/image?url=`): signed-in users only, rate limited, fetched through `SafeClient` with public addresses only (the administrator's allowlist does not apply), at most 5 MiB, returned only when the bytes are an image, with a `sandbox` CSP. The remote host learns nothing about the reader. Every failure is the same 404.
  - Raw blob, artifact, and upload responses are served with `Content-Disposition: attachment` for any HTML/SVG/XML type, carry `X-Content-Type-Options: nosniff`, and use a restrictive CSP (`sandbox`).
- **SSRF:** one outbound HTTP client, `bigit-core::net::SafeClient`, is used for webhooks, mirrors, imports, avatars, and remote images in Markdown.
  - It resolves DNS itself and blocks loopback, private (RFC 1918), link-local, CGNAT, metadata (169.254.169.254), and IPv6 ULA addresses unless the admin allowlists them.
  - It re-checks the address on every redirect (5 redirects at most), uses timeouts, and caps response size.
- **Site previews (AI chat, AI_AGENTS.md §6.6):** the preview proxy is a separate listener on hosts of its own (`p<id>.<preview host>`); neither side reaches the other's routes.
  - Access needs a cookie of the preview host (`__Host-`, HttpOnly, 12 h), given for a single-use ticket of one minute that only somebody who may write in the chat gets. Both are stored as hashes. Rights, a live BGit session and the settings are checked on use (kept for at most 10 s). BGit's cookies are host-only and never reach a preview.
  - Sites are fetched through `SafeClient`; `/to/<host>` accepts hosts of the same site only. State-changing requests must come from the preview's own origin. Pages may be framed by BGit only, in a sandbox without top-level navigation.
  - The page is untrusted: BGit accepts messages from the preview's origin and frame only, in one closed schema, and shows them as text. The agent gets page content as fenced data. A preview host is same-site with BGit, so BGit relies on its CSRF token and `Origin` check there, not on `SameSite`.
  - What a member types into the preview (also passwords of the site) passes through the server. It is neither stored nor logged.
- **Uploads and paths:** every repo and file path is validated (no `..`, NUL, or absolute paths). Storage paths are computed from IDs and hashes and never from user input. Archive extraction (artifacts browse) protects against zip-slip and zip bombs, with a ratio cap and a size cap.
- **Avatars** are never stored or served as uploaded: `bigit_core::avatar` fully decodes them and encodes new files from the pixels, on a blocking thread. PNG stills: ≤ 512 KiB, ≤ 512 × 512 (checked from IHDR before inflating), decoder allocation capped, APNG refused, only IHDR/IDAT/IEND written. GIFs (animated avatars): ≤ 2 MiB encoded, logical screen ≤ 512 × 512 (checked from the header before decoding), ≤ 120 frames, ≤ 64 × 512 × 512 frame pixels in total, ≤ 60 s per loop, delays raised to ≥ 20 ms, every frame inside the canvas and non-empty, a per-frame decoder memory limit, no bytes after the trailer, an 8 s time budget; truncated or corrupt streams are refused. Frames are composited (disposal applied) and written as a new GIF with only the looping extension and graphic control blocks (no comments, application or plain-text extensions survive), plus a PNG of the first frame (served for `?still=1`). Served as `image/png` or `image/gif` from the app's origin with `nosniff`, `Content-Security-Policy: default-src 'none'; sandbox` and `Cross-Origin-Resource-Policy: same-origin`, to signed-in users only. Project and group avatars (`/-/avatars/project/:id`, `/-/avatars/group/:id`) go through the same codec and headers, but are served only to those who may see the project or group (404 otherwise), and are set by Maintainers (project) or Owners (group). The web app never loads avatars from third-party hosts.
- **Limits:** request body sizes are set per route (API 10 MB, git push 2 GB, LFS 5 GB, artifacts 1 GB, registry chunks are streamed). Timeouts and concurrency limits are applied through tower.

## 5. Data protection
- **Master key:** 32 bytes stored in `/run/secrets/bigit_secret_key` and never in the DB. It is used for XChaCha20-Poly1305 AEAD, with the AD set to `table:column:row_id` so that ciphertexts cannot be swapped between rows.
- **Key versions:** the server and the worker hold a key ring: they seal with the current key and open with the current key, then the optional previous one (`BIGIT__SECRET_KEY_PREVIOUS_FILE`). `bigit-admin rotate-key --old --new` re-seals every `_enc` column, the sealed recipients in queued mail jobs and the hashes of unsent mail links, resumably, row by row with compare-and-swap. A test fails when a new `_enc` column is not covered (docs/admin/KEY_ROTATION.md).
- **MCP tokens** (`bgm_`): a credential class of its own, accepted only by `POST /api/v1/mcp`; stored as a hash, with an expiry of at most 365 days or, when the owner chooses none, valid until revoked (DECISIONS.md, "MCP tokens without an expiry"). Creating, changing and revoking one needs sudo mode and is audited, and creation sends a security email. The IP allowlist is mandatory and is checked on every request against the trusted proxy's client address. Tool calls go through the REST API as the owner without a session, so role checks apply, and sudo and administrator routes are unreachable. The token's permissions and independent project and group selections narrow that further. Restricted tool calls resolve paths to immutable IDs before dispatch. Excluded targets are hidden (404). Lists, search and inherited variable metadata are filtered before pagination. Calls that can change something are audited with the token and tool (`mcp.call`).
- **Telegram:** the bot token is sealed in `telegram_bot.token_enc`, write-only over the API, and never logged (it is part of the request path, so client errors carry no URL and redirects are refused). Connection links hold a single-use token, stored as a hash, valid for 10 minutes. A connection is audited and announced by a security email. Messages carry names, titles and links only, never comment or description text, and omit the title of a confidential issue. Access, account state and choices are checked again when a message is sent.
- **JWT signing key** (registry tokens): ES256, rotated with `kid`. The registry trusts the current and previous keys.
- **Postgres:** reached only on the internal Docker network. The app role has least privilege, and migrations run under a separate owner role.
- **Backups** are encrypted with age (post-quantum hybrid keys) to `secrets/backup_age_pubkey`; the identity stays offline. Secrets are excluded unless `--include-secrets` (docs/admin/BACKUP.md).

## 6. Git-specific
- The repo path on disk depends only on the project ID, so renames cannot cause path confusion.
- `git` is spawned with a clean env and `GIT_CONFIG_NOSYSTEM=1`, and with `protocol.allow` limited to `git`/`http`/`https` (the `ext` and `file` protocols are disabled, which matters for mirrors and imports).
  - Hooks run from a fixed directory and point at the `bigit-hooks` binary only.
  - `core.hooksPath` cannot be overridden by users.
- `receive.fsckObjects=true` is set on every repo, to reject malformed objects.
- `GET /projects/:id/repository/checksums` returns the SHA-256 of every file of a revision (REPO-3) and recomputes each Git object ID from the same bytes. A mismatch is refused (422) and logged as an error. The list is not signed: it detects corruption and altered copies, not a compromised server; use signed commits and tags for authorship.
- Server-side pre-receive checks: protected refs, signed-commit requirements, a maximum push size, and a block on pushing files over 100 MB unless they go through LFS.
- Signed commit verification:
  - GPG signatures are checked against the user's keys, using pure-Rust OpenPGP (rPGP). BGit itself enforces expiry, revocation, key flags and the key and hash algorithm policy at the signature's creation time.
  - SSH signatures are checked against the user's SSH signing keys.
  - Results are cached in `commit_signatures`.

## 7. CI/CD and runner security
- Runners authenticate with `bgr_` tokens and poll the server over HTTPS. Registration tokens are single-scope and expire.
- **Docker executor defaults:**
  - Containers run with `--privileged=false`, `--cap-drop=ALL` plus a minimal set of capabilities added back, `no-new-privileges`, and `--pids-limit`, with memory and CPU limits.
  - Each job gets its own bridge network, and service containers attach only to it. Containers and volumes are removed afterwards.
  - The Docker socket is **never** mounted into job containers. For image builds, use Kaniko or BuildKit rootless, documented in the CI templates.
- Variables:
  - `protected` variables are exposed only on protected refs.
  - Masked values are redacted in the runner before upload, as are their base64 and URL-encoded forms. Masked values must be at least 8 characters long.
  - MRs from forks get no secrets.
  - Values are sealed at rest and left out of every list, change answer, log and audit event. One request returns a value: revealing a project or group variable. It takes a Maintainer's browser session and that person's current password in the request itself (every time, also in sudo mode), counts wrong passwords towards the soft lock, and is audited as `ci_variable.reveal`. API and MCP tokens cannot do it, and instance variables cannot be revealed. An MCP token can list, create, change and delete project and group variables only with the separate permissions `variables:read` and `variables:write`, and only where its owner is a Maintainer; instance variables need administrator sudo mode and stay out of reach.
- The shell executor is documented as **trusted-projects only**. A runner can be locked to specific projects.
- The job trace is size-capped (default 16 MB), and the job token is revoked when the job ends.
- **AI agent jobs** (AI_AGENTS.md §4) get an AI job token (`kind = 'ai_job'`, owned by `bigit-bot`) instead of a CI job token: Git read of the task's project, push only to the task's own `ai/` branch (pre-receive), its own trace, state and result upload, and nothing else (no API, registry, packages, artifacts, caches or triggers). Agent payloads carry no CI variables. Pushes by `bigit-bot` never start pipelines. The agent runs in a sandbox container without the token or any provider credential (a per-job credential gateway outside the sandbox injects it for the allowlisted provider API paths only; AI_AGENTS.md §4.2), behind an allowlisting egress proxy on an internal network. A credential of the runner found in the agent's output or work tree fails the task before anything is pushed or sent.

## 8. Registry security
- Every request needs a valid JWT whose scope matches the repository. Anonymous pull is not allowed in v1.
- Blob GETs are authorized per repository through `registry_blob_links`, so knowing a digest does not grant read access. Cross-repo mount needs pull permission on the source repository.
- The registry checks the digest on upload completion and verifies that the size matches.
- Optional `require_signed_images`: pulls of unsigned manifests get a 403 with a clear error, and the pull is still written to the audit log.

## 9. Audit log
- Events are written in the same DB transaction as the action they record.
- Each row stores `row_hash = SHA256(prev_hash || canonical_json(row))`. The `audit_chain_verify` job (worker housekeeping, at most once per 23 hours; `bigit-admin audit-verify` on demand) checks the chain, and the admin health endpoint (`GET /admin/health`) reports the last result and any break.
- The app DB role has `INSERT, SELECT` only on `audit_events`, and a trigger rejects `UPDATE` and `DELETE`.
- Retention is forever by default. `bigit-admin audit-export --before DATE` writes the older events as JSON lines (every column, hashes in hex), and `bigit-admin audit-prune --before DATE` deletes them with the owner role after checking the chain. The prune is itself an audit event that records the hash the remaining chain starts from, so the shortened chain still verifies and a deletion without that record does not.

## 10. Supply chain and SDLC
- `#![forbid(unsafe_code)]` is set in all first-party crates.
- `cargo deny` checks licenses, bans, advisories, and sources, `cargo audit` runs on every PR, and `pnpm audit --audit-level moderate` runs too.
- Dependencies are pinned through lockfiles and Renovate. Images are pinned by digest.
- Container images are multi-stage builds on distroless or chainguard bases, run as non-root with a read-only root FS, and get a Trivy scan in CI. A CycloneDX SBOM is generated per image (with Trivy), and the SBOMs and source archive of a release tag are signed with cosign (DECISIONS.md, "Operations hardening").
- Tests include unit tests for policy and the property-based permission matrix, integration tests for every endpoint's authz (anonymous, guest, developer, maintainer, owner, admin, and other-project user), fuzzing (cargo-fuzz) for the CI YAML parser, the push input BGit parses (pkt-line framing itself is parsed by Git, see §11), the Markdown sanitizer and the registry and CI report parsers, and an OWASP ZAP baseline scan in CI.
- `SECURITY.md` at the repo root gives the disclosure contact. Release notes call out security fixes.

## 11. Operations checklist (M9)

How each operations control is met, and what has actually been verified. "Local" means run on a development workstation in throw-away Compose projects; nothing here was run against the production host.

| Control | How it is met | Verified |
|---|---|---|
| Images pinned by digest | Every `image:` and `FROM` in `deploy/` carries a digest; Prometheus, Grafana, k6, ZAP and shellcheck are pinned the same way | Reviewed |
| Non-root, read-only root FS, no capabilities | All BGit services, mail, trivy, caddy, prometheus and grafana: `read_only`, `cap_drop: [ALL]`, `no-new-privileges`. Caddy runs as UID 10001 and binds 80/443 through `net.ipv4.ip_unprivileged_port_start=0` (its volumes are handed to 10001 by the one-shot `caddy-volumes`). Trivy still runs as root without capabilities (DECISIONS.md, "Security review fixes: registry, import, operations"). PostgreSQL keeps only the entrypoint's capabilities | `docker compose config`; the pinned Caddy image ran locally as 10001 with zero capabilities serving 80 and 443 (`tls internal`) on volumes chowned from root; dev postgres with the reduced capabilities ran the restore test |
| No Docker socket in any container | No production service mounts `/var/run/docker.sock`; the CI security scan reads saved image tarballs | Reviewed |
| Resource limits, restart policies, log rotation | Memory and PID limits, `restart: unless-stopped` and the `local` log driver (5 × 20 MB) on every long-running production service | `docker compose config` only |
| HSTS and security headers | Caddy: HSTS on both hosts, `nosniff` and `Referrer-Policy` defaults, `Server` removed; the app sets CSP and the rest (§4) | ZAP baseline through the production Caddyfile, locally (see PROGRESS.md) |
| SSE and streams not buffered | `/-/events` and Git transport excluded from compression; `flush_interval -1`; no body/write deadlines, 30 s header deadline | `caddy validate`; not load-tested through Caddy |
| Network segmentation | Internal network for postgres, server, web, prometheus; Trivy (no authentication) only on `public`, shared with server and worker, its only callers; mail on its own networks; metrics never published; Grafana on 127.0.0.1 only | Locally: Prometheus scrapes, Grafana published on loopback only; `docker compose config` for Trivy |
| IP allowlist (both hosts and Git SSH) | `Caddyfile.private` + `private-access` and `DOCKER-USER` rules (DEPLOYMENT.md §4.1) | The Caddy snippet was tested locally (allowed and refused clients). The firewall rules are **not** verified |
| Secrets as files | Compose secrets and `_FILE` variables; Grafana's password generated by `monitoring-setup` | Locally for Grafana (default credentials refused) |
| Encrypted backups, restore test | `deploy/backup.sh`, `deploy/restore.sh` (decrypts and checks every archive first, restores into `bigit_restore` and swaps only on success), `deploy/backup-restore-test.sh` (CI job `backup-restore`, including a wrong identity and a dump that fails half-way); `release.sh` encrypts its pre-deploy dumps to `secrets/backup_age_pubkey` and keeps the newest 10 | Restore test passed locally; the hosted CI job has not run yet |
| Master key rotation | `bigit-admin rotate-key` | Integration tests against real PostgreSQL |
| Trivy, SBOM, ZAP, fuzzing, signing in CI | `.github/workflows/security.yml` | actionlint; Trivy, ZAP and fuzzing run locally with the same scripts (results in PROGRESS.md). Hosted runs and cosign signing are **not** verified |
| Fuzzing coverage | cargo-fuzz targets (`crates/*/fuzz`, found by `deploy/fuzz.sh`): CI YAML parser, expressions, globs and variable expansion; the Markdown pipeline and the sanitiser, which assert the allowlist invariant on the output (elements, attributes, URL schemes, id prefix, `rel`); the receive-pack command list, push options and hook socket reply (`bigit-hooks`); JUnit reports; OCI manifests and image configs; npm publish bodies (chunking-invariant, checked against a plain JSON parse) and cargo publish bodies with their archives; cosign payloads, keys and legacy tags; wiki paths and ref name patterns (against a reference glob); avatar uploads as PNG and GIF (`bigit-core` `avatar`: no panic, and accepted output re-decodes within the limits). Git pkt-lines are parsed only by `git receive-pack`/`upload-pack`; BGit pipes the stream unparsed | Every target run locally in a Linux container (60 s from an empty corpus, then 120 s from seed inputs), no findings; LFS batch JSON, the SSH exec command and snippet paths have no target (parsed inside server modules that are not self-contained) |
