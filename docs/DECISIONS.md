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

## 2026-12-13 ? M1 account security and authorization

- Identity sessions and PATs both check enrollment on each request. The earliest applicable policy deadline wins, including groups above a direct project grant. Changing unrelated instance settings keeps the existing enforcement start. A user who joins after the deadline must enroll immediately. The account and enrollment routes remain available.
- GitLab CE's user model and project APIs inform role and lifecycle behavior. BiGit limits visibility to private and internal. Administrative access requires a fresh sudo session. Blocking and factor reset invalidate sessions, password resets and PATs in the same transaction as the audit event.
- GPG public key inspection uses isolated GnuPG with networking disabled. This avoids introducing a vulnerable RSA dependency for M1. Signature verification is separate Git work. The 0BSD license approval applies only to quoted_printable 0.5.2 for SMTP.
- Production bootstrap creates private credential files. Only the migrator gets the owner URL, only the worker gets SMTP credentials and operators move the backup private key offline. Development uses generated named volumes. The database build explicitly tracks the migrations directory so cached binaries embed newly added migrations.

## 2026-12-13 ? M1 project changes and support access

- Project lifecycle follows the CE project API and transfer service. BiGit requires ownership at both ends of a transfer. Old paths stay reserved so that another project cannot take over existing links. The API checks current access before returning a redirect. Git transport redirects belong to M2.
- Membership writers lock the resource and relevant ancestors, recheck ownership and record the change in the same transaction. Direct grants cannot be self-edited. An additional owner can change the first owner's grant.
- The GitLab CE impersonation controller checks that the original administrator remains authorized. BiGit checks that condition on each request and further limits support sessions to read-only access until the original sudo deadline, at most 15 minutes. Starting a support session retires the administrator's session. Logging out requires a fresh sign-in. The affected user receives a security email and can identify and revoke the session.
- Caddy overwrites the client IP header. Only the configured proxy IP is trusted. Direct connections use the socket peer. This keeps authentication attempts behind a reverse proxy from sharing a single throttle bucket.
- Existing PostgreSQL indexes on actor and action support reverse scans. The forward migration removes redundant indexes and avoids traversing memberships when there is no active group enforcement.

## 2026-12-13 - M2 Git hosting

- The CE repository, commit and protected branch APIs informed the resource split. BiGit reads objects with gix and invokes Git directly for revision walks, blame, diffs, archives and pack protocol operations. Repositories use immutable project IDs. Old names resolve through the database and require access to the current project before a redirect.
- Receive operations use a private Unix socket and an expiring per-process capability. The server binds authorization to the project, actor and approved ref updates. Windows can run read tests. The Linux Compose stack exercises writes and hooks.
- The CE help controller exposes public help. The SSH help page uses a public fingerprint derived from the active Ed25519 key in memory, so a stale sidecar file cannot misidentify the listener.
- The RustCrypto provider in Sequoia pulls in rsa 0.9, which fails advisory policy. The Linux image uses Sequoia's sqv verifier with its system cryptography provider and a temporary keyring containing one candidate public certificate. This leaves the pure-Rust provider requirement open. No RustSec advisory is suppressed. Signature checks revalidate keys after removal.
- The gix dependency finl_unicode 1.5.1 includes data licensed under Unicode-DFS-2016 in addition to its code license. Allow that data license only for this package version. Git for Windows uses OpenSSL with the ephemeral Compose CA in the HTTPS tests.
- Project and deploy credentials use separate bot identities and project-scoped hashes. Git accepts read-only job credentials with the gitlab-ci-token username. The M4 scheduler will own job issuance and revocation.

## 2026-12-13 - Completion assignment: operator decisions

**Context** The product owner answered the consolidated clarification questions before the remaining milestones (profile completion, M2 signature blocker, M3 through M9, production release).

**Decision**
- Orchestration runs on Claude Fable 5.2. Every sub-agent runs on Claude Opus 5.5.
- SMTP: the operator supplies no external relay. BiGit generates and owns its mail configuration and credentials on the server. The worker stays disabled in production until outbound delivery is verified.
- DNS: the registry record `bigit-docker.nshub.net` is created through the Cloudflare API with an operator-supplied token kept only in a protected file on the operator workstation. Records stay DNS-only. No unrelated record is changed.
- Exposure: production stays restricted to the operator's single source IP, including after 1.0. Additional addresses are added only on the operator's explicit request. Git SSH is published on host port 22 with the same restriction.
- Backups: the host provider's snapshot backups are the production backup mechanism. BiGit does not schedule its own production backups or off-site copies. `bigit admin backup|restore` (ADM-5) is still implemented and tested as a product feature, and a database dump is taken before each deployment.
- Runners: CI runners and the AI agent runner run on the BiGit server itself, under a dedicated `bigit-runner` user with a rootless Docker daemon separate from the daemon that runs BiGit. Production registers the Docker executor only. Jobs never receive the production Docker socket, credentials or volumes.
- AI: the `claude` and `codex` CLIs are installed on the server for the `bigit-runner` user. The operator authenticates them personally. `ai.enabled` stays false until then. Automated tests use the fake-agent backend.
- Registry: blobs on the server's local disk, Trivy sidecar, cosign public-key verification, release images tagged by commit SHA.
- OpenPGP: if Sequoia's RustCrypto backend still resolves advisory-flagged crates, signature verification moves to rPGP (`pgp`), provided `cargo audit` and `cargo deny` pass without suppressions. SECURITY.md then reads "pure-Rust OpenPGP".
- P2 requirements (REPO-9, REPO-10, ISS-6, CI-12, AI-4) are in scope after every P0 and P1 requirement is verified.
- Standing permissions: push to `origin/master`, redeploy the private instance after each milestone gate, install small host packages and timers, and move `/opt/bigit` to commit-tagged releases.

**Consequences** Running runners on the application host departs from the separate-host recommendation in DEPLOYMENT.md, so daemon and user isolation is mandatory. With provider snapshots as the only backup, recovery granularity is the snapshot interval.

## 2026-12-13 - OpenPGP verification moves to rPGP at a pinned commit

**Context** SECURITY.md §6 requires pure-Rust OpenPGP verification. On 2026-12-13, sequoia-openpgp 2.6.0 with its RustCrypto backend still resolved rsa 0.9.10 (RUSTSEC-2023-0071) and crypto-bigint 0.5.5 (RUSTSEC-2026-0387), and its LGPL-2.0-or-later license is outside the allowlist. The latest rPGP release (`pgp` 0.22.1) fails `cargo audit` with those two advisories plus RUSTSEC-2026-0620. rPGP `main` at `eb05aadd5744d8e633cdffa7c34293e7fb99a147` resolves rsa 0.10, crypto-bigint 0.7 and curve25519-dalek 5, and passes `cargo audit` and the advisories, bans and licenses checks of `cargo deny`. Only the sources check fails, because it is a git dependency.

**Decision** The product owner approved depending on rPGP from `https://github.com/rpgp/rpgp` pinned to that exact commit, with that single repository added to `allow-git` in `deny.toml`. No advisory is ignored. BiGit implements expiry, revocation, key-flag and algorithm policy itself, since rPGP checks only the cryptography. GnuPG and `sqv` leave the runtime image.

**Consequences** The pin moves to the next crates.io release of rPGP as soon as it passes the same checks, and the `allow-git` entry is then removed. Keys whose self-signatures use SHA-1, MD5 or RIPEMD-160 are refused.

**Implementation notes** (`bigit-git/src/openpgp.rs`)
- Certificates are accepted only as one `PUBLIC KEY BLOCK` of at most 128 KiB whose packets are one primary public key followed by subkeys, signatures, user IDs or user attributes. Secret key packets, unparseable packets and anything else reject the upload. Signatures must be exactly one signature packet in one `SIGNATURE` block.
- Validity is judged at the signature's creation time from the newest verified self-signature at or before it. Hard revocations (no reason, compromised, unknown) void every signature. Superseded or retired revocations void only later ones. Signing subkeys need a valid back-signature, and a self-signature without the signing key flag confers no signing capability. Signatures more than five minutes in the future or past their own expiry are bad. The key and hash policy matches the former GnuPG rules.
- Uploads store a minimal re-armored certificate (verified self-signatures and bound subkeys only) in place of GnuPG's `export-minimal` output. Keys stored earlier by GnuPG still verify.
- `commit_signatures.key_id` keeps the uploaded primary key ID, as before. The verifier also returns the fingerprint of the key that made the signature, but the API shape does not change.
- rPGP parses untrusted input, so both entry points catch panics and report the input as invalid. The server maps a failed blocking task to `bad` for signatures and 400 for uploads.

## 2026-12-13 - Personal profile

- Avatars are visible to every signed-in user, as in GitLab, because they appear in member lists and activity. Uploads are decoded and re-encoded on the server so only pixel data survives.
- After a verified email change the previous primary address stays as a verified secondary address. Pending changes do not reserve the address; a confirmation fails if another account claimed it first. Confirmation must happen in a signed-in session of the requesting user and signs out the user's other sessions.
- Profile edits are refused while two-factor enrollment is being enforced. Only avatar uploads are rate limited on profile updates.
- The root layout reads the stored theme on the server so the first paint matches the account preference.
- Usernames cannot be changed by users; the specification defines no such operation.

## 2026-12-13 - Outbound mail relay and release process

- Production mail goes through an internal send-only Exim relay built on the same pinned base as the other images. It runs unprivileged with a read-only root filesystem and no published ports, accepts only authenticated STARTTLS submission from the worker with the fixed sender `noreply@bigit.nshub.net`, signs with DKIM and delivers directly to recipient MX hosts. The worker trusts the relay through an internal CA generated by `mail-setup`. DNS publishes SPF (`v=spf1 a -all`), the DKIM selector `bigit1` and a quarantine DMARC policy. Bounces cannot be received, so failed deliveries appear only in the relay log.
- Releases run `deploy/release.sh` on the server from a clean checkout of one commit. Images are tagged with the commit SHA. The script validates configuration, dumps and verifies the database, runs migrations and only then recreates services. Rollback returns to the previous images and does not reverse migrations.

## 2026-12-13 - Password change for signed-in users

- **Context:** AUTH-1 and the profile work need a signed-in password change (`PUT /api/v1/user/password`). SECURITY.md §2 requires re-authentication for it.
- **Decision:**
  - Verifying the current password inside the request is the re-authentication; there is no separate sudo step (GitLab behaves the same way). The rotated session gets the sudo window of a fresh sign-in.
  - A wrong current password returns 403, not 401, so clients do not treat it as a lost session. Wrong guesses count towards the account soft-lock.
  - Success revokes every other session, spends pending reset links, rotates the current session and sends the `password_changed` notice. Personal access tokens are not revoked (as in GitLab).
  - Tests serialize Argon2 work behind a test-only lock; the production limit of 4 concurrent hashes is unchanged.
- **Consequences:** a stolen session cannot change the password without knowing it, and can at most soft-lock the account.

## 2026-12-13 - SSH exit status is sent before the channel closes

- **Context:** SSH pushes failed intermittently on the client although the server recorded them. russh queues a channel close from a detached task when the channel stream is dropped; that close could overtake the exit status. Separately, a client write after Git had exited turned a successful push into exit status 1.
- **Decision:** Git's own exit status decides the result of a pack exchange, and the SSH channel halves stay alive until exit status, EOF and close have been sent.
- **Consequences:** none for the protocol; a truncated request still fails because Git fails.

## 2026-12-13 - Git primitives for merge requests

- **Context:** M3 needs comparison, diffs with positions, mergeability, merge methods and suggestions from `bigit-git`. The docs were silent on limits and on several behaviours.
- **Decision:**
  - Diff limits follow GitLab's defaults: 1000 files, 50,000 lines and 5 MiB per diff, 5000 lines and 200 KiB per file, 3 context lines; blobs over 5 MiB are never loaded. Over-limit files are `collapsed` (expandable one at a time) or `too_large` (not expandable). Hunks use the histogram algorithm.
  - `file_hash` is the SHA-1 of the new path (old path for deletions) and `line_code` is `<file_hash>_<old>_<new>`, as in GitLab.
  - Merges, squashes, rebases and suggestion commits never use a working tree. Conflicts and merged trees come from `git merge-tree --write-tree`, and commits are written in-process. This replaces the "temp worktree" rebase described in ARCHITECTURE.md. Rebase is capped at 1000 commits.
  - A merge-commit merge always creates a two-parent commit. Rebase drops merge commits and commits that become empty, and keeps authors.
  - The library only prepares objects. The single ref-moving function is an atomic compare-and-swap on a branch, and the server must run the pre-receive policy before it and the post-receive bookkeeping after it.
  - Server-created commits are not signed. On a branch that requires signed commits, every source commit of the merge request must be verified at merge time; the commit BiGit itself creates for the authenticated merging user is exempt.
  - Revert and cherry-pick are not part of M3.
- **Consequences:** unreachable merge-check trees accumulate until repository maintenance prunes them (M9 housekeeping).

## 2026-12-13 - Markdown rendering and upload storage

- **Context:** M3 needs the Markdown pipeline and upload storage. The docs left several behaviours open, and ARCHITECTURE §11 stored uploads under `<uuid>/<filename>`, which conflicts with the rule that storage paths come from IDs and hashes only.
- **Decision:**
  - Uploads are stored at `uploads/<project_id>/<secret>`; the file name is metadata in the database only. Markdown links use `/uploads/<32 hex>/<name>` and the renderer rewrites them to the route the server chooses.
  - Raw HTML in Markdown is always escaped. Remote images are never loaded inline and render as links; only uploaded PNG, JPEG, GIF and WebP images render as images.
  - Uploads are served inline only for sniffed PNG, JPEG, GIF and WebP. Everything else is an attachment, HTML, SVG and XML as `application/octet-stream`, always with `nosniff`, a sandbox CSP and same-origin CORP.
  - References are linked only when the caller resolved them for the current viewer, so hidden resources stay plain text. Supported: `#`, `!`, `@user`, cross-project forms and commit SHAs. Not supported: `~label`, `%milestone`, `@group` mentions.
  - Closing patterns follow GitLab's default and close issues only.
  - Limits: 1 MiB input, 64 nesting levels, 256 footnotes, 1000 distinct references. Ids and fragment links get the `user-content-` prefix.
- **Consequences:** `<details>` and other raw HTML are unavailable, unlike GitLab. The worker must sweep abandoned upload temp files periodically.

## 2026-12-13 - Issues and planning backend

- **Context:** M3 issues, labels, milestones, notes, reactions and to-dos. The docs left several API behaviours open.
- **Decision:**
  - Sending issue metadata (labels, assignees, milestone, due date) without Reporter access returns 403; it is never silently dropped. Unknown label names return 400. Within a label scope the last label wins.
  - Limits: 20 assignees, 100 KiB of Markdown per description or note, hex colours only.
  - Non-members of an internal project can create issues and comment but cannot be assigned.
  - Notes are hard-deleted. Issue threads are resolvable. Creating an issue writes no system note.
  - Statistics and milestone counts are computed per viewer, so confidential issues are never counted for people who cannot see them. `GET /todos` hides to-dos whose target the user can no longer read.
  - Unknown query fields return 400.
  - Issue and note creation are bounded by body size only until the rate limiter supports per-bucket limits; the single 10-per-15-minutes window is too low for comments.
  - Boards stay in M7. Not in M3: moving issues, discussion lock, deleting issues, a global issues dashboard.
- **Consequences:** the rate limiter needs per-bucket limits (done with the merge request backend). Postgres JIT adds 40–400 ms to the generic list plans and should be off in the database configuration.

## 2026-12-13 - Issues and planning UI

- **Context:** M3 issue, label, milestone and to-do pages.
- **Decision:**
  - Group planning pages live at `/<group>/-/labels` and `/<group>/-/milestones`. Milestone URLs use the global id, because the API addresses milestones by id.
  - Sidebar pickers (assignees, labels, milestone) apply each change immediately and roll back with a toast if the server refuses; GitLab applies them when the dropdown closes.
  - The Markdown editor ships without preview and uploads until those endpoints exist; task checkboxes in rendered text are read-only until the toggle endpoint exists.
  - The UI only ever injects the server-sanitised `*_html` fields.
- **Consequences:** preview, uploads, task toggling, the to-do badge count and per-note reaction summaries are added to the UI once the merge request backend lands their endpoints.

## 2026-12-13 - Merge request backend, uploads and rate limits

- **Context:** M3 merge requests, upload endpoints, reference linking and the rate limiter.
- **Decision:**
  - Merge requests are same-project only. MR-1 allows fork sources "if forking is enabled", and BiGit has no forking feature.
  - Policy for ref moves BiGit performs: a merge uses the protected branch's merge access level, counts the merge request's approvals towards `required_approvals` and requires every source commit to be verified where signed commits are required (the commit BiGit creates is exempt). Applying a suggestion uses the push level with the created commit exempt. Rebase uses the normal push policy.
  - Approvals name the head SHA they were given for and reset when the source branch is pushed.
  - Merges take a row lock (stale after 5 minutes) and a compare-and-swap ref update, so of two simultaneous merges one succeeds and the other gets 409.
  - Squash creates a single commit on the target with no extra merge commit. `Closes #` applies on merges into the default branch and only closes issues the merging user may close.
  - Merge request refresh on push (new version, re-traced discussion positions) runs inline in post-receive, because the worker has no repository access.
  - Pipeline-based merge checks are left to M4. A rule that requires code-owner approval blocks merging until code owners are implemented.
  - Uploads take a raw request body with a `filename` query parameter (no multipart parser), capped at 10 MiB, stored under `BIGIT__STORAGE_ROOT` (a dedicated volume).
  - Rate-limit buckets declare their own limit and window. Security buckets stay at 10 per 15 minutes. Hourly write limits per user: issues 300, notes 600, merge requests 120, uploads 200, reactions 600, previews and task toggles 1200.
  - Task toggles compare against the full stored text and return 409 when it changed.
  - `dashboard` is a reserved namespace path and username.
  - Instance administrators do not get implicit access to projects they are not members of; the docs grant them only the admin area, user management and audited impersonation.
- **Consequences:** commit references link only for full 40-character SHAs; the group issue list is not implemented.

## 2026-12-13 - Email notifications, subscriptions and the event stream

- **Context:** M3 NOT-1 (email notifications with per-project and per-group levels) and the realtime stream for merge requests, issues and to-dos.
- **Decision:**
  - Outbox: the issue and merge request services queue one `notify` job in the transaction of the change. The worker expands it with GitLab's recipient rules (`bigit_core::notifications`) into one `send_email` job per recipient, deduplicated by `jobs.dedup_key = notify:<fan-out job>:<user>`, so a retried fan-out never sends twice. Each email job checks again, at send time, that the account is active, human and verified, that the user can still read the target, and that their level or subscription still wants the email; the address is read at send time (verified primary only). Job payloads hold ids only.
  - Recipients follow GitLab's NotificationRecipients: participants (author, assignees, reviewers, commenters, mentioned users) at `participating` and `watch`; watchers are project and group members with `watch`, plus users with an explicit project `watch` setting; explicit subscribers get everything, even at `disabled`; mentioned, newly assigned and review-requested users get the email at any level but `disabled`; the actor never. Simplifications: no custom per-event level, participants at `watch` also get "new commits" emails, note edits do not email, and there are no digests (not in the docs).
  - Subscriptions store explicit choices only (`subscriptions` table); without one, participating means subscribed. The endpoints return `{subscribed}` instead of GitLab's whole issue or merge request, and subscribing twice is not an error (GitLab answers 304).
  - Unsubscribe links are stateless: an XChaCha20-Poly1305 token sealed with the master key and bound to the purpose, the user and the target, expiring after 60 days. It unsubscribes from that one issue or merge request (GitLab's unsubscribe link does the same). Its endpoint is the documented exception to the policy extractor and is rate limited per client address. Emails link to `/-/profile/notifications` for levels.
  - Emails are plain text because the mailer has no HTML part; user text is quoted as text with control characters removed, and links are built only from ids and validated paths.
  - Realtime: row triggers call `pg_notify` with ids only, so events publish on commit. One `LISTEN` connection per server process (its own one-connection pool) feeds an in-process hub. Each stream has a 64-event buffer; overflow sets a flag and the client gets `resync`. Listener reconnects (backoff to 60 s) also send `resync`. There is no `Last-Event-ID` replay. Pipeline and job topics are refused until CI exists (M4).
  - The server now shuts down gracefully on SIGTERM or Ctrl-C and closes event streams first.
- **Consequences:** completed `send_email` and `notify` jobs accumulate until a housekeeping job prunes old jobs (not built). Behind a proxy the per-address stream cap uses `X-BiGit-Client-IP` from the trusted proxy; without it, every stream counts against the proxy's address.

## 2026-12-14 - Merge request UI and live updates

- **Context:** M3 merge request pages, the diff viewer and the wiring of preview, uploads, task toggles and live events.
- **Decision:**
  - The diff viewer is inline (unified) only; there is no side-by-side view. Large diffs render progressively instead of being virtualised. Comments can be added on the latest version only.
  - Suggestion cards show old and new lines as plain text taken from the Markdown source; the browser never renders Markdown to HTML.
  - One shared `EventSource` per tab drives live updates. Every `update`, `resync` and reconnect refetches what is on screen; there is no polling.
  - List filters for assignee and reviewer use user ids, as the API does.
  - Page content renders inside a small function component in the shell. Rendering streamed content directly inside a host element triggered a React 19 hydration replay error (#418) on `/login` and `/invite`.
  - Browser tests share two pooled accounts created in global setup, so a full run stays within the 10 invitation acceptances per 15 minutes.
- **Consequences:** merge request tab counts and project merge settings in the UI wait for their endpoints (follow-up).

## 2026-12-14 - CI configuration library

- **Context:** M4 needs the `.bigit-ci.yml` parser, lint, planner and job state machine (`bigit-ci`). CI_SPEC leaves limits and several GitLab keywords open.
- **Decision:**
  - YAML is parsed with `saphyr-parser`; `serde_yaml` is deprecated. YAML 1.2 core schema applies, so `yes`/`no` stay strings. Duplicate keys warn and the last one wins.
  - Variable precedence follows CI_SPEC: YAML job variables beat project variables (GitLab does the opposite). Expansion is one level; `%VAR%` is not supported.
  - Unsupported keywords fail lint with a precise message instead of being ignored: `trigger`, `release`, `pages`, `secrets`, `inherit`, `hooks`, `id_tokens`, `identity`, `!reference`, remote, template and component includes, wildcard local includes, `needs:project`, `needs:pipeline`, `rules:needs`, `retry:exit_codes`, `workflow:auto_cancel`, `cache:fallback_keys`, `artifacts:expose_as`. Top-level `image`, `services`, `cache`, `before_script` and `after_script` must move under `default:`.
  - Limits: 1 MiB of configuration including includes, 50 includes, 500 jobs, `parallel` 2–50, 50 matrix jobs, 50 needs, `extends` 10 hops, timeout up to 30 days, retry up to 2, masked values at least 8 characters. Regexes use the linear-time engine with size limits.
  - Each runner payload variable carries a `raw` flag in addition to the fields in the CI_SPEC example.
  - The cargo-fuzz crate under `crates/bigit-ci/fuzz` is outside the workspace and cannot carry `forbid(unsafe_code)`, because the `fuzz_target!` macro generates a `no_mangle` function. It contains no hand-written unsafe code and is never built into a release.
- **Consequences:** fuzz targets were type-checked but not run on the Windows workstation; seeded stress tests run under `cargo test` instead. Running the fuzzers on Linux remains open for M9.

## 2026-12-14 - Runner

- **Context:** `bigit-runner` (M4) implements CI_SPEC §5 and §6. Several protocol details were ambiguous.
- **Decision:**
  - Protocol readings: `Content-Range` ends are inclusive; a 416 on a trace append carries `Range: 0-N`, meaning resend from byte N; a server-side cancel is signalled by the `Job-Status` response header; the long-poll cursor travels in `X-BiGit-Last-Update`; verify and unregister send `{token}`; state updates carry a CRC32 checksum of the trace.
  - Formats: artifacts are zip, JUnit reports are concatenated gzip, the cache is a zstd-compressed tar.
  - The registration token is accepted only from a file or the environment, never from the command line.
  - `SafeClient` does not apply to the runner. It talks only to the operator-configured server over HTTPS (plain HTTP only to loopback), with redirects off.
  - The helper image is never pulled by default, so a public image cannot squat its name. The helper runs as root with only CHOWN, DAC_OVERRIDE and FOWNER and a read-only root file system.
  - Job containers drop all capabilities, set `no-new-privileges`, get pids, memory and CPU limits and a per-job network, and never receive the Docker socket unless the operator enables it explicitly. Service containers get plain job variables only, never masked or file variables.
  - The shell executor is Unix only, refuses to run as root and must be enabled per runner for trusted projects.
  - Not implemented: `bigit-runner exec`, egress restriction, Git LFS smudge, `DOCKER_AUTH_CONFIG`.
- **Consequences:** the rootless Docker path is verified at deployment, not on the workstation.

## 2026-12-14 - Job containers run as a non-root user

- **Context:** the PRD and SECURITY.md require Docker executor jobs to run as a non-root user by default. The first runner build kept the image's own user.
- **Decision:**
  - The job script runs as uid:gid `1000:1000` with no capabilities. `[runners.docker] user` accepts a numeric `uid:gid` or `"image"`; `"image"` and `"0:0"` are explicit opt-outs that log a warning at startup and in every job trace.
  - The helper container still runs as root with only CHOWN, DAC_OVERRIDE and FOWNER, because it must hand the build directory to the job user. Its own scratch directory stays root-owned so a job cannot plant files for it.
  - Service containers keep their image's user, because typical service images need it.
  - `after_script` runs after a cancel and after a timeout, capped at 300 seconds. GitLab does not run it after a timeout by default. It does not run on a forced runner shutdown.
- **Consequences:** job scripts that install system packages fail unless the runner operator opts out for that runner. The server keeps accepting trace uploads while a job is being cancelled.

## 2026-12-14 - M3 follow-ups: merge settings, group lists, compare and form hydration

- **Context:** gaps left after the M3 gate.
- **Decision:**
  - Project merge request settings use GitLab's field names on `PATCH /projects/{id}`. Changing only these needs Maintainer; combined with name, path or visibility it needs Owner. Changes are audited as `project.merge_settings`.
  - `GET …/repository/compare` defaults to `straight=false` and diffs from the merge base. Refs with no shared history fall back to a straight diff with `merge_base_sha: null`.
  - Group issue and merge request lists check every item against the viewer's access to its project and the per-issue confidentiality rule. They have no statistics endpoint, so group tabs show no counts.
  - Merge request list filters take usernames (`assignee_username`, `reviewer_username`). This replaces the earlier decision to filter by user id.
  - Every form that carries a secret renders its submit button disabled on the server and enables it after hydration, so a form cannot be submitted natively before the client handler is attached. Browser test helpers wait for that state before typing.
- **Consequences:** `only_allow_merge_if_pipeline_succeeds` arrives with CI in M4.

## 2026-12-14 - CI server: pipelines, runner protocol, variables and schedules

- **Context:** M4 server side of CI/CD (pipeline creation, processing, runner protocol, job token, variables, schedules, triggers, statuses, badges, UI API, "merge when pipeline succeeds"). CI_SPEC §5 left the cancel handshake, token lifetimes and several limits open.
- **Decision:**
  - Pushes enqueue creation requests (`ci_pipeline_requests`, unique per project, sha, ref, source and merge request) and a server task creates the pipelines off the push path. Pipeline processing runs in one transaction with the pipeline row locked. The periodic work (queue, delayed jobs, timeouts, schedules, expiry) runs in the server every 15 s because the worker has no repository access.
  - `[ci skip]` / `[skip ci]` create no pipeline (GitLab creates a skipped one). The `ci.skip` push option is not supported: the post-receive input carries no push options. Merge request pipelines are created only when the configuration asks for `merge_request_event`; otherwise the branch pipeline is the merge request's pipeline.
  - Cancel and timeout: a running job is not finished by the server. It records `cancel_requested_at`/`cancel_reason`, revokes the job token (ending git and API access at once), and answers the runner with `Job-Status: canceled`. The runner endpoints still accept the token while the job is `running`, so `after_script` output, keep-alives and the final state arrive. The final state is forced to `canceled` (cancel) or `failed`/`stuck_or_timeout_failure` (timeout). After 360 s without a report the server finalizes it; 15 minutes without contact is `runner_system_failure`; a job pending for a day is `stuck_or_timeout_failure`.
  - The job token is a `repository_tokens` row (`kind = 'job'`, `bgj_`), valid for the job timeout plus 300 s plus one hour and revoked when the job ends. Lookups everywhere are by SHA-256 hash of the presented token, so no secret comparison depends on timing.
  - Resource groups are locked at pick time with `ci_resource_locks` (one running job per project and group name), instead of the library's in-memory admission.
  - Protected variables reach only jobs of pipelines whose ref is protected (for a merge request pipeline: its source branch; BiGit has no forks yet). Variable values are write-only and audited without values. Schedule variables and run-time pipeline variables are sealed the same way.
  - Caches are stored by the server as files under the uploads root (`ci-cache/<project>/<random>`): `bigit-storage` has no cache key. Entries are separated by `protected`. `key:files` uses a digest of the files' blob ids at the commit (GitLab uses the last commit that touched them).
  - Artifacts: archives must be zip; the central directory is read to reject zip-slip names and ZIP64 and to browse, nothing is ever extracted. There is no single-file download from an archive yet. JUnit uploads are accepted and discarded (no XML parser; CI-12 is P2), so an XXE payload is inert.
  - A trace checksum mismatch is logged only. Traces keep the first 16 MiB; finished traces are deleted after 90 days, unused caches after 30 days.
  - A paused runner gets `204` at once (not `409`), so runners keep polling without error handling.
  - The runner payload differs from the runner's `protocol.rs` only by additive fields: `variables[].raw` and `artifacts[]/cache[].untracked` (omitted when false). `git.before_sha` is always a string. `cache[].policy` is expanded on the server and always a literal (`pull`, `push`, `pull-push`). `git.repo_url` embeds the job token as in GitLab.
  - "Merge when pipeline succeeds" uses separate endpoints (GitLab sets it through the merge endpoint) so the merge contract stays unchanged. The merge runs as the user who set it with every check evaluated again; a failure cancels it with a system note and an audit event, as does a push to the source branch.
  - The trigger endpoint is authenticated by the trigger token alone (like the one-click unsubscribe) and rate limited per project.
  - Cron uses `croner` (MIT) with `jiff`'s bundled time-zone database.
- **Consequences:** cross-project `needs:project` artifacts, JUnit reports, single-file artifact download, the failed-pipeline email body (generic text) and webhooks for pipelines remain open. Caches need a volume shared by all server processes (the uploads volume).


## 2026-12-14 - Real runner in the dev stack and CI follow-ups

- **Context:** the M4 gate needs a real runner, and the first CI server build left gaps (test reports, artifact files, skipped pipelines, pipeline emails).
- **Decision:**
  - The dev stack gets an optional `ci` Compose profile: `bigit-runner` with its own Docker-in-Docker daemon on an internal network. The daemon container is privileged in the dev stack only and listens on a Unix socket; jobs never touch the host's Docker socket. Jobs reach the server through a TLS gateway with a throw-away private CA, so certificate verification stays on. Production uses a rootless daemon under a dedicated user and has no runner in its Compose file.
  - The helper image is imported into the runner's daemon instead of being pulled from a registry. The runner image is based on wolfi-base so its entrypoint script has a shell.
  - `bigit-admin runner-registration-token` mints an instance registration token on the server host; the audit event has no actor.
  - A job token is accepted for `git clone` even when the job's user is an administrator. It stays read-only and scoped to the job's project. Deploy and project tokens still exclude administrators.
  - Only failed and errored JUnit cases are stored (totals for all), capped at 1000 cases and 64 MiB inflated; DTDs are never processed. The merge request summary compares the head pipeline with the newest finished pipeline of the target branch.
  - `[ci skip]`, `[skip ci]` and `git push -o ci.skip` create a `skipped` pipeline. `ci.variable=KEY=VALUE` push options are capped (32 options, 4 KiB each, 50 variables) and sealed while queued. A skipped pipeline blocks merging unless `allow_merge_on_skipped_pipeline` is set.
  - Config-error and skipped pipelines run the same finish step as any pipeline (commit status, email, merge request refresh).
  - CI queries use scalar subqueries instead of outer joins, because SQLx derived outer-join nullability from the query plan and the offline metadata changed with table statistics.
  - Single files are streamed out of artifact archives with the same response headers as uploads; archives are never extracted on the server.
- **Consequences:** push options are not yet tested end to end with a real Git client. The hosted workflow job that runs the real-runner gate is unverified until it runs on GitHub.


## 2026-12-14 - Registry in the server process

- **Context:** M5 needs an OCI distribution server, Docker token auth, scans, cosign verification and GC. The architecture sketched a separate `bigit-registry` binary that fetches JWKS over HTTP and posts events to `/internal/registry/events`. The server already owns the storage volume, the database pool and (now) the token signing key.
- **Decision:**
  - The registry runs inside `bigit-server` on a second listener (`BIGIT__REGISTRY__LISTEN`, port 5000) with its own router: OCI error JSON everywhere, streaming bodies, no API timeout, body limit or problem+json envelope. Caddy routes `bigit-docker.nshub.net/v2/*` there. The API port never serves `/v2`. `crates/bigit-registry` becomes a library (protocol types, JWT, cosign, Trivy report parsing, cleanup rules); the stub binary is removed.
  - Registry tokens are ES256 JWS made with the RustCrypto `p256` crate (no `jsonwebtoken`, which would pull RSA). `kid` is the RFC 7638 thumbprint. Each grant carries `bigit_project_id` so a renamed or recreated path cannot reuse a token. The registry verifies in-process (current and previous key); `GET /internal/registry/jwks` publishes the keys.
  - Events are in-process: the manifest push transaction records tags, references, the scan and the signature check and writes the activity event. There is no `/internal/registry/events`.
  - Background registry work (scans, signature checks, cleanup policies, GC, upload expiry) runs as server tasks with database claims (`FOR UPDATE SKIP LOCKED`, leases, an advisory lock for GC), like CI's periodic work, because the worker has no storage volume or signing key.
  - GC uses fencing timestamps instead of a read-only window: pushes touch `referenced_at`/`last_referenced_at` in the recording transaction; GC deletes re-check them in their own `WHERE`; blob files change only under a per-digest transaction advisory lock. Grace period 24 h.
  - Uploads are resumable sessions in `registry_uploads` (offset, lease); chunks append to one file; single-chunk uploads are hashed while streaming, chunked ones once at the end.
  - Cosign verification uses RustCrypto (`p256` ECDSA with DER signatures, `ed25519-dalek` strict verification), not sigstore-rs. Public-key verification needs only ECDSA P-256 and Ed25519, which are already in the dependency tree (no new crates, nothing new for `cargo deny`/`cargo audit`); sigstore-rs would add its keyless (Fulcio/Rekor/TUF/OIDC) machinery, which v1 does not use, and was not evaluated further. Keys are trusted per project, ancestor group and instance. A signature or attestation artifact is recognized by its content (cosign artifact types, simple-signing or DSSE layers), never by its tag name, so a `.sig` tag cannot exempt an unsigned image from `require_signed_images`.
  - Trivy runs as the client of the existing Trivy server, as a subprocess of the server (binary copied from the same pinned image), against the server's own registry listener with a one-repository pull token in `TRIVY_REGISTRY_TOKEN`. No HTTP call is made by BiGit code, so `SafeClient` does not apply; the Trivy server URL is validated as a bare origin. Findings are stored as rows (not a report file) for filtering and keyset paging.
  - Docker clients reach the token endpoint with Basic credentials; anonymous pulls are not offered, even for internal projects. Deploy tokens act by scopes alone (GitLab semantics); `CI_JOB_TOKEN` now carries `write_registry` and pushes only to its own project.
  - Cleanup policies follow GitLab's rules (keep N per image, older than, delete and keep regexes evaluated as whole-name RE2-style matches with the linear-time `regex` crate and size limits; `latest` is never removed).
  - Conformance: `deploy/oci-conformance.sh` runs the official distribution-spec suite pinned at v1.1.1 (commit `a139cc4`) against the registry listener, with all four workflows enabled. It passes 74 tests and skips 5. Two skips are setup steps that only run for a pull-only or a push-disabled configuration. The other three are cross-repository mount checks that the suite runs only after a `201` mount, and its HTTP client (reggie 0.6.1) deletes every query parameter when it retries a request after a `401` challenge. The retried mount therefore becomes a plain upload (`202`) on any token-auth registry. The mount path (`201`, a challenge naming both repositories, and a fallback to an upload when the source is refused) is covered by the integration tests and was checked by hand against the running stack.
- **Consequences:** registry and API scale together (one process type). Webhooks for registry events wait for M6. The OCI catalog stays disabled. Keyless signing is out of scope. A deployment must give the server the JWT key and the Trivy server address; the old `registry` service name in Caddy is gone.


## 2026-12-14 - Webhooks, SafeClient and search (M6)

- **Context:** HOOK-1, HOOK-2, SRCH-1 and SRCH-2. GitLab CE was the reference for payloads, event names, alert status and the auto-disable thresholds. Group hooks are an EE feature in GitLab; BiGit builds them because the PRD asks for them, from the PRD and the public docs only.
- **Decision:**
  - **SafeClient** (`bigit-core::net`, feature `net`) is BiGit's own small client on hyper and rustls. It resolves names itself, checks every address, and connects only to the address it checked (no second lookup, so DNS rebinding cannot swap it). Every redirect is checked the same way. Without an allowlist entry it refuses loopback, private, link-local (including metadata), CGNAT, ULA, documentation, reserved and IPv4-mapped forms of these, `localhost`, single-label names, ports below 1024 other than 80/443, and plain `http`. Unspecified, multicast and broadcast addresses cannot be allowlisted. Every outbound HTTP request of the server and worker goes through it; webhooks are the only one today. Mail is SMTP to the configured relay, and `bigit-runner` is a separate binary whose only HTTP peer is the BiGit server it is registered with.
  - The allowlist is the union of `BIGIT__OUTBOUND_ALLOWLIST` and an admin setting (`instance_settings.outbound_requests`), at most 1000 entries, as GitLab's `outbound_local_requests_allowlist`.
  - Deviations from GitLab: plain-`http` hooks need an allowlist entry; TLS is always verified (no `enable_ssl_verification`, a private CA goes in `BIGIT__WEBHOOK_CA_FILE`); the secret is never sent as a header (GitLab sends `X-Gitlab-Token`); instead each request carries `X-BiGit-Signature` (HMAC of the body, as the PRD says) and `X-BiGit-Signature-V2` (HMAC of timestamp, delivery UUID and body, so receivers can refuse replays). Failed deliveries are retried 3 times (1 min, 10 min, 1 h); GitLab does not retry. User emails in payloads are `[REDACTED]`, as in current GitLab.
  - Events are written to the job queue in the same transaction as the change (an outbox), so a rolled-back change sends nothing. Pipeline and job status changes are queued by database triggers, because CI updates statuses in many places. The worker fans an event out to the hooks at send time (so a hook created later never sees older events) and records one delivery per attempt; a unique index makes the fan-out idempotent.
  - Confidential issues and notes on them raise only the `confidential_*` events. The push branch filter is applied at fan-out. Paused and disabled hooks are skipped at fan-out and at send time.
  - Delivery rows keep the exact body sent (4 MiB cap) and a 16 KiB response excerpt, and are pruned after 7 days.
  - **Search** uses Tantivy 0.27 inside the API server process (one writer per index directory), not worker jobs: the "index jobs" are rows of `search_queue`, a set table filled by database triggers and by pushes to the default branch, drained in batches of 200. A row is deleted only after the index commit that covered it, and only if it was not changed meanwhile, so no update is lost. The index stores each document's ACL (project, namespace ancestors, visibility level, confidential, author and assignees); a query is filtered by the caller's memberships (read per request, at most 5000 grants) and every returned page is re-checked in Postgres. A stale index can miss results but cannot show something the caller may not read. Pages can therefore hold fewer than `per_page` items.
  - The index lives in `search/` under the storage volume, because the image creates only `/data/repos` and `/data/storage` for the unprivileged user; a separate volume would need a Dockerfile change. A `VERSION` file makes a schema change wipe and rebuild the index.
  - Code search covers the default branch only, indexed incrementally from the last indexed commit (`diff-tree`), with per-file (1 MiB), per-project (50 000 files, 512 MiB) limits and skips for binary, minified, lock and vendored files. Identifiers are split at camelCase and snake_case boundaries. Wildcards and regular expressions are refused, and results stop at 1000 deep, so no query can scan the whole index.
  - Search needs a signed-in user (404 otherwise): BiGit has no public visibility, so an anonymous caller could find nothing.
- **Consequences:** registry push events are not sent yet (the registry is built separately); member, system, wiki, deployment and release hooks are not built. Only one server process may write an index directory; scaling out the API needs a shared indexer first. Search results are ranked by BM25 only (no recency boost).


## 2026-12-14 - Package registries (M6)

- **Context:** PKG-1..4 ask for npm, cargo (sparse index) and generic registries with PAT, deploy-token and `CI_JOB_TOKEN` auth. GitLab CE was the reference for the npm and generic APIs (field names, `select=package_file`, `JOB-TOKEN`/`PRIVATE-TOKEN`/`DEPLOY-TOKEN` headers); GitLab has no cargo registry, so cargo follows the Cargo book's registry web API and sparse index format.
- **Decision:**
  - **Storage** is content-addressed per project and type, `packages/<type>/<project_id>/sha256/<aa>/<hex>`, instead of ARCHITECTURE's `<name>/<version>/<file>`: no client text reaches a path and identical files are stored once. `package_files` has no `file_path` column. Uploads stream to `packages/uploads/<random>`, are hashed while streaming, checked, and moved into place inside the recording transaction under a transaction advisory lock on `(project, type, sha256)`. Before the move the object is queued in `package_file_orphans`; deleting a file row queues it too (trigger). A server task (the worker has no storage volume) deletes a queued object after a 1 h grace if no row references it, under the same lock, and removes uploads abandoned for 24 h.
  - **Names** are unique per top-level namespace and type (an npm scope or cargo index spans the namespace; GitLab enforces the same for npm), checked under an advisory lock on the name. Cargo names collide case-insensitively with `-` equal to `_`, and versions collide ignoring build metadata. Every version is immutable; a generic file name may not be uploaded twice into one version (GitLab allows duplicates; BiGit answers 409).
  - **Auth** accepts tokens only, never passwords. Credentials: `Authorization: Bearer`, a bare `Authorization` value (cargo), `Basic` with any login and the token as password, `JOB-TOKEN`, `PRIVATE-TOKEN`, `DEPLOY-TOKEN`; two credentials at once are refused. A PAT reads with `read_package`, `write_package`, `read_api` or `api` and writes with `write_package` or `api`. Deploy and project tokens act by their package scopes; deploy tokens never delete. `CI_JOB_TOKEN` reads and publishes in its own project only (its scopes carry `read_package`; CI-9 lets it publish), capped at Developer, and links the package to its pipeline. No credential → 401, a missing scope → 403 before any lookup, a hidden project → 404, in each client's own error format. Unknown tokens count against the strict per-address bucket; publishes against a per-user bucket (600/h).
  - The API envelope leaves npm and cargo error bodies alone (a response extension marks them). The protocol routes are merged outside the API's 10 MiB body limit and 30 s timeout, with their own concurrency limit (256), like the runner protocol; caps are per format (`BIGIT__PACKAGES__MAX_{NPM,CARGO,GENERIC}_BYTES`) plus a per-project quota (`BIGIT__PACKAGES__PROJECT_QUOTA_BYTES`, default 50 GiB).
  - **npm:** the publish body is parsed as a stream (the base64 tarball is decoded on the fly; the JSON around it is capped at 16 MiB); `dist.integrity`, `dist.shasum`, the declared length and the tarball's `package.json` must match. Tarballs are inspected (gzip and tar headers only, never extracted): one top-level directory, no absolute paths, `..`, links or devices, at most 1 GiB inflated and 100 000 entries. Deprecate and unpublish (packument `PUT`s without a tarball, `DELETE …/-rev/…`) need Maintainer. A first publish of a name at the instance endpoint goes to the token's own project, else the namespace's `packages` project, created when the publisher is a group Maintainer and only after the body proved to be a new version. No upstream proxy.
  - **cargo:** a sparse index per namespace (top-level or nested), built per request from the stored index line and the current yank status, with a strong ETag. `config.json` requires auth. The target project of a new crate is the holder of the name, else `package.metadata.bigit.project`, else the token's own project, else the namespace's `packages` project. Yank needs Developer (cargo's owners model does not exist here; the owners endpoints answer an error).
  - Webhooks: HOOK-1 lists no package events, so none are sent.
  - The real-client tests are `#[ignore]`d `#[sqlx::test]`s that start the API in process (or use a running stack through `BIGIT_CLIENT_TEST_*`) and fail when `npm` or `cargo` cannot be started.
- **Consequences:** a project's package objects are shared across its versions only (not across projects). Group-level package lists, Maven/PyPI/NuGet and npm audit/search endpoints are not built. The UI (FE) is still to do.

## 2026-12-14 - Boards, wikis, snippets, releases, web editing and templates (M7)

- **Context:** ISS-5, ISS-6, WIKI-1, SNIP-1, REPO-9 and REPO-10. GitLab CE was the reference for the API shapes (`/boards`, `/wikis`, `/snippets`, `/releases`, `/repository/commits`, `/templates`), the board move service and the relative-position algorithm. Group wikis and multiple group boards are EE features in GitLab; group wikis are not built, group boards are (the PRD asks for them), from the public docs only.
- **Decision:**
  - **Boards:** projects and groups may have several boards. Each board has real `backlog` and `closed` list rows (GitLab stores them too) plus label lists with a contiguous position. Moving a card uses GitLab's `POST /projects/:id/issues/:iid/move` board semantics (`board_id`, `from_list_id`, `to_list_id`, `move_before_id`, `move_after_id`) instead of a board-specific endpoint. Issue order is `relative_position`, a sparse `bigint` (gap 1024) shared by all projects under the same top-level namespace so group boards order consistently; a transaction advisory lock per root serializes moves, unpositioned neighbours are materialized on demand, a full gap triggers a rebalance of that root, and non-adjacent neighbours are 409. Board changes are pushed over the realtime channel `board`.
  - **Wikis** have no tables: pages, titles and history come from the wiki repository (`<shard>/<id>.wiki.git`, branch `main`). Only Markdown pages are supported (no AsciiDoc/RDoc/Org). Edits use `last_commit_sha` and a compare-and-swap ref update; a stale edit is 409 (GitLab answers 400/"someone else edited"). Attachments are uploaded as the raw body (`?filename=`), like project uploads, not multipart. Wiki changes raise no webhooks, events or search entries yet.
  - **Snippets** are private or internal (BiGit has no public visibility), with one to ten flat files (no directories) up to 1 MiB each, versioned in `snippets/<shard>/<id>.git`. Personal snippets need a signed-in user even when internal. Snippet comments (discussions) are not built yet, although `noteable_visible` already accepts `snippet`. Deleting a snippet removes its row; its repository stays on disk unreachable (ids are never reused).
  - **Git for wikis and snippets** accepts passwords and personal access tokens only: project, deploy and CI job tokens are bound to the project repository and are refused, so they cannot reach content of another permission model. Pushes may only create or fast-forward `main`; trees are validated server-side in pre-receive.
  - **Releases** need repository access to read (Reporter+, or any signed-in user on an internal project), because they expose tags and commits; GitLab lets Guests read releases of public projects, which BiGit does not have. A missing tag is created as a lightweight tag through the push policy (protected tags enforced); annotated tag messages (`tag_message`) are not supported. Link URLs must be `http(s)` without credentials.
  - **Web editing** (`/repository/commits`, `/repository/files`) commits without a working tree and moves the branch with the same protected-branch policy as a push (new branches included), then runs the post-receive bookkeeping. A stale `last_commit_id` is 409.
  - **Templates** are read from `.bigit/issue_templates` and `.bigit/merge_request_templates` and also from GitLab's `.gitlab/…` directories, so imported projects keep their templates; on a name clash `.bigit` wins.
- **Consequences:** the frontend builds board drag-and-drop on `move`/`reorder` with optimistic updates and must reload a list on 409. Wiki and release webhooks, wiki search, snippet comments, group wikis and AsciiDoc pages are left for later milestones.

## 2026-12-14 - Git LFS, mirroring and import (M7)

- **Context:** REPO-6, REPO-7 and REPO-8. GitLab CE (`LfsApiController`, `LfsLocksApiController`, `Gitlab::ImportExport`, the GitLab REST API docs) was the reference for behavior and field names. Pull mirroring is an EE feature in GitLab; BiGit builds it from the PRD and the public docs only. Git's own HTTP client cannot use `SafeClient`, and the worker has no access to repositories.
- **Decision:**
  - **Where it runs:** mirror runs and imports are server tasks (like CI and the registry), claimed from their tables with a lease, a per-project advisory lock and a `run` fencing counter; one run per project at a time, and no mirror runs while the project is being imported.
  - **Outbound Git:** `bigit_git::remote` wraps every network Git call. `SafeClient::vet` (new, additive) applies the request rules without sending anything and returns the vetted addresses; Git is pinned to them with `http.curloptResolve`, so it never resolves the name itself (no DNS rebinding). `http.followRedirects=false` (a redirect is a failure, never followed), `protocol.allow=never` with only `https` (and `http` for allowlisted destinations) enabled, also through `GIT_ALLOW_PROTOCOL`, so `file://`, `ext::`, `ssh` and `git://` are refused by Git as well as by the URL check. No system or global configuration, no credential helpers, askpass or proxies (cleared environment), hooks disabled, no submodule recursion, `fsckObjects` on. Credentials travel as an `Authorization` header in `GIT_CONFIG_*` environment variables, never in the URL or arguments. A watchdog kills Git and its helpers (process group on Unix, `taskkill /T` on Windows) on a deadline (10 minutes) or when the received pack exceeds `BIGIT__MIRROR__MAX_BYTES` (2 GiB). Git's output is never stored: failures become fixed messages.
  - **Mirrors:** HTTPS only (SSH remotes are not supported). One pull mirror and ten push mirrors per project. Pull mirrors fetch into `refs/bigit-mirror/<id>/` and apply all ref changes in one atomic `update-ref --stdin` with compare-and-swap, then delete the staging refs. Diverged refs are kept and reported unless `mirror_overwrites_diverged_branches`; protected branch rules do not apply to mirror updates (as in GitLab). The changes are recorded as a push by the mirror's creator, who must still have write access; pipelines only with `mirror_trigger_builds`. Push mirrors are forced and pruned unless `keep_divergent_refs`. Failures back off from the interval, doubling up to a day; "sync now" is limited to once a minute per mirror.
  - **Imports:** a separate `POST /projects/import` (so credentials never pass through the project create contract), plus `import_url` on project create for public repositories. GitHub: repository by URL only — REPO-7 asks for the GitLab API import of issues and merge requests, not GitHub's, so GitHub issues and pull requests are out of scope. The GitLab importer reads API v4 through `SafeClient` with a bearer token (dropped by the client on a cross-origin redirect), follows `x-next-page`, honors `Retry-After`, and caps every list. Every entity is written in one transaction with its `import_entities` row, so a resumed import skips what exists. Original issue and merge request numbers are kept and the project counters raised past them. Users map by public email, then username; unmatched authors become the importing user with a code-formatted attribution (no mention). Markdown is stored as is and rendered by the sanitizing renderer at read time. Merge requests from forks, or whose commits are not in the repository, are skipped and counted; merge request heads are kept under `refs/merge-requests/<iid>/head` as GitLab does. Credentials are deleted when an import finishes or fails.
  - **LFS:** objects stored once by oid and linked per project; download needs a link, and a link needs a full upload verified against the oid while streaming. Action URLs carry a `RemoteAuth` token: the master key seals `{user, write, expiry}` with associated data naming the project (`lfs:token:<project>`), so a token cannot be forged, read, or used on another project or for another operation, and access is re-checked on each request. Per-object (5 GiB) and per-project (10 GiB) limits are environment settings. `git-lfs-transfer` (pure SSH transfer) is not implemented; clients fall back to `git-lfs-authenticate` and HTTPS.
- **Consequences:** LFS objects are not garbage collected yet (an unlinked object stays in storage; links are removed with their project), and a push is not checked for LFS pointers whose objects are missing. Imports and mirrors do not carry LFS objects. Imported comments are not linked to diff positions, and approvals, reactions, wiki, releases and CI settings are not imported. `refs/merge-requests/*/head` of imported projects are advertised to clients like branches. The real GitLab and GitHub services were not contacted by any test; the importer is verified against an in-process mock of the GitLab API.

## 2026-12-14 - Operations hardening (M9)

- **Context:** M9 OPS: backups and restores, master key rotation, the monitoring profile, the security workflow, a load test and a production readiness review of `deploy/`. Binding operator decisions: provider snapshots are the production backup (no off-site target), production is limited to the operator's single IP (Git SSH on 22 included), the runner runs on the server as `bigit-runner` with rootless Docker, and releases go through `deploy/release.sh`.
- **Decision:**
  - **Backups are host scripts, not `bigit admin backup`/`restore`.** A backup has to stop services, run `pg_dump` in the database container and read two volumes. Only the host has all of that without mounting the Docker socket into a container. `deploy/backup.sh` and `deploy/restore.sh` do the orchestration. The crypto is in `bigit-admin` (`backup-encrypt`, `backup-decrypt`, `backup-keygen`), which runs in a throw-away container with no network, no capabilities and a read-only root. Each component is a separate age file listed in a `MANIFEST` with SHA-256 and size.
    - The default is maintenance mode (server and worker stopped). `--online` is documented as not fully consistent.
    - `search/` is excluded; CI caches are included.
    - Restore refuses a non-empty target unless `--force`, recreates the database (`DROP … WITH (FORCE)`, then a single-transaction `pg_restore`), never deletes volumes, runs migrations, verifies the audit chain in SQL and queues a reindex.
    - `secrets.tar.age` is never restored automatically.
    - Restores are database-wide, which avoids per-row work and keeps the audit trigger out of the way: triggers are created in the dump's post-data section, after the rows.
  - **age keys are post-quantum hybrid only.** The `age` crate is built without its default features, so `bigit admin init` already generated `age1pq1…` keys and X25519 keys are refused.
  - **Key ring and rotation.**
    - `MasterKey` holds a current and an optional previous key (`BIGIT__SECRET_KEY_PREVIOUS_FILE`). It opens with either key and seals and derives with the current one; configuring the same key twice is an error.
    - `rotate-key` is resumable and online-tolerant: row-wise compare-and-swap updates, and values already under the new key are skipped. The worker must be stopped, because it derives mail links from the key.
    - It covers the eight `_enc` columns, sealed recipients in `email_changed` jobs and the hashes of unsent invitation, reset and confirmation links. A test compares the registry with every `bytea` `%_enc` column in the schema.
    - Unsubscribe links (sealed, 60 days) and LFS tokens (30 minutes) are invalidated unless the previous key stays configured. Sent links keep working, because only their hash is stored.
  - **Metrics.** A separate listener (`BIGIT__METRICS__LISTEN`, port 9464) serves only `GET /metrics`. Like `/internal/*`, it is protected by network placement (never published, never routed by Caddy), not by the policy extractor. Labels use route templates (`MatchedPath`); Git transport is labelled `git`. Queue and disk gauges are computed at scrape time. Only the server exposes metrics; DEPLOYMENT.md previously said "each binary".
  - **Monitoring profile.**
    - Prometheus v3.17.0 and Grafana 13.4.0, pinned by digest. No Alertmanager, because there is no paging target.
    - Grafana runs as UID 10001 with a read-only root and is published on `127.0.0.1:3001` only, through a dedicated `monitoring_edge` network. Its password is generated by `bigit admin init-monitoring` (`monitoring-setup`).
  - **Security workflow.**
    - Scanners run from pinned container images instead of third-party actions. Only `actions/*` and `sigstore/cosign-installer` are used, pinned by SHA.
    - Trivy scans the saved image tarballs, so it never gets a Docker socket, and also writes the CycloneDX SBOM (no separate syft).
    - The ZAP baseline runs against a throw-away stack served through the **production** Caddyfile, with only the ACME line replaced by Caddy's internal CA. ZAP's network has no internet access. Medium and high alerts fail the run unless `deploy/zap/rules.tsv` ignores them with a justification.
    - Fuzzing runs for 90 s per target on pushes and pull requests, and for 15 minutes per target weekly.
    - Cosign signs only release tags and only when `COSIGN_PRIVATE_KEY` is configured. Images are built on the server and never pushed, so it signs the SBOMs and the source archive (`SHA256SUMS` bundle), not image digests. Signing is key-based with no transparency-log upload.
  - **Production compose.** It now sets memory and PID limits (overridable), log rotation (`local` driver) and restart policies. Caddy, Trivy and PostgreSQL are hardened (read-only, dropped capabilities), and Caddy gets a healthcheck. Caddy no longer compresses `/-/events` and Git transport, sets a 30 s header deadline, and fills in default `nosniff` and `Referrer-Policy` headers.
  - **IP allowlist.** It is documented as Caddy's `remote_ip` snippet in `private-access`, imported in each site of `Caddyfile.private`, plus `DOCKER-USER` rules for 22, 80 and 443 (DEPLOYMENT.md §4.1). The files stay host-specific and ignored by git.
  - **Scripts.** `release.sh`, `backup.sh` and `restore.sh` find a service's image from that service's own `compose config` block. `config --images SERVICE` also lists its dependencies in no fixed order, so `head -n 1` could pick another image (for `release.sh`, possibly not the Caddy image).
- **Consequences:**
  - Restores need the original secrets (master key, JWT key, SSH host key), kept outside the backups.
  - Hosted CI runs of `backup-restore`, `security.yml` and cosign signing are unverified until the workflows run on GitHub.
  - Fuzz targets for Git pkt-line parsing and the Markdown sanitizer, required by §10, do not exist yet (GIT and BE workstreams).
  - `GET /api/v1/user` accepts only a session, not a personal access token (GitLab accepts both). The load test leaves it out of the API mix; BE should decide whether that is intended.
  - DEPLOYMENT.md §7 referred to a nonexistent `/-/runner/install.sh`. It now points to docs/admin/RUNNER.md, which builds the runner from the checkout.

## 2026-12-14 - AI assist: bot, AI job token, agent sandbox and results (M8)

- **Context:** AI-1…AI-6, `AI_AGENTS.md`, and the owner's rule that AI agents must never receive protected secrets or gain unauthorized access to production resources. Everything an agent reads (repository, issues, merge requests, comments, logs) is untrusted, so the boundary has to be what the agent process and its credential can do, not the prompt. The operator installs and logs in the `claude` and `codex` CLIs for the runner user; BiGit never handles provider credentials. GitLab CE has no comparable feature (Duo is EE), so nothing was ported.
- **Decision:**
  - **Bot:** `bigit-bot` is a system user created by the migration, guarded by triggers (no rename, delete, password, admin, membership; the name is reserved). It has no session or personal token, so it cannot use `/api/v1` at all. Its Git access exists only through a live AI job token.
  - **AI job token:** a new `repository_tokens.kind = 'ai_job'` (same `bgj_` format), so every existing consumer of CI job tokens (registry, packages, artifacts, caches, the API) refuses it without changes to their policy. It is bound to one agent job and project, reads while the job runs, and for write kinds pushes only the task's own `ai/` branch (checked in the pre-receive hook against the running tasks; never deletes, tags or other refs, and only through the push policy). It is revoked when the result is applied, the task fails or is canceled, and when the job ends.
  - **No CI variables at all** reach agent jobs. The `ai.allowed_variables` allowlist from the early AI_AGENTS.md draft is not built: any variable could be exfiltrated by an injected prompt, so there is no safe subset to offer.
  - **The runner never acts for the bot.** It uploads the validated JSON (`PUT /runner/jobs/:id/ai_result`) and, for write kinds, pushes the commit its helper made from the sandbox's work tree. The server validates again and writes comments and draft merge requests as the bot. This replaces the early draft where the runner called the API with the job token.
  - **Context as the requester:** built when the job is dispatched, with the requester's current permissions (Developer+); a requester who lost access fails the task. `implement_issue` on confidential issues is refused.
  - **Pipelines:** bot pushes never create pipelines (an injected `.bigit-ci.yml` cannot run with the project's secrets until a human pushes or runs it). AI pipelines (`source = 'ai'`) are hidden from pipeline lists, statuses, merge checks, webhooks and realtime merge request events.
  - **Sandbox:** CONNECT-only egress proxy from the helper image on two per-job networks (the sandbox's network is `internal`), DNS disabled in the sandbox, non-root, read-only root, no capabilities, resource limits, hard timeout, log driver off, login directories mounted read-only. Clone and push run in separate helper containers that hold the token; the sandbox never sees it.
  - **Prompts:** versioned templates; untrusted text fenced with a per-task random nonce that content cannot reproduce or close; per-section caps with truncation markers; secret redaction. These reduce risk but are not relied on.
  - **Results:** strict per-kind schemas (`deny_unknown_fields`, sizes, safe paths, no bidi/control characters) checked by the runner and again by the server; review comments must land on lines of the merge request's diff (others are dropped and said so); bot output is never mention-scanned; changes become draft merge requests that a human must mark ready. Review comments have no `suggestion` field yet, so there is nothing to apply-check.
  - **Quotas:** counted from `ai_tasks` (no `ai_quotas` table): per project, per user in a project and per instance per day, queued-or-running per project, one active task per `ai/` branch, 60 requests per user per hour.
- **Consequences:** the frontend builds the task list, buttons and settings from the `AiApi` contract. AI usage is reported only when the CLI reports it. Tests never contact an AI provider: a fake agent (`bigit-runner fake-agent`, `bigit_core::ai::fake`) with hostile modes stands in for the CLIs; the operator runs the manual smoke test in AI_AGENTS.md §4.1. Automatic triage of new issues, the 👍/👎 feedback control and prompt overrides per project are not built.

## 2026-12-14 - CI/CD user interface

- **Context:** the M4 frontend task.
- **Decision:**
  - The job log renders in windows of fixed 20 px rows, so multi-megabyte logs stay responsive. Log content is always rendered as text nodes. 256-colour and truecolour ANSI codes are mapped to a 16-colour palette, and the log panel is dark in both themes. Section-end marker lines are hidden, so visible line numbers can skip.
  - The pipeline editor uses CodeMirror with live lint. It could not commit when it was built, because the commits API arrived later with M7; wiring it up is part of the next frontend pass.
  - "Merge when pipeline succeeds" state is read from system notes until the merge request response carries it.
  - The UI subscribes to live topics before it writes, because server-sent events are not replayed.
- **Consequences:** still missing from the API: a username filter and `stages` on the pipeline list, project-wide jobs and artifacts lists, a live topic for a project's pipelines, variables on manual-job play, and an admin list of all runners.

## 2026-12-14 - Registry, packages, webhooks and search user interface (M5, M6)

- **Context:** the M5 and M6 frontend tasks.
- **Decision:**
  - Scan status and pending webhook deliveries are polled (5 s and 3 s), because the server has no live topics for them.
  - "Scan again" is offered to Developers and above, as the API allows.
  - The webhook form repeats only the server's URL syntax rules. Whether a destination is allowed stays a server decision.
  - Search result links are built from paths, not from the API's `web_url`. Inside a project, search opens on the Code scope.
  - The image tag page lists the config blob together with the layers, as the API returns them.
- **Consequences:** the registry list shows no size or last push time, search tabs show no counts, and user results are not links (there is no profile page). Each needs an API addition first.

## 2026-12-14 - Boards, wiki, snippets, releases, web editor, mirroring and import user interface (M7)

- **Context:** the M7 frontend tasks.
- **Decision:**
  - Web editor URLs follow GitLab (`-/edit`, `-/new`, `-/upload`, `-/new_dir`). A new directory is created by committing a `.gitkeep` file.
  - Cards move by pointer drag and, for keyboard users, through a Move menu on each card.
  - Git LFS settings sit on the repository settings page (Maintainer). Mirroring has its own settings page. A new mirror defaults to push.
  - Import is offered as tabs on `/projects/new` and at `/projects/import`.
  - Deleting a wiki page returns to the wiki's page list. A tag row links to its release, or offers "Create release" to Developers and above.
- **Consequences:** the editor checks that a branch exists by paging the branch list and reads a file's last commit from the commit list, until the API has a single-branch endpoint and `last_commit_id`. The group board's project picker filters the project list by path. Navigation cannot hide the wiki, snippets or LFS when they are off, because the project response does not carry those flags yet.

## 2026-12-14 - AI assist user interface, keyboard shortcuts and help pages (M8, M9)

- **Context:** the M8 frontend task and the M9 documentation task.
- **Decision:**
  - The help pages at `/-/help` are compiled from `docs/user/*.md` into a module that is committed, so the web image needs no access to `docs/` at run time. The admin guide (`docs/admin/`) is linked, not rendered in the product.
  - Keyboard shortcuts are always on; there is no per-user switch yet. `/` opens the command palette, which holds search.
  - The UI recognises the bot by its username until user references carry `is_bot`.
- **Consequences:** the AI buttons for release notes and CVE fixes are wired into the release form and the registry findings in the accessibility pass that follows.

## 2026-12-14 - Browser tests share the pooled accounts' sessions

- **Context:** with every milestone's specs in one run, the suite made more than ten password sign-ins for the same account from one address, and the sign-in limit (ten per 15 minutes, SECURITY.md §2) correctly refused the rest.
- **Decision:** global setup signs each pooled account in once and passes the session to the workers in memory. Specs reuse it. A spec that enters sudo mode asks for a session of its own, because sudo belongs to the session. No limit was changed.
- **Consequences:** a spec that signs out, or changes the pooled account's password or sessions, must use its own session.

## 2026-12-14 - Dev runner image builds, the dev registry for jobs, and browser-test tokens

- **Context:** Kaniko needs root and a registry login, but the dev runner runs job scripts as `1000:1000`. Job containers cannot reach `CI_REGISTRY` (`localhost:5443`) or the token address (`http://localhost:3000`). BuildKit pushes an attestation entry with the platform `unknown/unknown`. Token creation is limited to 10 per 15 minutes per user.
- **Decision:**
  - The dev runner adds a `kaniko` entry (tag `kaniko`, `user = "image"`). Every other job keeps the unprivileged default. Production operators run image builds on a dedicated runner entry in the same way (CI_SPEC.md §8).
  - The dev `runner-gateway` serves the registry to jobs at `https://bigit.ci.internal:5443` and rewrites the token address in the login challenge. The token audience stays `localhost:5443`. This is development only, and TLS stays verified with the gateway CA.
  - Registry attestation entries are neither platforms nor scan targets.
  - Browser tests add `host:port` entries to the outbound allowlist and remove only their own. Specs that only need a credential share one run token, created in global setup and revoked in teardown.
- **Consequences:** a Kaniko job needs the `kaniko` tag, a login step and, in development, `--registry-certificate` pointing at the gateway CA. Image tags built with BuildKit get a settled scan.

## 2026-12-14 - First production release from a git checkout

- **Context:** the operator asked for the current state to be deployed while the security review fixes were still in progress. The host ran a file-copy install of an M2 build.
- **Decision:**
  - `/opt/bigit` became a git checkout and `deploy/release.sh` deployed it. The host files were kept; the old tree and a copy of the host files stay on the server until the operator removes them.
  - Access stays limited to the operator's address on both host names through `private-access`, which now also lists the server's own public address so that the runner on the server can reach BiGit. Loopback and IPv6 paths remain refused.
  - Ports 80 and 443 stay open at the network level, because Caddy obtains certificates with challenges that arrive on them. Caddy closes every connection from an address that is not listed.
  - Git SSH is published on port 22 for IPv4 only. A systemd unit (`bigit-firewall.service`) keeps a `DOCKER-USER` rule that admits only the addresses in `/etc/bigit/ssh-allow`. The rule has not been tested from a foreign address.
  - The CI runner runs as the user `bigit-runner` with its own rootless Docker daemon (docs/admin/RUNNER.md). The AI agent runner is not installed and `BIGIT__AI__ENABLED` stays `false` until the agent credential finding of the security review is fixed.
  - No test account was created on production: accounts cannot be deleted, and existing accounts must not be used for tests. Checks that need a session were left to the operator.
  - `release.sh` builds one service per image. Parallel builds of services that share an image failed on the host's Docker 29 with "image already exists".
- **Consequences:** this release contains the open findings of the security review. They must be fixed and released before access is widened beyond the operator.

## 2026-12-14 - Sudo window of 10 minutes, asked once; hybrid post-quantum SSH key exchange

- **Context:** the operator reported that every administrator page and sensitive form asked for the password again, and asked for one confirmation to hold for 10 minutes. The pages ignored the server's sudo window and re-authenticated on each visit; ten confirmations within 15 minutes then hit the sign-in limit. The operator also reported OpenSSH's warning that Git over SSH did not use a post-quantum key exchange.
- **Decision:**
  - Sudo mode lasts 10 minutes (SECURITY.md §2 said 15). `GET /user` returns `sudo_expires_at` while it is in force. The web app hides the "Current password" field and opens administrator pages without a prompt during that time. The server still checks every request; the browser only remembers when the window ends.
  - `POST /admin/users` answers 409 when the username or email address is already in use, instead of 400. Other database errors are 500, not 400.
  - The SSH server enables russh's `mlkem768x25519-sha256` key exchange and prefers it. Classical X25519 stays available for older clients.
- **Consequences:** a verified sign-in also starts the 10-minute window, as before. Impersonation is capped by the same window.

## 2026-12-14 - Security review fixes: registry, import, operations

- **Context:** an independent security review of the registry, packages, the GitLab importer, webhooks, Git remotes, raw responses and the operations scripts. Each finding was re-verified against the code before it was fixed; every fix ships with a regression test.
- **Decision (registry and packages):**
  - REG-1: a manifest is a signature, attestation or SBOM artifact (exempt from `require_signed_images` and from scanning) only by content a runtime cannot run: an image manifest whose every layer is a simple-signing, DSSE, in-toto, SPDX or CycloneDX document and whose config is empty, an image config (cosign's legacy `.sig` layout) or a cosign/in-toto type. `artifactType` and tags are never trusted; indexes are never exempt. Signature artifacts may carry any tag, because they cannot be run. Migration `20261214110000_security_registry.sql` re-judges stored manifests: those that lose the exemption get their signatures checked again and are queued for a scan.
  - REG-3: a manifest fetched through the blob endpoint passes the same signed-image policy and `registry.pull_denied` audit as the manifest endpoint (the endpoint still serves it, as distribution does).
  - REG-2: the final `PUT` keeps the upload's lease, seals the upload (renames it to a private temporary path) and then hashes and promotes that same file. Leases are identified (`lease_id`), last 10 minutes, are extended every 2 minutes by a heartbeat, and a holder stops reading the body 2 minutes before its lease could run out; only the current holder can record a size or finish. A rename does not stop an open handle on Linux, which is why the write deadline matters: no writer from an earlier lease can still be writing when the upload is sealed.
  - REG-4: descriptor sizes must equal the stored blob or child manifest size (`MANIFEST_INVALID`).
  - REG-5: upload sessions are bound to the user who started them (`created_by`); the repository binds the project. They are not bound to the JWT, because Docker renews its 5-minute token during long pushes.
  - REG-6: a per-project registry quota, `BIGIT__REGISTRY__PROJECT_QUOTA_BYTES` (default 50 GiB like packages, 0 = unlimited), on the distinct blobs linked to the project (the settings' `storage_size`), checked under a per-project advisory lock when an upload is finished or a blob is mounted. The settings answer it as `quota_bytes`. Like packages, there is no per-project override yet.
  - REG-7: publishing an npm or cargo name held by a project the caller cannot see answers exactly what an unclaimed name would, up to the point of writing; where an unclaimed name would have been published, the answer is the usual "another project of this namespace already publishes a package with this name". Callers who may publish into the namespace can learn that a name is taken, as on GitLab; no one else can.
  - REG-8: the archive inspector remembers entry paths as 128-bit SHA-256 prefixes (16 bytes per entry, about 1.6 MB at the 100 000-entry cap instead of up to 400 MB).
- **Decision (import, webhooks, Git, raw responses):**
  - IMP-1/IMP-2, supersedes part of "Git LFS, mirroring and import (M7)": user mapping follows GitLab CE's `MembersMapper`. Only an import started by an active instance administrator maps source users, and only by the source user's public email against a BiGit user's verified primary email; never by username or by an unverified or secondary address. A non-admin's import attributes everything to the importing user. Unmapped content carries ``*Created by: `name` (imported from GitLab)*`` (code-formatted, no mention). Assignees are kept only when mapped and at least Reporter in the target project. Imported timestamps are clamped to the import time; system notes are not imported, and imports write no audit or event records.
  - WH-1: a webhook destination that `SafeClient` reaches only because of the administrator's outbound allowlist is treated as an internal service. The worker logs its response status but no body, and only `content-type`, `content-length` and `date`. A destination is public only if the answering address is public, the URL is HTTPS on port 80, 443 or 1024 and above, and the host passes an empty allowlist (`bigit_core::net::target::public_destination`). The delivery API applies the same rule to the hook URL for older rows. Maintainers cannot debug internal receivers from the delivery log; administrators read the receiver's own logs.
  - GIT-1: mirrors and imports by URL pin Git to the vetted addresses with `http.curloptResolve`, which Git honours from 2.37.0 and silently ignores before. BiGit reads `git --version` once and refuses `fetch`, `push` and `ls-remote` on older Git ("the server's Git is too old for remote operations (2.37 or newer is required)"), logs an error at startup and exposes `bigit_git_remote_supported`. The runtime image ships Git 2.56.1.
  - BR-1: raw blobs and archives are served as RFC 6266/8187 attachments with `nosniff`, the upload sandbox CSP and same-origin CORP. The CI artifact download in `ci/runner.rs` still builds its own `Content-Disposition`; it only receives fixed names today and is left to the CI owner (`crate::uploads::attachment` is ready for it).
- **Decision (operations):**
  - OPS-1/OPS-2: `restore.sh` decrypts and checks every archive before stopping anything, restores into `bigit_restore`, and switches databases only after `pg_restore` succeeds, so PostgreSQL needs room for a second copy of the database during a restore. `release.sh` encrypts its pre-deploy dumps to `secrets/backup_age_pubkey` when that file exists (the plaintext exists only in the root-only backup directory while it is checked) and keeps the newest 10 plus those named in `.release` and `.release.previous`. Restoring an encrypted pre-deploy dump needs the offline age identity on the host for the duration of the restore.
  - Audit chain (SECURITY.md §9): the worker verifies the chain at most once per 23 hours and stores the result in `instance_settings` under `audit_chain` (no migration). The app role can write that row, so a compromised app could falsify the reported status but not change the log; `bigit-admin audit-verify` recomputes it. Pruning is owner-only and records an `audit.pruned` event with the anchor hash; a prefix deleted without that record shows as a break. The owner credential remains the trust root.
  - Trivy has no authentication, so it is taken off the internal network instead of given a token: it shares only `public` with server and worker. It still runs as root (no capabilities, read-only root, no-new-privileges), because `docker-compose.dev.yml` extends the production service and its existing root-owned cache volume would break. Follow-up: add a chown init to both compose files in one change, then set `user: 10001:10001`.
  - Caddy runs as UID 10001 with no capabilities, binding 80 and 443 through `net.ipv4.ip_unprivileged_port_start=0`; a one-shot `caddy-volumes` service hands the existing volumes to 10001. Operator-mounted Caddy files must be readable by 10001, and `release.sh` validates them as that user.
  - PostgreSQL owner role, deviation kept: `bigit_owner` is the image's bootstrap superuser, which PostgreSQL cannot demote. A non-superuser migration role needs new credentials, reassigned ownership on existing databases and changes to the backup, restore and release scripts, which is not safe for existing installations without manual work. The owner URL stays confined to the one-shot `migrate` container; the app runs as `bigit_app`.
  - The agent CLIs are pinned to exact versions and updated by hand after a test job, not by Renovate.
- **Consequences:** registry pushes over the quota and spoofed signature artifacts are refused; images that were wrongly exempt are checked and scanned after the upgrade. A non-admin's GitLab import shows every item as authored by the importer. Upgrades need Git 2.37 or newer for mirrors and imports by URL. A restore needs room for a second copy of the database.

## 2026-12-14 - Personal access tokens on the REST API (M9)

- **Context:** SECURITY.md §2 says PATs carry scopes checked by `RequireScope`, and API.md lists `Authorization: Bearer` as an API credential, but only the namespace extractor accepted a token. The identity extractor (`/user`, to-dos, notifications, keys, …) was cookie-only, so `GET /api/v1/user` answered 401 to a token (the load test had to leave it out), and the namespace extractor treated any `Cookie` header as "not a token request".
- **Decision:**
  - Token handling lives in the two `Authorized` extractors only. `tokens::presented` reads `Authorization: Bearer` (another scheme counts as a bad token) or `PRIVATE-TOKEN`, as GitLab does. A request with the session cookie is authenticated by the session and any token is ignored; a request without one but with a token is authenticated by the token.
  - Scope per method: `GET`/`HEAD` need `read_api` or `api`; every other method needs `api`. A valid token without the scope gets 403; an unknown, malformed, expired or revoked token, a blocked or bot owner, or an owner who must enroll in 2FA gets 401 (consistent with the 2026-12-13 rule that PATs check enrollment on every request).
  - Token requests need no Origin and no CSRF token: CSRF protects ambient cookies, and a token is never ambient. Cookie requests are unchanged.
  - A token principal is never sudo, never `Pending`, and is not an administrator session. `identity::Requirement` gained `TOKENS`: `Authenticated` accepts tokens, the new `Session` requirement and `Sudo`/`AdminSudo` do not. Routes that manage the account itself (sessions, password, email, 2FA and passkeys, PAT/SSH/GPG keys, notification settings, the event stream) and every admin route stay session-only and answer a token exactly like an anonymous request. GitLab lets an `api` token do some of these; BiGit keeps them behind sudo mode.
  - `last_used_at` (tokens) is written at most every 10 minutes and `last_seen_at` (sessions) at most every minute, in the same statement that resolves the credential (a data-modifying CTE), instead of an `UPDATE` on every request. Under 50 concurrent users of one token that `UPDATE` serialised every request on one row (92 ms mean, the largest database cost of the load test).
  - Rate limits are unchanged: write limits are per user whatever the credential.
- **Verification:** `authorization_tests::tokens` walks every operation in the served OpenAPI document (more than 300) with anonymous, a session, `api`, `read_api`, each non-API scope, and expired, revoked and malformed tokens, alternating `Bearer` and `PRIVATE-TOKEN`. Default class: `api` must answer like the session, `read_api` like the session for reads and 403 for writes, other scopes 403, dead tokens 401. Session-only and own-credential routes (runner, registry token, pipeline trigger, unsubscribe) are listed patterns and must answer a token like anonymous. No dead token may ever get a 2xx that anonymous does not get.
- **Consequences:** clients can use the same token for `/user`, to-dos and notifications as for projects. Project and deploy tokens stay limited to Git, LFS, registry and package protocols. `last_used_at` is accurate to 10 minutes and a session's idle timeout to one minute.

## 2026-12-14 - Performance pass (M9)

- **Context:** ARCHITECTURE.md §12 asks for EXPLAIN-checked hot queries, no N+1 queries and no per-request waste. Measured on a throw-away stack seeded with `SCALE=large` (52 projects in groups three levels deep, 2000 issues with 4350 notes and 4300 label links, 300 merge requests with discussions and diffs, `load/big` with 5000 commits and a 2000-file tree ten directories deep, 31 pipelines with 150 jobs). `pg_stat_statements` and `auto_explain` were loaded on that stack's PostgreSQL only.
- **Findings:**
  - The largest cost by far was the `UPDATE personal_access_tokens SET last_used_at` run on every request: with 50 users on one token it serialised every request on one row lock (53–93 ms mean, about 1900 s of database time in a 3-minute run). Sessions had the same pattern (`last_seen_at`).
  - The policy SQL functions are `LANGUAGE sql` but not inlinable, so PostgreSQL planned `effective_level` (every project and group lookup), `enrollment_due` (every authentication), `issue_visible` and `mr_visible` (Markdown references) again on every call.
  - Markdown reference resolution joined projects with `(path='' AND id=$2) OR full_path=path`, which cannot use an index: a scan of all projects per rendered page.
  - Every push queued five jobs (`create_pipeline`, `update_merge_requests`, `webhooks`, `index_push`, `push_mirrors`) that no worker claims; the server handles pushes in process. They piled up (260 after seeding), every worker poll filtered them, and `bigit_jobs_oldest_due_seconds` stayed above the 900 s alert.
  - The pipeline test report read every stored failure and cut the list to 5000 afterwards.
  - Not problems: every hot list endpoint runs one batched query per kind of related data (statement counts below, independent of page size); the group issue list's per-project top-N plan reads 20 rows per visible project (about 1100 buffers for 52 projects), acceptable at this size; Git work is in `storage::run`; no endpoint looked up its project twice. `new_project` keeps its transaction open across `git init` on purpose (the project row commits only with its repository); creating a project is rare, so it stays.
- **Decision:**
  - Credential bookkeeping is throttled and folded into the resolving statement (DECISIONS "Personal access tokens on the REST API").
  - Migration `20261214090000_perf.sql` rewrites `effective_level`, `issue_visible`, `mr_visible` and `enrollment_due` in PL/pgSQL with unchanged bodies (the plan is cached per connection; results compared on 20000 issue and 3000 merge request checks), and deletes the orphaned queued push jobs. `bigit-db::git::pushed` no longer queues them. No index was missing: every hot statement already used an index; the `OR` join was a query shape problem.
  - The five reference-resolution queries (Markdown issue, merge request and commit-repository links, and the issues and merge requests a description references) resolve the project id first (`p.id = CASE WHEN path='' THEN $2 ELSE (SELECT id … WHERE full_path=path) END`), which let PostgreSQL use the primary key and the `full_path` index.
  - The test report reads at most 5000 cases (`LIMIT`).
  - Statement budgets: `perf_tests::within` counts SQLx's statement events per request. Budgets (the measured counts, each independent of row counts): `/user` 2, project list 2, project 2, issue list 11, issue 11, issue discussions 8, group issue list 12, labels 3, merge request list 12, merge request 12, merge request discussions 10, merge request changes 5.
  - No authorization result is cached across requests.
- **Results** (k6 `browse.js`, server-side means from `/metrics`, the same seeded data; baseline = the commit before this work). All on one Windows workstation (Docker Desktop) shared by k6, the server, PostgreSQL and other agents' builds, so treat them as relative: a baseline run during a compile gave 96.7 req/s instead of 161.8.

  | | Baseline, 50 VUs | After, 50 VUs | Baseline, 1 VU | After, 1 VU |
  |---|---|---|---|---|
  | Throughput | 161.8 req/s | 714.4 req/s | 64.4 req/s | 120.7 req/s |
  | API p95 / mean | 582 / 295 ms | 162 / 63 ms | 17.1 / 11.5 ms | 12.2 / 5.7 ms |
  | Failed | 5.0% (`GET /user` 401 to tokens) | 0% | 5.0% | 0% |
  | Issue discussions (mean) | 576 ms | 130 ms | 14.0 ms | 7.8 ms |
  | Group issues | 426 ms | 106 ms | 16.1 ms | 12.6 ms |
  | Issue | 419 ms | 89 ms | 11.3 ms | 5.3 ms |
  | Merge request list | 374 ms | 86 ms | 11.7 ms | 5.7 ms |
  | Merge request changes | 327 ms | 77 ms | 13.4 ms | 9.2 ms |
  | Pipeline jobs | 322 ms | 65 ms | 10.5 ms | 4.3 ms |
  | Commits | 171 ms | 41 ms | 12.1 ms | 7.3 ms |
  | Project | 167 ms | 28 ms | 8.9 ms | 2.0 ms |

  Token resolution went from 1.06 ms (1 VU) and 53.5 ms (50 VUs) per request to 0.41 ms and 0.58 ms; the project lookup from 0.70 to 0.38 ms (1 VU).
- **Consequences:** a new hot endpoint needs a statement budget. Recommendations not applied (deploy/ belongs to OPS): size PostgreSQL for the 8 GB host (`shared_buffers` 2 GB, `effective_cache_size` 6 GB, `work_mem` 16 MB, `random_page_cost` 1.1 on SSD, `max_connections` 100 is enough), load `pg_stat_statements` in production, and make the request pool size configurable (it is fixed at 10 in `bigit_db::connect`; 10 was not saturated at 50 VUs after the fixes, but the issue and merge request views fan out up to five queries at once). Open sweep items: replies inside one discussion, retried jobs, board lists, schedule variables, protected-ref rules and the npm/cargo version documents are not capped (the last two are whole documents by protocol).

## 2026-12-14 - Closing documented backend gaps

- **Context:** an audit found places where the code and `PRD.md`/`docs/*.md` disagreed. Each was checked against the PRD; where the PRD requires the feature it was built, otherwise the docs were corrected. GitLab CE (`app/services/groups/*`, `app/models/deploy_key.rb`, `lib/api/deploy_keys.rb`, `lib/api/users.rb`, `doc/api/discussions.md` for `line_range`) was the reference.
- **Decision:**
  - **TOTP self-service disable** (`DELETE /user/totp`, sudo). Refused (409) while 2FA is required, by the instance or by a group above any of the user's memberships, and no passkey remains; the grace period does not matter, because disabling would only restart enrollment. The same rule applies to deleting the last passkey with no TOTP. Disabling handles sessions as a password change does: other sessions are revoked and the current one is rotated. Recovery codes can be regenerated (sudo). Both changes send a security email and are audited.
  - **Deploy keys (AUTH-8).** Each key is an `ssh_keys` row with `project_id` and a dedicated bot user (`deploy_<uuid>`, `is_bot`, no password) that is a project member at Reporter (read-only) or Developer (`can_push`), expiring with the key. The bot gives Git the normal permission path, so no second authorization model exists. A deploy key authenticates SSH Git (and `git-lfs-authenticate`) for its own project only; wikis, snippets, other projects, the API and the web are refused. A fingerprint is unique across user and deploy keys (GitLab shares one deploy key across projects; BiGit does not, so revoking one project's key never affects another). **Protected branches and tags refuse every deploy-key push**: GitLab lets a rule allow specific deploy keys, which BiGit's protected-ref model (access levels only) does not have; this is the restrictive default. Deleting the key blocks the bot and removes its membership.
  - **Group lifecycle.** Group PATCH covers name, path, description and visibility (Owner), plus the 2FA policy (Owner and sudo). A path change or transfer rewrites the `full_path` of every subgroup and project in one transaction under the route advisory lock and records a redirect for each old path (the same `redirect_routes` table as projects). Delete is a soft delete of the whole subtree (sudo, typed full path), restorable for 7 days by an Owner; restore brings back exactly the rows deleted with the group. Visibility follows GitLab: never above the parent, never below a child. Subgroups need Maintainer on the parent (GitLab's default "Roles allowed to create subgroups"); the setting itself is not offered. `GET /groups/:old_path` answers 308 like projects.
  - Group responses do not carry `visibility` yet: the web shell tells a project from a group by the presence of `visibility`, so adding it would break the frontend. The frontend must switch its discriminator (for example to `default_branch`) before the field is added.
  - **Group access tokens (AUTH-7)** are not built in this pass: project access tokens and deploy tokens exist, and group tokens need group-scoped repository-token resolution across every protocol (Git, registry, packages). Recorded as a remaining gap.
  - **Code owner approval** is not implemented (no CODEOWNERS parser). `code_owner_approval: true` is now rejected (400) and the migration sets existing rules to false with a CHECK constraint, so no rule can block merging forever. The `code_owner_approval` merge check stays and always passes.
  - **Feature toggles** `wiki_enabled` and `snippets_enabled` are on project PATCH (Maintainer, audited `project.features`); disabled features answer 404 on the API and over Git. Clone URLs (`http_url_to_repo`, `ssh_url_to_repo`) are on the project response; the SSH host and port come from `BIGIT__SSH__PUBLIC_HOST`/`BIGIT__SSH__PUBLIC_PORT`.
  - **CI API:** pipeline `username` filter and `stages` on list items; project-wide jobs and artifacts lists (keyset on job id, `scope[]`); the `project:<id>:pipelines` realtime topic, emitted by the pipeline trigger only for non-AI pipelines on insert or status change; merge request `merge_when_pipeline_succeeds`, `merge_user`, `head_pipeline`; the administrator runner list now shows every runner type with filters; AI task list `kind` filter and `X-Next-Cursor`; `is_bot` on `UserRef`. `merged_by` is now set only on merged merge requests (it used to show who set "merge when pipeline succeeds").
  - **Manual play with variables** (`job_variables_attributes`) is not built: it needs a new sealed column per job, key rotation coverage and dispatch merging. Instead of silently ignoring the variables, `play` now refuses any non-empty body (400).
  - **User picker** `GET /users?search=` is for signed-in users only (BiGit has no public profiles), prefix-only on username and name through two partial `text_pattern_ops` indexes on active non-bot users, at most 20 results, rate-limited, returning only `UserRef` fields.
  - **Multi-line diff comments (MR-3):** positions accept GitLab's `line_range {start, end}`; the end must be the anchored line and the start a line of the same file diff at or before it (≤ 1000 lines). Both ends are traced on push; the range is dropped when its start leaves the diff while the anchor stays.
  - **To-dos (NOT-2):** emitted actions are `assigned`, `mentioned`, `directly_addressed` and `review_requested` (the table also allows `approval_required`, `build_failed`, `marked` and `unmergeable`, which nothing emits yet). NOT-2 asks for an inbox, not undo, so "undo done" is not added.
  - **Mentions:** the PRD lists `@mentions` of users only (ISS-2, NOT-1). `@all` and group mentions are not supported, as already recorded for references; no change.
  - **Forks:** `POST /projects/:id/fork` was listed in API.md but BiGit has no forking (MR-1, see "Merge requests are same-project only"); it is removed from the catalog.
  - **HOOK-1 registry push events:** not built in this pass; the webhook event list has no `registry_push_events` yet (already noted under M6 webhooks). Recorded as a remaining gap.
  - **SNIP-1 deviation:** project snippets follow the project's visibility, but personal snippets have their own `private`/`internal` visibility (there is no project to follow) and need a signed-in user; BiGit has no public visibility.
  - **Superseded:** the M4 statement "`[ci skip]` / `[skip ci]` create no pipeline (GitLab creates a skipped one)" in "CI server: pipelines, runner protocol, variables and schedules" is superseded by the later bullet in the same entry and by the CI follow-ups: these markers create a `skipped` pipeline, as GitLab does.
- **Consequences:** one migration (`20261214100000_gaps.sql`). Remaining gaps: group access tokens, registry push webhooks, manual-job variables, allowing named deploy keys on protected branches. The web UI for deploy keys, group settings, TOTP disable, the user picker and multi-line comments is not built.

## 2026-12-14 - Accessibility conventions (FE)

- **Context:** the axe audit on master found 398 WCAG 2.1 AA violations, most of them label-in-name.
- **Decision:**
  - Controls are named by their visible text plus `sr-only` text rather than an `aria-label` that differs from it.
  - Key hints are `aria-hidden` and use `aria-keyshortcuts`.
  - Code uses the GitHub high-contrast Shiki themes.
  - Below `md` the sidebar is a Radix modal drawer.
  - Dropdown menus are not portalled.
  - Role-gated pages render the same "Page not found" as missing ones.
- **Consequences:** `e2e/a11y.spec.ts` asserts zero violations with no exclusions. Code colors are slightly less saturated than the default theme. New controls must keep their accessible name starting with the visible text.

## 2026-12-14 - `cve_fix` UI deferred

- **Context:** the `cve_fix` AI task kind needs an image scan id, which no endpoint exposes.
- **Decision:** the registry "Fix with AI" button waits until the scan id is returned on the tag scan summary or on `Vulnerability`.
- **Consequences:** AI-assisted CVE fixes can be started through the API only.

## 2026-12-14 - Grouped, collapsible sidebar; group overview project list waits for an endpoint

- **Context:** the product owner found the sidebar "really full on all pages" and asked for it to be compact and grouped. Every context showed one flat list: the project or group pages, then Projects, Groups and To-Do List, then eight admin pages for administrators. They also asked to see a group's projects on the group overview.
- **Decision:**
  - The sidebar follows current self-hosted GitLab: pinned entries (Project overview, Group overview, or Your work pages outside a project or group), then collapsible sections (Manage, Plan, Code, Build, Deploy, Settings; Admin area: Overview, CI/CD, Monitoring, Settings; User settings: Profile, Access). "Your work" and "Admin area" become closed sections at the bottom of project, group, admin and user settings pages. The structure is in `docs/FRONTEND.md` → "Sidebar navigation".
  - No destination was removed; a unit test checks every previous link against the new model. The Code section gains Branches, Commits, Tags and Compare revisions, which were existing pages without a sidebar entry. Sidebar labels inside sections are short ("Members", "Repository", "CI/CD"); the command palette keeps the long names.
  - The section of the current page opens automatically, others are closed by default, and the viewer's choices are stored per context in `localStorage`. Closing the current section is not stored: it opens again on the next page in that section.
  - The user settings pages move into the main sidebar on wide screens; the in-page "User settings" strip remains below `md`, where the sidebar is a drawer.
  - The group overview does not list projects yet. `docs/API.md` lists `GET /groups/:id/projects` and `/subgroups`, but neither is implemented or in the OpenAPI document, and `GET /projects` has no namespace filter. Listing every accessible project and filtering in the browser would not scale and is not keyset-paginated per group, so the UI waits for the endpoint (contract first).
- **Consequences:** a link in a closed section is hidden until its section is opened; E2E specs use `e2e/sidebar.ts`. Keyboard shortcuts and routes are unchanged. A backend task is needed: `GET /api/v1/groups/{id}/projects` (and `/subgroups`).

## 2026-12-14 - Security review fixes: AI agent credentials and branch isolation

- **Context:** a security review found two problems. AI-1 (high): the agent sandbox received the operator's Claude Code and Codex logins (mounted read-only and copied into `$HOME`), so a prompt-injected agent could read the long-lived credential and send it out through its output, its pushed branch or the provider hosts on the egress allowlist. AI-2 (medium): the pre-receive check let `bigit-bot` push to the `ai/` branch of any running write task of the project, so one task's token could overwrite another task's branch. The operator's requirement is that AI agents never receive protected secrets.
- **Decision:**
  - **Credential gateway.** The provider credential never enters the agent container. Each agent job's egress-proxy container (the runner's own binary, outside the sandbox and on both job networks) also serves a credential gateway on port 8081. The runner sends it the provider, the injection mode, a random per-task placeholder and the credential as one JSON line on stdin (never arguments, environment or files), and closes stdin when the agent step ends, which closes the gateway. The sandbox gets the gateway URL and the placeholder (Claude Code: `ANTHROPIC_BASE_URL` with `ANTHROPIC_AUTH_TOKEN` or `CLAUDE_CODE_OAUTH_TOKEN`; Codex: a user-level `model_providers.bigit` with `env_key`). The gateway accepts only that placeholder, only `POST /v1/messages` and `/v1/messages/count_tokens` (Anthropic) or `POST /v1/responses` and `GET /v1/models` (OpenAI), strips client credentials and account headers, injects the real credential, and connects over HTTPS with certificate verification and no redirects to the fixed provider host. It logs no headers, bodies or query strings. A runner process on the host was not used because the sandbox's internal network cannot reach the host.
  - **Credential sources.** Files only: `anthropic_api_key_file`, `claude_oauth_token_file` (a `claude setup-token` token) and `openai_api_key_file`, mode 0600, read per task. Interactive subscription logins (`~/.claude/.credentials.json`, ChatGPT `~/.codex/auth.json`) refresh their own tokens inside the CLI; Codex documents no supported way to refresh `auth.json` outside the CLI, and Claude Code's `/login` refresh runs in the CLI too. Those backends are therefore refused by default; `allow_credential_in_sandbox = true` restores the old mount and is documented as unsafe.
  - **Egress.** The provider hosts are no longer on the allowlist (only the unsafe login mode adds them). The proxy accepts DNS names only, resolves them itself, refuses loopback, link-local, multicast and other special addresses always and private addresses unless the entry is in `egress_allow_private`, connects to the checked address, and bounds the request head in size and time.
  - **Leak check.** Before the log, the push or the result, the runner scans `/output` and (write kinds) the whole work tree for every credential it holds, in plain, base64 at every alignment, hex and percent-encoded forms. A match fails the task with exit code 86, which the server records as the fixed error and `code: "credential_leak"` in the `ai.task_failed` audit event. The agent's own exit code is no longer passed through.
  - **Branch isolation.** Git transport authentication resolves an AI job token to its job (`refs::ai_job`) and carries it into the pre-receive check (`check_as`), which allows only `refs/heads/<that job's task branch>`: create or update, never delete. The task owns its branch, so non-fast-forward updates of it stay allowed (re-runs push `+HEAD`). Without a job identity the bot can write nothing.
- **Consequences:** operators must replace interactive logins with credential files (AI_AGENTS.md §3.1); the `--claude-config`/`--codex-config` register flags are gone. Claude Code features that call `api.anthropic.com` directly (fast mode, the WebFetch preflight) do not work in the sandbox, and the agent can still spend model calls through the gateway while its task runs (bounded by the job timeout, `--max-turns` and the provider's spend limit). Encrypted or compressed exfiltration of a credential in the unsafe login mode is not caught by the leak check; that mode stays off by default.

## 2026-12-14 - A group's projects and subgroups on the group overview

- **Context:** the product owner asked to see a group's projects on the group overview. `GET /groups/:id/projects` and `/subgroups` were in the catalog but not built (previous entry). GitLab CE (`lib/api/groups.rb`, `app/finders/group_projects_finder.rb`, `app/finders/groups_finder.rb`, the "Subgroups and projects" overview) was the reference.
- **Decision:**
  - Both endpoints need Guest+ on the group, like every other group read (404 otherwise, anonymous included). Groups have no visibility of their own for readers yet, so GitLab's "internal group visible to every signed-in user" does not apply: a non-member gets 404 for the whole list, even when the group holds internal projects. Inside the list, the same predicate as the group issue list applies in SQL (inherited group grant from `group_grants`, or a direct project membership, or an internal project), so the list never depends on the 404 alone.
  - Orderings: `created_at` (default, newest first; pages by id) and `name` (pages by name, then id; new index `projects_by_namespace_name`, migration `20261214140000_group_projects.sql`). GitLab's default `last_activity_at` is not offered: BiGit has no project activity time, and `updated_at` only moves with settings, so showing or sorting by it would mislead. The cursor stays the numeric id of the last row; for name order its name is read only from the listed namespaces, so a foreign id cannot probe hidden names. First and following pages are separate statements so PostgreSQL's generic plan keeps the keyset condition in the index scan.
  - `Project` gains `description` (already a column). `last_activity_at` is not added (no data; see above).
  - Subgroups are listed by name with a sort over the parent's direct children (bounded by the number of children; group names live in `groups`, the parent link in `namespaces`, so no single index serves it).
  - The overview shows direct subgroups, then the group's own projects (GitLab's overview does the same; `include_subgroups` is available to API clients). Subgroups show no visibility badge: `Group` responses do not carry `visibility` yet (see "Closing documented backend gaps"). Projects show no "updated" time for the reason above.
- **Measured** (`EXPLAIN (ANALYZE, BUFFERS)`, scratch database: 53000 projects, 2222 groups, one group with 5000 projects and 20 subgroups of 200 projects, a viewer with 29 group and 100 project grants): name order, cursor 4000 rows deep, before the index: 389 buffers, all 4900 projects of the namespace read and top-N sorted; after: 159 buffers, 21 rows read (generic plan 156; with a `$5 IS NULL OR` keyset form the generic plan read 4182). Created order (existing `projects_by_namespace`): 214 buffers with 20 subgroups. Subgroups: 147 buffers. The remaining cost in each plan is `group_grants` (sequential scans of `groups`/`namespaces`, about 85 buffers), shared with the other group lists.
- **Consequences:** supersedes "the group overview does not list projects yet" in the previous entry.

## 2026-12-15 - BiGit identity and install icons

- **Context** The header and account entry cards used different stock icons. Installed icons and email must work without the app's styles or fonts.
- **Decision** Use the two-node B with themed colors in the app, a fixed indigo tile for icons, and plain BiGit text in mail. Generate raster files with the existing Sharp package. Serve only the named public assets through the login middleware.
- **Consequences** The manifest uses the dark canvas for browsers sending the dark color scheme client hint and defaults to the light canvas otherwise. Browser theme metadata follows the system light or dark preference. The maskable icon has an opaque background and keeps both nodes inside the safe circle.

## 2026-12-15 - Ref selector dropdown instead of the revision modal (FE)

- **Context:** the product owner asked for the repository branch button to open a dropdown "like GitLab" instead of a modal. Other pages chose refs through a `<select>` of the first 100 branches and tags, a select of every branch, or a plain text field.
- **Decision:**
  - One component, `RefSelector`/`RefField` in `web/src/features/repository/ref-selector.tsx`, modelled on GitLab CE's `ref_selector.vue`. It replaces the revision modal and the `RefSelect` select, and is used on the repository pages, Compare revisions, new merge request, "Create from" (new branch or tag, new release), Run pipeline, pipeline schedules and the pipeline editor. Details are in `docs/FRONTEND.md` → "Ref selector".
  - The dropdown is not portalled (it stays in the trigger's landmark) and uses a combobox search box with `aria-activedescendant` over a grouped listbox, so focus never leaves the search box while arrowing.
  - `GET /repository/branches` and `/tags` have no name filter, so no endpoint was invented: the search matches the refs loaded so far and keeps loading pages (100 refs each) until 20 match or the list ends. A typed SHA is resolved with the existing `GET /repository/commits/:sha` where commits make sense (repository pages, compare, "Create from").
  - On the repository pages, picking a ref keeps the view (tree, blob, blame, raw, commits) and the path, as GitLab does; the modal used to open the root of the new ref. If the path does not exist on that ref, the page shows its usual not-found or empty state, with the selector still there to go back.
  - Tab from the search box moves to the "View all" links and the dropdown closes when focus leaves it; Shift+Tab and Escape close it and return focus to the button.
  - Left as they are: the pipeline list "Branch or tag" filter and the merge request list "Target branch" filter (filters with an "any" state), protected ref and webhook branch patterns (wildcards), and the web editor's new branch name (a new name, not a choice).
- **Consequences:** every ref choice pages and searches all refs instead of the first 100. A search in a repository with thousands of branches can take several page requests; a `search` parameter on the two list endpoints would make it one request, and the component would switch to it without changing its props.
## 2026-12-15 - Project and group settings parity with GitLab CE (FE-S1 to FE-S9)

- **Context:** the product owner found the project and group settings incomplete next to GitLab. The audit's frontend tasks FE-S1 to FE-S9 use endpoints that already exist. GitLab CE (`app/views/groups/edit.html.haml`, `app/views/projects/edit.html.haml`, `app/views/projects/settings/repository`) was the reference for layout and wording.
- **Decision:**
  - **One frame for settings pages.** `SettingsPage` (breadcrumbs ending in "Settings › <page>", `h1` "<page> settings") and `SettingsBlock` (title, one-line description, Expand) move to `features/shared/settings.tsx`. Headings use the singular where the plural reads badly: "Merge request settings", "Webhook settings", "Access token settings"; the others are "General settings", "Repository settings", "CI/CD settings" and "Packages and registries settings". A role-gated settings page renders the standard "Page not found" (CI/CD settings showed an alert).
  - **Project General mirrors `PATCH /projects/{id}` exactly.** The page opens for Maintainers, who can change only what the API lets them (the wiki and snippets switches, and the registry, package and LFS switches on their own endpoints). The name, visibility and the Advanced block (path, archive, transfer, delete) are Owner-only and are not rendered for Maintainers; Maintainers see the name, ID and description read-only. The description stays read-only for everyone until BE-S10. Changing the path has its own confirmation step. An archived project shows Unarchive and Delete only.
  - **Feature switches save per endpoint.** One "Save changes" sends each changed feature to its endpoint in turn (project, registry, packages, LFS). This is not atomic: if a later request fails, the earlier ones stay saved (their caches are updated) and the error is shown. A feature whose settings answer 404 (off for the instance) is left out. A turned-off wiki or snippets leaves the sidebar and the create menu and its routes render "Page not found". The `g w` and `g s` shortcuts still exist (the shortcut registry gets its flags from the shell, which another workstream is changing); they lead to that page.
  - **Repository settings is a page.** The code browser's "Protected refs" tab is gone. Protected branches and tags are separate blocks over the same rules request, split by `kind`; tags show "Allowed to create" only and keep their stored merge and approval values. "Require Code Owner approval" is removed (the API refuses `true`); rules always send `code_owner_approval: false`.
  - **Deploy tokens stay Owner-only.** GitLab lets Maintainers manage deploy tokens; BiGit's API requires an Owner in sudo mode, so the Deploy tokens block of Repository settings is rendered for Owners only. Deploy keys follow their API: Maintainer, with sudo to add or remove.
  - **Group General (Owner).** Naming (name, description, ID), Permissions and group features (the two-factor policy moved from the group overview, sudo kept) and Advanced (group URL with a redirect warning, transfer, delete). The server's 409 for a transfer carries no reason, so the form lists the documented ones. Deleting leads to the new `/groups/restore` page. Left out because the API lacks them: group visibility (`Group` responses carry no `visibility`, S12) and group avatars (S20).
  - **Clone URLs from the API.** The Code dialog, the wiki and project snippets build clone URLs from `http_url_to_repo` and `ssh_url_to_repo` (the wiki's by swapping the path). A personal snippet has no project to take them from: it offers HTTPS on the page's origin only, no SSH URL.
- **Consequences:** e2e specs that opened the "Protected refs" tab, the token toggle or the group overview's security disclosure follow the new pages; `e2e/settings.spec.ts` covers the group flows, the wiki switch and deploy keys.
## 2026-12-14 - Live page updates over the existing event stream

- **Context:** pages should follow pushes, CI, issues, runners and other changes without reloads, over the existing SSE stream (no second transport).
- **Decision:**
  - Page-area topics on `/-/events/stream`: `project:<id>[:<family>]`, `group:<id>[:<family>]`, `user:<id>` and `instance:{explore,admin,runners}` (API.md "Page areas"). Database triggers (`20261214130000_live.sql`) publish them with `pg_notify` inside the writing transaction, so every writer is covered (API, Git over HTTP and SSH, web edits, merges, runners, worker, mirrors, imports, admin); wiki pages, which live only in Git, publish from the wiki handlers and the wiki push hook. Payloads carry ids and an area name; every area event says `updated`.
  - Each area is authorized like its read endpoint at subscribe time and for every event (`live_visible`); confidential issues and merge requests, AI tasks and private snippets add a per-item check (`live_gate`). Unreadable areas are accepted and stay silent, like hidden targets. The listener coalesces per area for 150 ms.
  - `project:<id>:pipelines`, introduced earlier as its own topic with change `pipelines`, became the `pipelines` page area: same name and reader rule (`ci_project_visible`), change `updated`, AI task pipelines still left out. `realtime_pipeline()` goes back to the per-pipeline topic so a status change is announced once.
  - The stream stays session-only (`Authorized<Session>`); a new cap of 300 stream opens per session and minute against reconnect loops. A per-session cap of 8 open streams and a per-user budget of 120 opens a minute were tried first and dropped: under the full browser suite (eight workers sharing two sessions) they refused 289 of 1019 opens, so pages silently lost their live updates; the existing caps of 10 streams per user, 50 per address and 5000 per process remain. A tab whose replacement stream is refused closes its old one and retries once.
  - The browser keeps one `EventSource` per tab with reference-counted topics, derives topics from the route, invalidates the mapped query keys and refetches active queries 250 ms after an event, resyncs after any gap, pauses tabs hidden for 5 minutes, defers refetches during in-flight writes, and holds them behind a "This page changed" notice while a draft or focused field is in progress.
- **Consequences:** new tables or writers need a trigger in the live layer to be followed. A runner going offline has no event, so runner lists refetch every 5 minutes; polling for registry scans, webhook deliveries, mirrors and imports was removed. React-controlled fields count as in progress only while focused or registered with `useUnsavedChanges`.

## 2026-12-15 - Spinners instead of skeletons; no layout shift; fade transitions (FE)

- **Context:** the product owner asked to replace shimmer loading everywhere with a spinner, to stop pages jumping after loading, and to fade every page transition. This supersedes the earlier rule in `docs/FRONTEND.md` ("loading skeletons, no spinners for page loads", "`loading.tsx` skeletons", "skeleton loading").
- **Decision:**
  - One `Loading` status region and `Spinner` (`web/src/components/ui/spinner.tsx`) replace the shared `Skeleton` (removed from `features/shared/form.tsx`) and the custom `animate-pulse` placeholders (boards, stage mini-graph, editors). The spinner shows after 180 ms; the region reserves its content's space (page, panel, inline variants). Busy buttons use `Button pending`, which keeps the label's width.
  - Route changes: Next.js 15.5's `experimental.viewTransition` relies on React's experimental `<ViewTransition>` (the experimental React channel), so it is not used. Instead the content region fades in on client-side route changes (`RouteFade`, Web Animations API, no new dependency), and full page loads cross-fade through the CSS cross-document view transition (`@view-transition { navigation: auto }`), with the header and sidebar as named parts that do not fade. Client-side changes have no fade-out of the old page: that would need delaying the navigation.
  - Results on screen stay while filters change (`keepWithin`, `usePages(…, { scope })`, dimmed through `aria-busy`); the header keeps the signed-in layout's slots while the account loads; `scrollbar-gutter: stable`; metric-matched fallback fonts.
  - No new dependency; the CSP is unchanged (the fades set no inline style or script).
- **Consequences:** new code must not add skeletons or "Loading…"/"Please wait…" labels; `e2e/loading.spec.ts` checks the spinner inside the content region, layout shift on four pages and that no `.animate-pulse` is left. Reduced motion turns every fade off and stops the spinner.
## 2026-12-15 - Sudo refusals are diagnosable; password-manager-safe confirmation field

- **Context:** the product owner reported, a second time, that "Invite a user" with a correct, manager-filled password failed with "Your credentials or session could not be verified." (401 `Unauthorized`). Production logs showed only `status:401` request lines: no path, no reason. The code had several indistinguishable 401 paths for `POST /auth/sudo`: a wrong password, a soft-locked account (cumulative failures, 30 minutes; the correct password was refused silently), a session rotated by a concurrent re-authentication or double submit, any database error inside the sign-in transaction (`map_err(|_| 401)`, no log), and the CSRF fetch failing for an expired session. The web client showed one sentence for all of them. Integration tests ruled out a second factor (sudo never asked for one; an administrator with TOTP re-authenticates with the password), password transformation (sign-in and sudo take the same bytes, no trimming or normalization) and a different hash path (invitation, reset and the first-administrator link all use `hash_password`; sign-in and sudo the same `verify_password`). The exact production cause could not be reproduced locally.
- **Decision:**
  - Refusals of a signed-in session carry a stable problem `code` and a precise `detail` (API.md "Errors"), recorded in a per-request slot that the API envelope reads; each refusal is logged with `reason`, `user_id` and `request_id`, and the request log line gains `method` and `problem`. Codes are only added where the caller learns nothing new (they hold the session or typed their own password); anonymous and sign-in failures keep the bare status.
  - `POST /auth/sudo` looks the user up by the session's user id (not by login), reports a soft lock as 429 `account_locked` with `Retry-After` instead of a silent 401, keeps the shared sign-in bucket (429 `rate_limited`), answers a session rotated in between as 401 `session_expired`, and turns database errors into a logged 500 instead of 401 (sign-in too).
  - Sudo still needs only the password on a fully verified session. GitLab CE's admin mode also asks a 2FA user for the OTP; BiGit's policy (SECURITY.md §2) has not required that, and adding it (TOTP and passkey ceremonies in every sudo form) is a separate policy change, not part of this fix. A pending (password-only) session is refused with `second_factor_required`.
  - Web: the shared `sudo()` helper reports a failure as its own step ("Password confirmation failed: The password is incorrect.") and a failure after a successful confirmation as "Your password was confirmed, but the change failed: …"; per-code messages live in `describeFailure`. The confirmation field is preceded by a hidden, unnamed `autocomplete="username"` input with the signed-in username, so password managers fill this account's password even in forms with other username-like fields (the invite form's Username and Email). Forms ignore a second submit in the same frame, confirmations are serialized, and a 403 `sudo_required` makes the field reappear instead of trusting the remembered window.
- **Consequences:** after deploy, the request log line for the failing request names the cause (`problem=wrong_password`, `account_locked`, `session_expired`, `rate_limited`, …) and a `request refused` line gives the user id. No migration.

## 2026-12-15 - Admin user management: access levels, Ghost User deletion, last administrator

- **Context:** the product owner asked to change user roles in the admin area "like GitLab", and for `/-/admin/users` to open on user management rather than on the invitation form. The admin area could list users and block, unblock, reset 2FA and impersonate them; `PATCH /admin/users` was in the catalog but not built, and there was no way to delete a user. GitLab CE (`Admin::UsersController`, `app/views/admin/users`, `lib/api/users.rb`, `Users::DestroyService`, `Users::MigrateRecordsToGhostUserService`) was the reference.
- **Decision:**
  - **Role model:** the instance access level is Regular or Administrator (`users.is_admin`). GitLab's Auditor (EE) and External levels are not built; projects limit and can-create-group are left out because the model has no such columns. There is no deactivated state, so GitLab's deactivate/activate is not offered.
  - **Safety rules**, enforced by the server in the same transaction as the write and explained (not hidden) in the form: no self-demotion, self-block or self-deletion; the last active administrator can't be demoted, blocked or deleted, and every such write first locks the active administrator rows in id order, so two administrators acting on each other at once cannot both succeed; bot accounts (deploy key and token bots, `bigit-bot`, the ghost) are not edited, promoted or deleted here. Demotion ends the user's sudo window and the impersonations they started; promotion ends read-only impersonations of that user.
  - **Email set by an administrator** counts as confirmed (GitLab's skip-confirmation). Because a takeover is the usual reason to change it, every session of the user ends, pending reset, email-change and invitation links are spent, and both addresses are notified (the old one sealed in the job, as for a self-service change).
  - **Username changes** rename the personal namespace. User namespaces have no redirects (redirect routes cover groups and projects), and a personal namespace with projects is refused (projects are created in groups only). `ghost` and `new` (the `/-/admin/users/new` route) become reserved names.
  - **Deletion follows GitLab:** contributions (issues, merge requests, comments, snippets, reactions, releases, uploads, activity events, CI history) move to a Ghost User created by the migration; credentials, sessions, memberships, settings and to-dos go; things that would act as the user (trigger tokens, queued pipeline requests, schedules, job tokens) stop. A user who is the only active Owner of a group, directly or through an ancestor, is refused until another Owner is added or the group is transferred; the user page lists those groups because problem+json bodies are generic. The whole deletion is one transaction: every touched column got an index, so it reads only the user's rows and needs no background job. Pending (invited) users are deleted the same way, and `POST /admin/users/:id/resend_invite` re-sends an invitation with a new hashed token.
  - **Audit log:** append-only and hash-chained rows are never rewritten. The `audit_events.actor_id` foreign key is dropped so the deleted user's id stays in the log; `user.deleted` records the username.
  - **UI:** `/-/admin/users` is the user list (tabs All, Active, Admins, 2FA enabled, 2FA disabled, Blocked, Pending, Bots; search; Last/Oldest created; Load more; per-row Edit and actions menu). Inviting moved to `/-/admin/users/new` ("New user" in the page header and in Create new). The user page and edit form use the username in the URL, as GitLab does. Tab counts are not shown (they would need an extra aggregate endpoint).
- **Consequences:** migration `20261215090000_admin_users.sql` (ghost row, guards, dropped audit foreign key, grants, indexes). `bigit_app` can now delete `users` and `namespaces` rows. Queued notification mails of a deleted user fail and end as dead jobs.
## 2026-12-15 - One searchable user picker; candidate sets and lookup privacy

- **Context:** the product owner asked that adding a member to a project or group, and assigning anything, show a visible list of users to choose from with search, instead of typing a username or a user ID. The member forms took a numeric user ID, the issue and merge request filters a typed username, the merge request filters a plain `<select>` of the first 100 members, bulk edit the same, and the assignee and reviewer editors loaded the first 100 members by user ID. `GET /users` refused an empty search, and the pipeline list ignored its `username` filter.
- **Decision:**
  - One component, `UserPicker` (`web/src/features/users/user-picker.tsx`; docs/FRONTEND.md, "User picker"), replaces every place a person is chosen: project and group members, issue and merge request assignees and reviewers (sidebars and new forms), the author/assignee/reviewer filters of project and group issue and merge request lists and boards, issue bulk edit, and a new "Trigger author" filter on the pipeline list (the client now sends `username`). It is a hand-built ARIA 1.2 combobox (no new dependency; no Radix popover is installed and cmdk's own input model does not fit a form field). Like the dropdown menus, its popup is not portalled.
  - **Candidates per context** (GitLab CE `Autocomplete::UsersFinder`, `lib/api/users.rb`, project users and `group.users_with_parents`):
    - Assignees, reviewers and the person filters: active human members of the project or group and of every ancestor group, with the highest role, from the new `GET /projects/:id/users` and `GET /groups/:id/users` (readers only, 404 otherwise). The current selection is listed first and the signed-in user next when they are a member; then everyone by username. Merge requests accept only Reporter+ assignees and reviewers, so Guests are shown disabled with the reason rather than hidden (the server would refuse them).
    - "Add member": every active human (`GET /users`, now with an empty search, keyset paging and `exclude_project_id`/`exclude_group_id`). Direct members of the target are excluded on the server: filtering a loaded member list in the browser breaks at scale (a page of 20 users can be all members, leaving an empty page, and the member list itself is paged). The exclusion requires read access to that project or group (404 otherwise), so it cannot reveal a hidden membership. Members who only inherit access stay listed, because giving them a direct role is valid. They are therefore not shown as disabled "already a member" rows; the field's hint says direct members are not listed.
    - Free-text usernames are gone from the filters: a person who is not a member can no longer be typed in (GitLab's tokens offer project users too). Existing `author_username` links still work and show the name as the selection.
  - **Lookup privacy:** `GET /users` still needs a signed-in user (or a `read_api` token), keeps the 1800 per hour limit, returns only `UserRef` (no e-mail, state or admin flag, `UserRef` unchanged) and never blocked, pending or bot accounts. An empty search lists the directory in pages of at most 20; that is no more than the prefix search already allowed one letter at a time, and matches GitLab, where every signed-in user can list users. The member-scoped lists have no extra rate limit, like `GET /projects/:id/members/all`.
  - **Ordering and paging:** both endpoints order by lowercased username in byte order (`ORDER BY ... USING ~<~`), which is the order of the existing `users_lookup_username` (`text_pattern_ops`) index, and page by that key (`cursor` = the last lowercased username, `X-Next-Cursor` and `Link`). No migration was needed.
- **Measured** (`EXPLAIN (ANALYZE, BUFFERS)`, generic plans, scratch database with 10000 users, 137761 memberships, a project with 1428 direct members under a group of 2000 and a subgroup of 1000):
  - `GET /users`, empty search: an index scan of `users_lookup_username` that stops after 21 rows, 0.14 ms on the first page and 0.11 ms at cursor `u08000` (the cursor is an index condition); excluding a project's 1428 members adds one hashed index-only scan of the membership key (0.5 ms).
  - `GET /users?search=`: a BitmapOr of the two prefix indexes, then a top-N sort (0.46 ms for 97 matches; 3.0 ms for 619 name matches with a group exclusion).
  - `GET /projects/:id/users`: the first version joined from `users` under a generic plan and ran 229 ms. The final query reads the memberships per source through the membership key in a materialized lateral join (at most eleven sources) and then joins the users: 21 ms for the 4000 people of that project, 9.7 ms for a search on a later page, 13.8 ms for the group. The cost grows with the number of members of the project and its ancestors, not with the instance.
- **Consequences:** `GET /users` without `search` now answers 200 (it answered 400). Pickers share query keys under `["users", "picker"]` and `["assignable"]`, invalidated together after membership changes. The deleted-user state does not exist yet; when it is added, the `state='active'` filter already leaves such users out.
## 2026-12-15 - Avatars wherever a person is shown, commit authors as accounts, animated avatars

- **Context:** the product owner asked for an avatar in every place that shows another user (member lists, commits, project access, …), and for animated GIF avatars to play. Avatars were shown in a few places only; commits had only Git names; several responses carried a user without `avatar_path`; uploads were flattened to PNG.
- **Decision:**
  - **One component.** `web/src/features/shared/avatar.tsx` (`UserAvatar`, `UserLink`, `UserHandle`, `AvatarStack`, `GitAuthor`) is the only way to show a person; `features/profile/avatar.tsx` re-exports it. Fallback: initials on one of eight tints chosen from the user ID (or the Git name for unmatched identities), all ≥ 7:1 in light and dark; a ghost for deleted users and a bot badge for `is_bot`. No third-party avatar host (Gravatar) is ever used. `UserLink` links only when given `href`: BiGit has no user profile page yet.
  - **Commit authors** (GitLab CE `Commit#author`: a user by confirmed email): `author_user`/`committer_user` (`UserRef` or null) on `Commit` (list, detail, blame, compare, wiki history) and `MergeRequestCommit`, resolved by one `user_emails` lookup per response (unique index on `email`), verified addresses of active accounts only. Anonymous viewers get null: they cannot see accounts or avatars (avatars need sign-in) and an email-to-account mapping should not be public. GitLab does show it to anyone who can see the commit; this is a deliberate, more private difference. Commits created through the API answer with nulls (the caller knows who they are).
  - **User shapes with avatars:** `Member` gains `name`, `avatar_path`, `is_bot`; `CiUser`, `SearchAuthor`, `AiUser`, `PackageUser` and `RegistryUser` gain `avatar_path` (in the same row query); `AuditEvent` gains `actor` (`UserRef`, one batch per page). No extra statements except the batches named here (members: still one query; MR commits and repository commits: one).
  - **Animated avatars** (`PATCH /user` `avatar_gif`, `bigit_core::avatar`, crate `gif` 0.13 — pure Rust, LZW by `weezl`): limits 2 MiB encoded (413), 512 × 512 canvas, 120 frames, 64 × 512² frame pixels, 60 s per loop, delays raised to 20 ms, frames inside the canvas, no trailing data, per-frame decoder memory limit, 8 s budget on a blocking thread. Frames are composited and re-encoded into a new GIF (exact palette when ≤ 256 colours, NeuQuant otherwise), with a PNG still of the first frame stored beside it (`user_avatars.gif`, migration `20261215110000_avatars.sql`; stored PNGs are untouched). A one-frame GIF is stored as PNG. The route's body limit is raised to 3 MiB for the base64 payload.
  - **Playing:** as in GitLab, animated avatars play — at 32 px and above (comments, the avatar menu, member rows, profile). At 24 px and below (dense list rows, stacks, inline "by" lines) and for `prefers-reduced-motion: reduce` the still (`/-/avatars/:id?still=1`, its own ETag) is shown through a `<picture>` source, with no script and no canvas.
  - **No resizing pipeline.** The server stores one image of at most 512 px; there are no size variants, so small avatars download the full image (cached privately for an hour, same origin). A variant pipeline is out of scope.
- **Not covered:** there is no tree "last commit" column, branch/tag last-committer column, activity feed or runner "registered by" in the UI, so nothing to change there. The admin user pages belong to the admin user management work; the AI usage table (`AiUsageRow`, aggregates by username) and session lists show no avatars yet.
- **Consequences:** commit lists cost one more statement per page; avatar fallbacks never make a request; anonymous viewers of public projects see initials only (avatars answer 401 to them, as before).

## 2026-12-15 - Limited group visibility through project and subgroup membership

- **Context:** production bug: a direct member of the private project `ranking/fxexplorer` opened the project, but the private group `ranking` answered 404 (also the breadcrumb link from the project). Group reads required a Guest+ role on the group (`effective_level`), and a project membership never counts for its group. GitLab CE grants `read_group` when the user `has_projects` (`app/policies/group_policy.rb`, `GroupProjectsFinder` with `include_subgroups`), and `read_group` brings `read_group_member`, `read_label`, `read_milestone` and `read_issue_board`. The product owner decided "match GitLab", including the group's members list.
- **Decision:**
  - A distinct notion, not a role: `bigit_core::policy::GroupView::{Hidden, Limited, Member}`. `Limited` = no role on the group and a direct, unexpired membership on a project (not pending deletion; archived counts) or on a group whose full path lies strictly below the group's (`member_paths(viewer)` in migration `20261215130000_group_visibility.sql`, plus a full-path prefix test, the same ancestry test as group transfer and delete). Bot users get nothing. The effective level stays 0, so every role check (`authorize`, `readable`, `effective_level`, `group_grants`, notification and realtime rules) is unchanged.
  - `ns::Group` and the `Group` payload gain `limited` (computed in the same statement as the group lookup; `GET /groups/:id/subgroups` derives the visible children from the viewer's membership paths). Only reads whose data is already filtered per project for the viewer accept limited viewers: the group itself, projects, subgroups, members, picker users, issues and merge requests (and their statistics), labels, milestones (progress counts per viewer), boards and their lists, and the `group_id` search scope. Everything else stays 404 (settings, transfer, delete, restore, members management, creating subgroups or projects, CI/CD variables, runners, webhooks, signing keys, `exclude_group_id`); label, milestone and board changes answer 403 like for a Guest. The table is in API.md "Limited group visibility".
  - A member of a subgroup also sees the parents limited (also when the subgroup holds no project), so breadcrumbs from a subgroup work; GitLab reaches the same result through the subgroup's projects.
  - Dashboard "Your groups" (`GET /groups`) listed groups with a role only, as GitLab; replaced on 2026-12-17 (see "The Groups page lists groups reached through a project").
- **Deliberately stricter than GitLab:** realtime `group:` topics are not delivered to limited viewers (a group-wide change signal would reveal activity in hidden projects; pages still load fresh data); group changes answer 404 rather than 403; internal projects do not make their (internal) groups visible to every signed-in user, as recorded in "A group's projects and subgroups on the group overview" (groups have no reader visibility yet).
- **Measured** (`EXPLAIN (ANALYZE, BUFFERS)`, steady-state plans after six executions, scratch database with 4012 groups nested up to 10 levels, 100250 projects, a viewer with 301 project and 20 group memberships):
  - The membership test itself (`member_paths` + prefix) is two `member_lookup` index-only range scans plus primary-key lookups: 9 buffers when the first membership matches, 1019 buffers (0.4 ms) when none does. No new index is needed.
  - The group lookup (`ns::group`) runs 2.7-3.5 ms in its generic plan (the existing `id OR full_path OR namespace` filter hashes the groups; that shape is unchanged and was 3.0 ms before).
  - `GET /groups/:id/subgroups` for a parent with 2001 children: 7.6 ms, 1280 buffers (the inside set comes from the 321 membership paths, not a test per child).
  - Found on the way: `effective_level` (PL/pgSQL) switched to a generic plan that scanned `groups` once per membership of the viewer: 86 ms and 14775 buffers per call for this viewer. Migration `20261215130000_group_visibility.sql` replaces it with the same logic, grants materialized and memberships joined laterally: 0.5-0.8 ms, 55 buffers. Every policy check benefits.
- **Consequences:** `GET /groups/:id` changes from 404 to 200 for project-only members; integrations that used a 404 there to detect membership must use `access_level`/`limited`.

## 2026-12-15 - Audit lock order; app-role grants; fallback polling while live updates are down

- **Context:** the full browser suite failed six tests and hit random 500s at its start. (1) Postgres deadlocks: a sign-in locked the user's row (`FOR UPDATE`) and then waited for the audit chain's advisory lock (`audit_guard`, `pg_advisory_xact_lock(221917082)`), while a concurrent audited action of the same user held that lock and waited for the row (its `actor_id` key check needs `KEY SHARE`). (2) Every group path change (rename or transfer) failed in production with "permission denied for table redirect_routes": the app role could not delete the aliases a path change takes back. (3) The event stream refused tabs over the 10-streams-per-user cap (55 refusals in the run, eight workers sharing two accounts); the client then backs off up to 60 s, and the views that wait for something to finish (AI tasks, webhook deliveries) no longer polled, so they sat on "Generating…" or "Pending". A task view also subscribed to its job's topic only after loading the task, and missed changes in between.
- **Decision:**
  - **Lock order rule:** a transaction that writes an audit event and locks or updates a `users` or `sessions` row takes the audit lock first (`bigit_db::audit_chain::lock`, the same advisory lock the trigger takes again for free). Applied to every such transaction: sign-in and sudo (`login`), failed sign-ins, password reset request, reset and change, invitation acceptance, TOTP setup, confirmation, disabling and recovery codes, passkeys (add, remove, sign-in), session revocation, impersonation, profile and email changes, and admin block/unblock/2FA reset. The hash chain is unchanged (still one serialized insert order). Transactions that lock other rows first (projects, groups, invitations of groups) and audit last are not changed: taking the lock first there would invert their order against other project transactions. The deploy-key and repository-token removals block their bot account after locking the project; no identity transaction locks a bot's row (all of them require a human account). `identity::tests` runs parallel sign-ins and audited revocations for one user (deadlocked before).
  - Migration `20261215140000_redirect_grants.sql` grants `DELETE ON redirect_routes`. A static scan of every `INSERT`/`UPDATE`/`DELETE` table in the Rust code against `bigit_app`'s privileges found no other gap (`audit_events` is insert-only by column grant on purpose; pruning runs as the owner). `namespaces::tests::lifecycle_runs_as_the_application_role` runs group rename (and back), transfer, delete, restore and project rename, transfer, archive, delete and restore as `bigit_app`.
  - The web client refuses redirects (`redirect: "error"`), so an old group or project path showed Not found although the API answers it with 308 to the current location. Only the path lookup (`resolve` in `features/namespaces/resources.tsx`) follows that redirect, and only when it ends on this origin's `/api/v1/`; the page then replaces its URL with the canonical one, as GitLab does with its redirect routes.
  - An AI task's running log (`useTaskLog`) is read every 2 s while the stream does not carry its job topic, and catches up once it does.
  - The per-user cap stays at 10. Views that wait for a state to settle poll every 5 s only while the tab's stream does not deliver their topic (`useLiveFallback`: AI tasks, webhook deliveries, imports, mirrors, registry scans); subscriptions whose topics come from loaded data catch up with one refetch once the stream carries them (`useLiveUpdates(…, { catchUp: true })`); an area event during a running fetch refetches again after it. A stream down for 10 s shows a small fixed "Live updates are paused" status.
- **Consequences:** a new audited transaction that touches a user or session row must call `audit_chain::lock` first. One user with more than about five tabs navigating at once (make-before-break needs two streams per tab) can still be refused live updates; those tabs fall back as above.

## 2026-12-15 - GitLab CI files run unchanged: top-level defaults, `only`/`except` beyond refs, `inherit`
- **Context:** the product owner wants a project's `.gitlab-ci.yml` to work in BiGit as it is, beside `.bigit-ci.yml`. The file name was already read as a fallback (CI_SPEC §1), but three forms that most GitLab files use made lint fail: a top-level `image`, `services`, `cache`, `before_script` or `after_script`; `only`/`except` with `variables` or `changes`; and `inherit`. The pipeline editor and the "no pipelines" hint also looked only at the configured path.
- **Decision:**
  - A top-level `image`, `services`, `cache`, `before_script` or `after_script` sets the same key of `default`; setting it in both places is an error, as in GitLab. A hash with a `script` is still a job of that name.
  - `only` and `except` accept `variables` (expressions) and `changes` (paths) with GitLab's policy semantics: `only` needs every given kind to match, `except` excludes the job when any matches, and `changes` is satisfied when there is no change information. `kubernetes` stays an error.
  - `inherit: {default, variables}` is supported (`true`, `false` or a list of names).
  - The web app finds the configuration as the server does: the configured path, then `.gitlab-ci.yml`.
- **Consequences:** keywords BiGit cannot honor stay lint errors rather than being ignored (`trigger`, `release`, `pages`, `secrets`, `id_tokens`, `include:remote|template|component`, `!reference`, CI inputs), because a job that silently does less than it says is worse than a clear error. `RefPolicy` gained `variables` and `changes`; `Job` gained `inherit_variables`.

## 2026-12-16 - File integrity: `SHA256SUMS` for any revision
- **Context:** the product owner wants cryptographic checksums or file integrity verification for the source code of every repository. Git identifies content by SHA-1 object IDs, which standard checksum tools cannot check against files on disk. GitLab has no equivalent.
- **Decision:** `GET /projects/:id/repository/checksums?sha=` (same access as source archives) returns a `sha256sum -c` manifest of every regular file of the revision, offered as **SHA256SUMS** beside the zip and tar.gz downloads. It is computed on request, and each file's Git object ID is recomputed from the same bytes; a mismatch answers 422 and is logged. `RepositoryFile` gained `sha256`, shown on the file page (files up to the 1 MiB preview limit).
- **Consequences:** nothing is stored, so existing repositories are covered without a migration. A run reads the whole revision: at most 2 run at once (then 429), each limited to 120 seconds (then 413). Per-file checksums were chosen over a checksum of the archive, whose compressed bytes can change with the Git version. Checksums cover the content stored in Git (LFS pointers, no line-ending conversion), skip symbolic links and submodules, and are not signed.

## 2026-12-16 - Security review of c67e01f: files withheld from AI agents, redaction, import origin, registry orphans
- **Context:** an external static review found no critical or high issue and five smaller ones. All five were confirmed in the code.
- **Decision:**
  - F-01, F-02: the runner's `prepare` helper removes sensitive files and agent instruction and settings files from the sandbox checkout (`bigit_core::ai::withheld_path`) and marks them `skip-worktree`. The CLIs also start with project settings, project MCP servers and project documents off.
  - F-03: the prompt redactor covers `bgtt_` tokens and `password=`-style assignments. Bare values are redacted only directly after `=`; variable references and calls stay, so that code under review remains readable.
  - F-04: an imported GitLab repository must have the same origin (scheme, host and port) as its API.
  - F-05: registry garbage collection deletes blob files without a row after the 24-hour grace period.
- **Consequences:** agents do not see a repository's own `CLAUDE.md` or `AGENTS.md` guidance and cannot edit those files. A GitLab instance that serves clones on another port than its API can be imported only by URL. Runner hosts with an agent executor need a new `bigit-runner` helper image and agent image for F-01 and F-02.

## 2026-12-17 - To-dos: own actions, manual to-dos, restore, pipeline and merge failures
- **Context:** the To-Do List stayed empty on the production instance. Every assignee there had assigned themselves, and BiGit skipped to-dos for a user's own actions. Manual to-dos, restoring, and pipeline and merge failures were missing (NOT-2 entry of "Remaining gaps").
- **Decision:** follow GitLab. Assigning, mentioning or requesting a review from yourself creates a to-do (emails about your own changes are still never sent). Issues and merge requests get "Add a to-do item". Done to-dos can be restored. `build_failed` and `unmergeable` are created for the merge request's author and the user who set the automatic merge. This replaces the earlier decision not to add an undo.
- **Consequences:** migration `20261217090000_self_assigned_todos.sql` also adds the missing to-do for open items people opened and assigned to themselves. `approval_required` is still never created, because approval rules do not name people. Filtering and sorting the list as GitLab does is not built.

## 2026-12-17 - The Groups page lists groups reached through a project
- **Context:** people who are members of projects only opened `/groups` and saw nothing, although they can open those groups (limited visibility). The product owner asked for them to be listed.
- **Decision:** `GET /groups` returns the groups with a role plus every other group above one of the viewer's direct memberships, with `access_level: 0` and `limited: true`. This differs from GitLab's dashboard on purpose. No new information is visible: each listed group was already readable by ID and path.
- **Consequences:** clients that treated every entry of `GET /groups` as a membership must check `access_level`. The web pickers (new project, import, transfer, notification levels) already filter by role.

## 2026-12-17 - Personal to-dos, snooze, filters and bulk actions on the To-Do List
- **Context:** the product owner wants to assign themselves to-dos from the To-Do List and manage them there. GitLab's to-dos always point at an issue or merge request; they asked for free-form personal to-dos, plus filters and sort, bulk selection, snooze, and editing and deleting their own to-dos.
- **Decision:**
  - Personal to-dos live in `todos` (`target_type` and `action` `personal`) so one list, count, snooze and bulk action cover every kind. They have a title, plain-text notes, a due date and an optional linked project the author can read. Only their author sees them; only they can be edited or deleted.
  - The link is `linked_project_id ON DELETE SET NULL`, so deleting a project keeps people's own notes. The project is shown only while the author can still read it.
  - Snooze follows GitLab (a Snoozed tab, presets for an hour, tomorrow 8:00 and next Monday 8:00, or a date). Snoozed to-dos are left out of the pending list, the count and "Mark all as done".
  - Filters follow GitLab's (project, author, action, type). Sort is by creation, newest or oldest first: keyset paging stays on the primary key.
- **Consequences:** `Todo.project` and `Todo.target` became nullable. Sorting by update time or label priority is not offered. The pending count does not change at the moment a snooze ends; it is refreshed with the next count request (at most 30 seconds in the web app). This supersedes "Filtering and sorting the list as GitLab does is not built" in the entry above.

## 2026-12-18 - Account mails have a text and an HTML part
- **Context:** Proton Mail deferred both password reset mails ever sent in production (`421 4.6.0 Message deferred for policy reasons`) while it accepted other BiGit mail for the same mailbox minutes later. SPF, DKIM, DMARC and PTR were correct. The reset mail was two bare sentences and a token link, without a `Content-Type`. The bare format was suspected. A reset in the new format, sent at 09:31 UTC after the release, was deferred with the same reply, so **the format was not the cause**. The actual rule is unknown.
- **Decision:** account mails (`Mailer::send`) are `multipart/alternative` with declared UTF-8 text and HTML parts, `Auto-Submitted` and `X-Auto-Response-Suppress`. The HTML is generated from the same text and shows the full link address; it has no images or remote content. The reset mail uses wording like GitLab's "Reset password instructions". Notification and pipeline mails stay plain text.
- **Consequences:** this does not fix delivery of reset mails to that Proton mailbox; it stays open. The relay keeps retrying for 2 days, but a reset link is valid for 30 minutes, so a late mail carries an expired link and the user must request a new one.

## 2026-12-18 - Telegram notifications
- **Context:** the product owner wants users to connect a Telegram account and choose which events they hear about (NOT-3). GitLab's Telegram integration posts a project's events to one chat; this is personal instead.
- **Decision:**
  - One bot per instance, set up by an administrator under Admin > Settings > Telegram. The worker receives messages with long polling (`getUpdates`), so BiGit exposes no new public endpoint and works behind an address allowlist. The bot must not be used by anything else.
  - Users connect through a one-time `t.me` link. One chat belongs to one BiGit account.
  - Pushes, pipelines and jobs come from database triggers, so every code path counts. They go to the user who caused them, or with scope `projects` to all members who can read them. AI pipelines send nothing. A pipeline is announced as started once, also when jobs are retried.
  - Issue and merge request messages go to the recipients of the email, after the same checks. Security emails are copied.
  - Started, succeeded and canceled jobs are off by default, because a pipeline can have many jobs.
- **Consequences:** titles and names pass through Telegram's servers; comment text does not. `bigit_app` may now delete `jobs` rows (finished Telegram jobs are pruned after 7 days). If Telegram is down for longer than five attempts of a message, that message is lost. Replacing the bot with a different one requires everybody to connect again.

## 2026-12-18 - One HTML template for every email
- **Context:** the product owner asked for styled emails with the application logo that do not look suspicious.
- **Decision:** `bigit_mail::template` renders account, security, issue, merge request and pipeline emails: logo, one card, one button, and a footer that says why the mail was sent. Account mails greet the recipient by name, and the address behind a button with a one-time link is also written out. The logo is embedded in the message (`cid:`), so nothing is loaded from the network and no request tells the sender that a mail was opened. Links go straight to the instance. Every mail keeps a complete plain-text part, and the styling also works in dark mode. `cargo run -p bigit-mail --features capture --example preview -- <directory>` writes samples.
- **Consequences:** a mail grows by about 10 KB. This replaces "Emails are plain text" (2026-12-13), "plain BiGit text in mail" (2026-12-15) and the minimal HTML of the entry about account mails above. It is not expected to change how Proton Mail treats password resets.

## 2026-12-18 - The project home page follows GitLab's layout
- **Context:** the product owner asked for GitLab's repository page: a file table with the last commit of every entry, and a "Project information" column.
- **Decision:** `GET /projects/:id/repository/tree/commits` returns the last commit of each entry, at most 25 at a time, found like Gitaly does (one path-limited walk per entry, four at a time). The page loads the list first and the commits after it. `GET /projects/:id/repository/summary` returns counts, size, key files and the creation date. The repository tabs stay on the other repository pages; the home page links to them from the information column. Members and Settings are in the sidebar.
- **Consequences:** there is no Star, Fork, CITATION, Auto DevOps or Kubernetes entry, because those features do not exist here. File modes are no longer shown in the list.

## 2026-12-18 - Renamed to BGit, at bgit.nshub.net
- **Context:** the product owner renamed the product from BiGit to BGit and moved it from `bigit.nshub.net` to `bgit.nshub.net`. Earlier entries in this file keep the old name.
- **Decision:**
  - The new name is used everywhere people read it: the app, emails, the Telegram bot, the API description and the documentation.
  - Internal identifiers keep `bigit`: crates and binaries, `BIGIT__*` settings, database, roles, volumes and the Compose project, cookies, token prefixes, `.bigit-ci.yml`, `X-BiGit-*` headers and client user agents, the source repository, `/opt/bigit`, and the registry host `bigit-docker.nshub.net`. Renaming them would break integrations, users' repositories and image references, or risk data.
  - `bigit.nshub.net` stays. Browsers are redirected (308) to the same page. Git, `/api/*`, the health check and registry logins are still served there, because such clients drop their credentials when redirected to another host.
  - Mail is sent from `noreply@bgit.nshub.net` with its own SPF, DKIM (selector `bgit1`, same key) and DMARC records. The relay still introduces itself as `bigit.nshub.net` until the server's reverse DNS is changed, because the two must match.
- **Consequences:** sessions belong to a host name, so everybody signs in again. Passkeys would have to be registered again; none existed. SSH asks to confirm the host key for the new name once.

## 2026-12-18 - MCP server for AI clients
- **Context:** the product owner wants to use Claude and Codex with BGit, with tokens whose access is limited to their creator's, selectable permissions and a mandatory IP allowlist (INT-1).
- **Decision:**
  - The server is part of `bigit-server` at `POST /api/v1/mcp`: Streamable HTTP without sessions or server-sent events, because every tool answers at once.
  - A tool is a row in `mcp::tools` that names one REST operation. The call runs through the API router in the same process with an internal "acting user" marker that requests from outside cannot set. Authorization, validation, rate limits and audit are therefore the API's own, and a test checks every tool against the OpenAPI document.
  - Tokens are separate from personal access tokens, so that neither kind works in place of the other.
  - Not offered as tools: members, settings, variables, keys, tokens, deletion of projects or groups, and administration.
  - OAuth is not supported; clients send the token as a bearer header.
- **Consequences:** clients that only support OAuth, such as connectors of the Claude web app, cannot connect. Text that other people wrote reaches the model, so a token should have only the permissions its task needs.

## 2026-12-18 - HTTP/3 is off
- **Context:** Kaspersky warned that it could not check `bgit.nshub.net`. The site offered HTTP/3, which such products cannot inspect.
- **Decision:** Caddy serves HTTP/1.1 and HTTP/2 only, UDP 443 is no longer published, and `Alt-Svc: clear` makes browsers forget the earlier offer.
- **Consequences:** no measurable loss for an instance with few, nearby users.

## 2026-12-19 - Project and group avatars, and a new default tile
- **Context:** the product owner asked for an image per project and group, and for a better default than the pale letter tile (ROADMAP S20).
- **Decision:**
  - **Storage and upload** follow user avatars: `project_avatars` and `group_avatars` hold the server's re-encoded PNG (and GIF when animated); `avatar_path` on `projects` and `groups` carries the content version. The same codec, limits and response headers are used (SECURITY.md, "Avatars").
  - **Own endpoints**, not fields of `PATCH /projects/:id`: `PUT` and `DELETE …/avatar`. The 3 MiB body limit and the upload rate limit (60 per hour per user) then apply to these routes only. GitLab sends the file with the project update as multipart; BGit's API is JSON, so the image is base64 as in `PATCH /user`.
  - **Roles** as in GitLab (`admin_project`, `admin_group`): Maintainer for a project, Owner for a group. An archived project refuses the change (409).
  - **Visibility differs from user avatars.** A user avatar is visible to every signed-in user; a project or group avatar only to those who may see the project or group (limited group viewers included). Everyone else gets 404, so the image cannot reveal that a private project exists or what it looks like. Each request costs the permission query plus the image query.
  - **Default tile:** initials (up to two) in white on a gradient chosen from the id, as a rounded square. It replaces the single letter on pale indigo and the generic folder and book icons in lists.
- **Not covered:** project search results (`SearchProject` has no `avatar_path`), the project picker of new merge requests and the admin lists still show no avatar. Imports from GitLab do not copy the avatar. Topics, the other half of S20, are still open.
- **Consequences:** avatars are stored in Postgres (at most 2.5 MiB per project or group) and are part of the database backup.

## 2026-12-19 - MCP tokens without an expiry
- **Context:** the product owner wants MCP tokens that do not expire, so a long-lived AI client need not be reconfigured every year. Until now an expiry of at most 365 days was mandatory.
- **Decision:** `expires_at` is optional when a token is created (`mcp_tokens.expires_at` is nullable). Without it the token works until it is revoked. Everything else stays mandatory: the IP allowlist, the chosen permissions, sudo mode to create, change or revoke, the audit events and the creation email. A date, when given, is still at most 365 days ahead. An existing token's expiry cannot be changed.
- **Consequences:** a leaked token without an expiry stays usable from the allowed addresses until its owner revokes it; no expiry reminder is sent for it. Personal access tokens are unchanged.

## 2026-12-21 - Instance CI monitoring

Administrators need to see activity across projects without joining each one. Admin > CI/CD shows read-only pipeline and job summaries with project paths, refs, commit IDs and runner assignments in sudo mode. The lists include private projects and history from projects with CI turned off, exclude deleted projects, and follow the project CI lists in keeping AI tasks separate. The existing project policy controls detail links and access to logs and artifacts. The CI endpoints use `/admin/ci/` because `/admin/jobs` is reserved for background jobs.

The admin runner list counts all running assignments, including jobs finishing cancellation, separately from contact and pause state. Only an online, unpaused runner with no running assignments is labeled free. The visible admin views refresh every 10 seconds so project activity stays off shared runner event topics.

## 2026-12-22 - Each shell job has its own Docker login
- **Context:** shell jobs run as one user and share `HOME`, so they also shared `~/.docker/config.json`. When several image builds ran at the same time, the last `docker login` replaced the others' credentials. Job tokens are revoked when their job ends, so a slower build then pushed with a revoked token and failed with `401 Unauthorized` from `/-/registry/token`.
- **Decision:** the shell executor sets `DOCKER_CONFIG` to a directory of the job (mode 0700, removed with the job). It holds a copy of the runner user's `config.json`, so the current context and logins set up by the operator still apply, and links to the rest of `~/.docker` (contexts, buildx builders, CLI plugins). A `DOCKER_CONFIG` variable of the job or project still wins. Revoking job tokens at the end of the job stays as it is.
- **Consequences:** a job must log in itself; a login no longer carries over from an earlier job. Later jobs also no longer find a job token in the runner user's home.

## 2026-12-23 - AI chat commits to the default branch as the requester
- **Context:** the product owner wants a chat in each project, like the Claude Code or Codex CLI, whose changes are committed to the default branch and deployed without a further step (AI-7). Until now AI changes were always draft merge requests, and the bot can write only `ai/` branches. The owner chose: manual jobs are listed and started by a person; a failed pipeline is repaired up to three times; a Claude subscription as the provider credential; package registries and the repository's `CLAUDE.md`/`AGENTS.md` available to the agent.
- **Decision:**
  - The agent, its token and the bot get no new rights. The agent pushes to `ai/chat-<id>`; the server squashes that onto the current default branch with the requester as author and committer, through the policy of their own web edits, and the ordinary push handling starts the pipeline as them. Rights are checked at send, at dispatch and, bindingly, at the commit. A protected branch that requires approvals refuses chat commits.
  - BGit does not guess how a project deploys: automatic jobs run, manual jobs appear in the chat with a Run button that uses the existing job endpoint.
  - Repairs follow a failed pipeline and also a failed manual job, because GitLab's rules let manual jobs fail without failing the pipeline. A job named like a rollback never starts one.
  - Only `chat` gets the repository's instruction files and the package registries. The other kinds can be started on text that strangers wrote and stay closed.
  - The `chat` kind is added to projects that had AI turned off; projects already using AI keep their list until a Maintainer allows it.
- **Consequences:** changes reach production unreviewed, and text the agent reads can influence them (AI_AGENTS.md §6.5 lists the limits an owner can set). Chats are visible to Reporters and above, like AI tasks. The agent image grows by the language toolchains. Agent runners need a new `bigit-runner`, helper image and agent image. Renaming and deleting chats is not built.

## 2026-12-23 - AI chat: files, model and effort, usage meters; Claude Code only
- **Context:** the product owner asked for a chat that feels like Claude Code: attach and paste files and images, choose the model and effort, see how much context and how much of the 5-hour and weekly limits is used, and no Codex among the options.
- **Decision:**
  - Files are ordinary project uploads, so their checks (size, type sniffing, access) apply; the runner fetches them with the job token instead of receiving them in the payload.
  - Models are Claude Code's aliases, not fixed versions, so a new CLI release brings new models without a BGit release. The answer shows the exact model.
  - The plan limits are read from the provider's response headers in the credential gateway, not from the CLI's output: the sandbox could make that up, and the CLI does not document it for headless runs.
  - Each message still starts a new Claude Code session with the conversation in its prompt. The context meter therefore shows what the last answer used; it does not grow without end like a terminal session.
  - `claude` is the only backend by default and in the settings pages; stored settings were changed by the migration. The Codex code stays in place, unused.
- **Consequences:** everyone who can write in a chat sees the usage of the operator's Claude plan. The first real run showed that the runner missed the push marker of its own helper, so a change was pushed to its `ai/` branch and never committed. The marker is now found anywhere in a line, and a push step that reports nothing fails the task instead of counting as "no change".

## 2026-12-24 - MCP: CI/CD variables; Claude Code set up in user scope
- **Context:** the product owner wants AI clients to see and change CI/CD variables, and one setup that works in every project. The first version of the MCP server left variables out ("MCP server for AI clients").
- **Decision:**
  - Tools list, create, change and delete the variables of projects and groups. They have permissions of their own (`variables:read`, `variables:write`), not those for pipelines, so existing tokens gain nothing until their owner adds them.
  - Values stay write-only. A client sees keys and settings, as the web page does. Returning values would let text that somebody else wrote make a client leak every secret of a project.
  - Instance variables are not offered: they need administrator sudo mode, which an MCP token never has.
  - The settings page and the guide show `claude mcp add --scope user`, because Claude Code's default scope covers only the folder in which the command runs.
- **Consequences:** a client with `variables:write` can break a deployment, or replace a value that nobody can restore. A value given to a client reaches its AI provider; the guide suggests a placeholder for important secrets.

## 2026-12-26 - AI chat: site preview through a proxy, page notes, deploy switch
- **Context:** the product owner wants to open a project's production site inside the AI chat, use it, point at elements and areas for the AI to change, and choose whether a change is only committed or also deployed. Production sites forbid framing, and a browser never lets one origin see into another.
- **Decision:**
  - A preview proxy in the server, on one host per project below a separate wildcard name, chosen over a script that every site would have to include and over screenshots only. Sites need no change. The proxy is a listener of its own, so the API's origin never serves a site's content.
  - The notes are written in BGit's page, not in the site's, and page content reaches the agent only as fenced data. The agent does not visit the site.
  - "Commit only" also holds deploy jobs that would start by themselves; otherwise it would deploy in projects with automatic deployment. "Commit and deploy" lets the server start deploy jobs as the member. This changes the decision of 2026-12-23 that only a person starts them: the person now decides when they send the message. BGit still does not guess: jobs count as deployments by their environment or by name.
  - The default is "Commit only". Chats now hold environment jobs that used to run after every chat commit.
  - A waiting message is kept by the open page, not by the server: a message that starts by itself hours later, on a changed branch, would surprise people.
  - Deleting a chat empties its tasks instead of removing them, so nobody can reset a quota by deleting chats.
- **Consequences:** the operator needs a wildcard DNS record, and the host-specific `Caddyfile.private` has to get the new block. What people type into a preview passes through the server. A preview host is same-site with BGit, so `SameSite` cookies do not protect BGit against a hostile site shown there; the CSRF token, the `Origin` check and `frame-ancestors` do. The site sees the server's address instead of the visitor's.

## 2026-12-27 - Project and group access for MCP tokens
- **Context.** The owner wants to limit each AI client to specific projects and groups while retaining all access by default. The fine-grained personal access token flow in GitLab separates resource choices from permissions.
- **Decision.** Use independent project and group ID lists. Null includes future resources, and an empty list grants none. A selected group never overrides the project selection or selects a subgroup. Current role checks still apply. Older updates without a selection preserve the saved limits.
- **Consequences.** A rename keeps the selection. MCP lists and searches respect it before pagination. Group variables are still inherited by projects, so a permitted change to a group variable can affect projects outside the selection.

## 2026-12-29 - Raw HTML and remote images in Markdown
- **Context:** READMEs of common frameworks start with centred logos and badges as raw HTML, and BGit showed the tags as text. Relative links and images in repository files led nowhere. This replaces two points of "Markdown rendering and upload storage" (2026-12-13): raw HTML always escaped, remote images always links.
- **Decision:**
  - Raw tags are read and written again before the sanitizer runs, instead of only passing them to ammonia. A document can then not write the markup BGit gives a meaning (suggestions, task boxes, reference links), and formatting never spans blocks: an HTML parser repeats unclosed `<b>` tags in every following block, so a small document could grow without bound.
  - Names that are no HTML elements (`Vec<String>`, `<remote>`) stay visible. GitLab drops them.
  - Remote images load through a proxy on this origin, like GitLab's asset proxy, so the CSP keeps `img-src 'self'` and other sites do not see readers. The proxy needs no signed addresses, because it already needs a signed-in user, returns only images, and reaches only public hosts.
  - SVG is served for `<img>` with a `sandbox` CSP. Uploads keep their rule: an SVG attachment is a link.
- **Consequences:** the server makes outbound requests for images in documents. A site can learn that somebody on this instance read a page. Images of hosts that need a login show their alternative text.

## 2026-12-29 - Members page: inherited members
- **Context:** the project list shows the avatars of everyone with access, but the Members page listed direct members only, so people from the group seemed to be missing.
- **Decision:** a second list, "Inherited members", names each person's group and role. It is separate from the direct list because those roles are changed in the group.

## 2026-12-29 - Personal projects and user profiles
- **Context:** the product owner wants GitLab's Personal tab, projects outside groups, and a profile page where people see each other's activity. Personal namespaces existed but could not hold projects, and @mentions linked to a page that did not exist.
- **Decision:**
  - A personal project is an ordinary project in the `user` namespace. Its owner's access is a normal project membership, so no permission query changed. That membership is protected: the members API never changes it.
  - Profiles are computed for the viewer from the existing `events`, with no opt-in for private contributions as in GitLab. Hidden work is not counted at all, so the numbers differ per viewer and reveal nothing.
  - `/<username>` is the profile and `/users/<username>/<tab>` its pages, as in GitLab. The page asks for a group first, because groups and people share one namespace of paths.
  - The project list keeps an **All** tab as the default. GitLab has **Contributed** and **Starred** there. BGit shows contributed projects on the profile, and has no stars and no followers.
  - Commit titles in the feed are read from the repository when the page is shown. The number of further commits is not computed: it needs a history walk per push.
  - Deleting a user no longer fails when their namespace still holds deleted projects: those move to the ghost's namespace.
- **Consequences:** a username cannot be changed while the person has personal projects (as decided on 2026-12-15). Days are UTC days. Activity from before the events were recorded, and work imported from GitLab, does not appear.

## 2026-12-30 - Pipeline status on project lists
- **Context:** GitLab shows a status icon on every project row. The product owner wants it too, as a spinner while the pipeline runs.
- **Decision:**
  - Project lists return `last_pipeline` (`id`, `status`, `warnings`), read with one query per page. The rules are those of the pipeline badge: the newest pipeline of the default branch. GitLab shows the pipeline of the branch's head commit instead, which needs a repository read per project. The two differ only when the newest commit created no pipeline: BGit then keeps showing the previous one.
  - Each icon is a link to its pipeline, so a row is no longer one big link: the project's name is the link and covers the row, with the icon and the avatars above it.
  - The page follows `project:<id>:pipelines` of the listed projects. A stream takes 50 topics; with more projects, or without a stream, the list is read again every 5 seconds while a listed pipeline runs.
- **Consequences:** the statement budgets of the project lists grew by one (`/projects` 4, `/groups/:id/projects` 5).

## 2026-12-30 - Revealing CI/CD variable values
- **Context:** values were write-only since M4. The product owner wants to look them up in projects and groups after entering the account password, as GitLab's "Reveal values" does without a password.
- **Decision:**
  - A Maintainer reveals one value at a time with their current password in the same request. The 10-minute sudo window does not count: it may have been opened for something else, and a stolen session inside it would read every secret.
  - Attempts have a limit of their own (60 in 15 minutes instead of the sign-in limit of 10), so looking up a few values does not block signing in. Wrong passwords count towards the same soft lock.
  - Only browser sessions can do it. API and MCP tokens stay without access to values: text that somebody else wrote could make an AI client leak them ("MCP: CI/CD variables").
  - Group variables listed in a project are revealed at their group, so they need the Maintainer role there.
  - Instance variables stay write-only: the request was about projects and groups.
- **Consequences:** every Maintainer of a project or group can now read its variables, including those saved while the page said that they are never shown again. They could already print them from a job. The audit log names who revealed what.
