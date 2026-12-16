# BiGit — Container & Package Registry

## 1. Container registry (served at `https://bigit-docker.nshub.net`)

The registry runs inside `bigit-server` on its own listener (`BIGIT__REGISTRY__LISTEN`, port 5000), with its own router: OCI error JSON, streaming bodies, no API timeout or body limit. Caddy routes only `bigit-docker.nshub.net/v2/*` to it; `/v2` on the web host never reaches the registry (the API port answers 404). `crates/bigit-registry` is the protocol library (digests, names, manifests, tokens, cosign, Trivy reports, cleanup rules). See DECISIONS.md "Registry in the server process".

### Conformance
- Implements the **OCI Distribution Spec v1.1** and must pass the official `opencontainers/distribution-spec` conformance suite (pull, push, content discovery, content management), which runs in CI.
- `deploy/oci-conformance.sh` runs it (pinned at v1.1.1) against a running stack: it provisions a throw-away user, group, project and `write_registry` token, enables the four workflows and exits non-zero on any failure. Locally: `COMPOSE_FILE=deploy/docker-compose.dev.yml deploy/oci-conformance.sh` (the dev stack publishes the registry listener on `127.0.0.1:5000`).
- Also supports the Docker Registry HTTP API v2 media types: Docker manifest v2 schema 2 and the manifest list. Schema 1 is rejected.
- Endpoints:
  ```
  GET  /v2/                                   → 200 (auth) | 401 with WWW-Authenticate
  HEAD/GET /v2/<name>/blobs/<digest>
  POST /v2/<name>/blobs/uploads/[?digest=|?mount=&from=]
  PATCH/PUT/GET/DELETE /v2/<name>/blobs/uploads/<uuid>
  HEAD/GET/PUT/DELETE /v2/<name>/manifests/<reference>
  GET  /v2/<name>/tags/list?n=&last=
  GET  /v2/<name>/referrers/<digest>?artifactType=
  DELETE /v2/<name>/blobs/<digest>
  GET  /v2/_catalog   → disabled (404); use the BiGit API instead (permission-filtered)
  ```

### Naming
`<name>` = `<project full_path>` or `<project full_path>/<image-name>` (up to 3 extra path segments), lowercase. To resolve a name, the registry takes the longest prefix that matches a project and treats the rest as the image name.

### Authentication (Docker token flow)
1. The client calls `GET /v2/`. The registry answers `401` with `WWW-Authenticate: Bearer realm="https://bigit.nshub.net/-/registry/token",service="bigit-docker.nshub.net",scope="repository:team/api:pull,push"`.
2. The client calls the realm with Basic auth. The username can be anything, or `gitlab-ci-token` for a job token. The password is a PAT (`read_registry`/`write_registry`), a deploy token, or `CI_JOB_TOKEN`.
   Passwords are **not** accepted when the user has 2FA (TOTP or a passkey) turned on. In practice that is everyone, so users must use a PAT.
   - PATs need `read_registry` (pull), `write_registry` or `api` (push, and delete with the role). Deploy tokens act by their scopes alone, on their own project. Project tokens use their bot's role and scopes. `CI_JOB_TOKEN` (`read_registry`, `write_registry`) pulls (with read access) and pushes (Developer+ job user) only in its own project; it never deletes.
   - Failed attempts count against the strict per-IP bucket (10 / 15 min); issued tokens are limited to 1200 per principal and 15 minutes.
3. bigit-server checks the policy (Reporter+ = pull, or any signed-in user on an internal project; Developer+ = push; Maintainer+ = delete; no writes to archived projects or with the registry switched off). It grants the intersection of the requested and allowed actions and returns `{token, access_token, expires_in: 300, issued_at}`. Scopes it cannot grant are silently dropped, as Docker expects.
   - The token is a JWT, ES256, with `kid` = the RFC 7638 thumbprint of the key.
   - Claims: `iss` (web host), `aud` (registry host), `sub` (username), `iat`, `exp`, `nbf`, `jti`, `access: [{type, name, actions, bigit_project_id}]` and `bigit: {user_id, job_id?, scanner?}`. `bigit_project_id` pins each grant to the project the name resolved to at issue time.
4. The registry verifies the JWT in-process with the current key and, during rotation, the previous one (`BIGIT__REGISTRY__JWT_PREVIOUS_KEY_FILE`): `alg` must be `ES256`, `crit` is refused, `iss`/`aud` must match, the lifetime is at most one hour and at most 16 grants are read. `GET /internal/registry/jwks` publishes the keys for other consumers. Every request is checked against the grants; a repository the token does not grant answers `401` with the challenge for the needed scope, whether it exists or not.

### Storage
- Blobs are content-addressed at `/data/storage/registry/blobs/sha256/<aa>/<digest>` (the existing storage volume). Uploads go first to `/data/storage/registry/uploads/<32 hex>` and are appended chunk by chunk at the offset recorded in `registry_uploads`, so sessions survive restarts and resume. A session belongs to the user who started it (any other user gets `BLOB_UPLOAD_UNKNOWN`). A lease (`busy_until`, `lease_id`) keeps two requests from writing one session: its holder extends it every 2 minutes (10-minute lease) and stops reading the body 2 minutes before it would run out, and only the current holder can record a size or finish. The final `PUT` keeps its lease and first moves (seals) the upload file away from its key, so no later request can append to it; then it hashes the sealed file and renames that same file to the digest — the bytes verified are the bytes stored. Single-chunk uploads are hashed while streaming; chunked uploads are hashed once at `PUT ?digest=`. A mismatch deletes the session (`DIGEST_INVALID`). The verified file is renamed to its digest under the per-digest advisory lock, in the transaction that records the blob and its link. Manifest descriptors must state the exact size of the stored blob or child manifest they name (`MANIFEST_INVALID` otherwise).
- Limits: sha256 digests only; blobs up to `BIGIT__REGISTRY__MAX_BLOB_BYTES` (default 10 GiB, `413 SIZE_INVALID`); a per-project quota `BIGIT__REGISTRY__PROJECT_QUOTA_BYTES` (default 50 GiB, 0 = unlimited) on the distinct blobs linked to the project's repositories (the `storage_size` of the registry settings), checked under a per-project lock when an upload is finished or a blob is mounted (`403 DENIED`; a blob the project already links costs nothing); manifests up to 4 MiB with at most 1000 descriptors and 16 KiB of annotations; configs are summarized up to 1 MiB. Nothing larger than a manifest is held in memory.
- Manifests are stored as blobs too. Their metadata (tags, manifests, subject, and artifactType for referrers) is kept in Postgres. See DATA_MODEL.md.
- **Access isolation:** `registry_blob_links` is updated whenever a blob is uploaded or mounted into a repository. A blob GET on a repository without a link returns 404 even if the blob exists.
- **Garbage collection** (a server task: daily and on `POST /admin/registry/gc`; one process at a time through an advisory lock):
  1. Manifests: delete those not reachable from a tag (through index children and the referrers of reachable manifests) and not referenced in the last 24 h.
  2. Links: delete repository links no remaining manifest uses, untouched for 24 h.
  3. Blobs: delete unlinked, unreferenced blobs untouched for 24 h, each under its digest lock, together with the file.
  4. Upload sessions idle for 24 h and upload files no session owns.
  5. Blob files older than 24 h without a blob row, left by a push whose transaction failed after the file was in place; each is checked again under its digest lock.
  The registry stays online. Pushes touch `referenced_at` / `last_referenced_at` of everything they use in the transaction that records the manifest, and every GC delete re-checks those timestamps in its own `WHERE`, so a concurrent push wins (tested).

### Events
The registry is part of the server, so a manifest PUT records the manifest, its references and the tag, queues the scan and the signature check and writes a `pushed` activity event in one transaction. Deletes (tag, manifest, repository) write an audit entry and a `deleted` event. Denied pulls (`require_signed_images`) are audited as `registry.pull_denied`. Webhooks for registry events come with the webhooks milestone (M6).

### Vulnerability scanning (Trivy)
- A `trivy` container runs in **server mode** (`trivy server --listen 0.0.0.0:4954`) and keeps its DB in a volume, updated daily.
- The server runs the Trivy client (`trivy image --server $BIGIT__TRIVY__SERVER --format json --scanners vuln --offline-scan`, from the same pinned image) as a subprocess against `localhost:5000/<name>@<digest>` (its own registry listener). It authenticates with a pull-only registry token for that one repository (`bigit.scanner = true`, passed in `TRIVY_REGISTRY_TOKEN`, never on the command line). The report is parsed with caps (64 MiB, 10 000 findings kept, fields clipped, only `https` links) and stored as counts plus rows in `image_vulnerabilities`.
- Statuses: `pending`, `scanning`, `done`, `failed` (after three attempts with back-off), `unsupported` (artifacts that are not images). Signature artifacts (judged by content, as below) are not scanned; anything else with an image config is. Scans run on push for image manifests (each platform of an index separately). All tags pushed or pulled in the last 30 days are rescanned nightly; Developers can rescan a tag.
- The UI shows per-tag severity badges and a findings table (CVE, package, installed and fixed version, severity, link). The findings can be filtered, and a "Fix with AI" (CVE-fix MR) button is offered when AI is enabled.
- Optional project policy: "block pull when critical CVEs exist" (P2).

### Signing (cosign)
- Signatures are stored the OCI 1.1 way, as referrer artifacts (`artifactType: application/vnd.dev.cosign.artifact.sig.v1+json`), and BiGit also accepts the legacy tag scheme `sha256-<digest>.sig`. Attestations (`.att`) are stored but only listed.
- A server task (and the pull path, for a manifest not checked since its last signature push) verifies each signature against `trusted_signing_keys`: project keys, the keys of every ancestor group and instance keys. Keys are ECDSA P-256 or Ed25519 public keys (`cosign.pub`); verification uses the RustCrypto `p256`/`ed25519-dalek` crates (sigstore-rs is not used, see DECISIONS.md). A signature counts when its simple-signing payload names the manifest's digest and a trusted key verifies the `dev.cosignproject.cosign/signature` annotation. It records `verified`, and `key_id` when one matches. Adding a key re-checks unverified manifests; removing one revokes its verifications at once.
- The UI shows a badge for each tag: **Verified** (green, with the key name), **Signed – unknown key** (yellow), or **Unsigned** (gray).
- If a project sets `require_signed_images = true`, a manifest GET by tag or digest returns `403 DENIED` with the message "image is not signed by a trusted key" when no verified signature exists. Pulls of signature, attestation and SBOM artifacts are always allowed — recognized only by content a runtime cannot run: an image manifest whose every layer is a simple-signing, DSSE, in-toto, SPDX or CycloneDX document and whose config is empty, an image config (cosign's legacy layout) or a cosign/in-toto type. `artifactType` and the tag are never trusted (anyone who can push can set them); an index is never exempt (its children are judged one by one). Such artifacts may carry any tag: they cannot be run. A manifest fetched through the blob endpoint (`GET /v2/<name>/blobs/<manifest digest>`) is subject to the same policy and audit. The scanner's pulls are exempt, and so are pulls by the CI job token while its job is still running, so a pipeline can push an image and sign it before anything pulls it.
- Keyless (Fulcio/Rekor) verification is out of scope for v1. Only public keys are supported.

### UI
Container registry page: repository list, tags table (tag, digest short, size, platforms, pushed by and when, scan badge, signature badge), copyable `docker pull` command, tag delete (Maintainer+), cleanup policy form, and "how to log in and push" instructions. The instructions show the PAT flow and the CI example.

## 2. Package registries (served by bigit-server at `bigit.nshub.net`)

Storage: content-addressed per project and type, `packages/<type>/<project_id>/sha256/<aa>/<hex>` on the storage volume (no client input in paths). Uploads stream to `packages/uploads/<random>` with a size cap, are hashed while streaming (SHA-256; SHA-1 and SHA-512 for npm), checked, and moved into place in the transaction that records them. A server task deletes objects that lost their last reference (1 h grace) and uploads abandoned for a day.

Permissions: Reporter+ can read, Developer+ can publish (and yank crates), Maintainer+ can deprecate, unpublish and delete. Clients use tokens only (never passwords): a PAT with `read_package`/`write_package` (or `read_api`/`api`), a deploy or project token with those scopes, or `CI_JOB_TOKEN` (read and publish in its own project only; the package links to the pipeline). Accepted forms: `Authorization: Bearer`, a bare `Authorization` token (cargo), `Basic` with the token as password, and the `JOB-TOKEN`, `PRIVATE-TOKEN`, `DEPLOY-TOKEN` headers. No credential gives 401, a token without a package scope 403, and a project the caller cannot see 404, each in the client's own error format. Unknown tokens count against the strict per-address bucket; publishes against a per-user bucket (600 per hour). A project with `packages_enabled = false` answers 404.

Limits (environment): `BIGIT__PACKAGES__MAX_NPM_BYTES` (tarball, default 256 MiB), `BIGIT__PACKAGES__MAX_CARGO_BYTES` (default 128 MiB), `BIGIT__PACKAGES__MAX_GENERIC_BYTES` (default 5 GiB), `BIGIT__PACKAGES__PROJECT_QUOTA_BYTES` (default 50 GiB, 0 = unlimited). Archives are inspected as streams (never extracted): at most 1 GiB inflated and 100 000 entries; absolute paths, `..`, links and devices are refused. Versions are immutable: re-publishing an existing version is refused.

A package name belongs to one project per top-level namespace and type, because an npm scope and a cargo index span the namespace.

### npm
- Endpoints: instance level `https://bigit.nshub.net/api/v1/packages/npm/` resolves `@scope` to the top-level group or user namespace whose path equals the scope, then to the project holding the package; project level `/api/v1/projects/:id/packages/npm/` (scope must equal the project's top-level namespace).
- A first publish at the instance level goes to the token's own project (project, deploy and job tokens), else to the namespace's `packages` project, created on first use when the publisher is a group Maintainer.
- Supported: `GET /:package` (packument, abbreviated with `Accept: application/vnd.npm.install-v1+json`, ETag), `GET /:package/-/:file.tgz`, `PUT /:package` (publish: one version and one tarball; `dist.integrity`/`dist.shasum`, the declared length and the tarball's `package.json` must match), `dist-tags` (`GET`, `PUT`, `DELETE`; `latest` cannot be removed), `npm deprecate` and `npm unpublish` (Maintainer+), `npm whoami`, `npm ping`. No upstream proxy.
- Package names must be scoped (`@group/name`) and valid npm names; versions strict SemVer.
- `.npmrc`:
  ```
  @team:registry=https://bigit.nshub.net/api/v1/packages/npm/
  //bigit.nshub.net/api/v1/packages/npm/:_authToken=${BIGIT_TOKEN}
  ```

### Cargo
- One sparse index per top-level or nested namespace: `sparse+https://bigit.nshub.net/api/v1/packages/cargo/<namespace_path>/index/`. Index files are built per request (yanks show at once) with a strong ETag.
- `config.json` returns `{"dl": ".../api/v1/packages/cargo/<ns>/api/v1/crates", "api": "https://bigit.nshub.net/api/v1/packages/cargo/<ns>", "auth-required": true}`; without a token it answers 401 with `WWW-Authenticate: Cargo login_url="…/-/profile/tokens"`.
- Supported: `PUT /api/v1/crates/new`, `DELETE /api/v1/crates/:name/:version/yank`, `PUT .../unyank` (Developer+), `GET /api/v1/crates/:name/:version/download`, and `GET /api/v1/crates?q=` (search). Owners endpoints answer an error: access follows project membership.
- Publish checks: crate name (ASCII, 64 chars, not a Windows reserved name), SemVer (unique ignoring build metadata; names collide case-insensitively with `-` = `_`), dependencies, features (`dep:` and `?/` go to `features2`, index `v: 2`), and the `.crate`: one top-level `<name>-<version>/` directory whose `Cargo.toml` names the same crate and version. `cksum` is the SHA-256 of the stored file.
- The target project: the project already holding the crate, else `package.metadata.bigit.project` (a path inside the namespace, relative or full), else the token's own project, else the namespace's `packages` project (created on first use by a group Maintainer).
- `~/.cargo/config.toml` (token in `CARGO_REGISTRIES_BIGIT_TOKEN` or `cargo login --registry bigit`):
  ```toml
  [registries.bigit]
  index = "sparse+https://bigit.nshub.net/api/v1/packages/cargo/team/index/"
  credential-provider = "cargo:token"
  ```

### Generic
- `PUT /api/v1/projects/:id/packages/generic/:name/:version/:file` uploads a file (Developer+).
  - Names, versions and file names: 1-255 of `A-Za-z0-9._-` (versions also `+`, files also `+~@`), not starting with `.` or `-`; `latest` is not a version.
  - An optional `?status=hidden` hides the version from the package list; `?select=package_file` answers the stored file (GitLab compatibility).
  - The upload is streamed and can be up to 5 GB. The response includes `file_sha256`. A file name already present in the version gives 409.
- `GET`/`HEAD` on the same path downloads the file (attachment, `nosniff`, ETag = SHA-256). A `:version` of `latest` resolves to the newest version by SemVer order.
- `curl --fail -H "PRIVATE-TOKEN: $BIGIT_TOKEN" --upload-file tool.tar.gz https://bigit.nshub.net/api/v1/projects/42/packages/generic/tool/1.2.3/tool.tar.gz`; in CI use `-H "JOB-TOKEN: $CI_JOB_TOKEN"`.

### Package UI
The package list shows type, name, latest version, and updated time. Each package page has a version list, files with their size and SHA-256, a rendered README (npm and cargo), install snippets per type, delete (Maintainer+), and the pipeline that published it.
