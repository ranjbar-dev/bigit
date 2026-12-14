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
- Blobs are content-addressed at `/data/storage/registry/blobs/sha256/<aa>/<digest>` (the existing storage volume). Uploads go first to `/data/storage/registry/uploads/<32 hex>` and are appended chunk by chunk at the offset recorded in `registry_uploads`, so sessions survive restarts and resume; a lease (`busy_until`) keeps two requests from writing one session. Single-chunk uploads are hashed while streaming; chunked uploads are hashed once at `PUT ?digest=`. A mismatch deletes the session (`DIGEST_INVALID`). The verified file is renamed to its digest under the per-digest advisory lock, in the transaction that records the blob and its link.
- Limits: sha256 digests only; blobs up to `BIGIT__REGISTRY__MAX_BLOB_BYTES` (default 10 GiB, `413 SIZE_INVALID`); manifests up to 4 MiB with at most 1000 descriptors and 16 KiB of annotations; configs are summarized up to 1 MiB. Nothing larger than a manifest is held in memory.
- Manifests are stored as blobs too. Their metadata (tags, manifests, subject, and artifactType for referrers) is kept in Postgres. See DATA_MODEL.md.
- **Access isolation:** `registry_blob_links` is updated whenever a blob is uploaded or mounted into a repository. A blob GET on a repository without a link returns 404 even if the blob exists.
- **Garbage collection** (a server task: daily and on `POST /admin/registry/gc`; one process at a time through an advisory lock):
  1. Manifests: delete those not reachable from a tag (through index children and the referrers of reachable manifests) and not referenced in the last 24 h.
  2. Links: delete repository links no remaining manifest uses, untouched for 24 h.
  3. Blobs: delete unlinked, unreferenced blobs untouched for 24 h, each under its digest lock, together with the file.
  4. Upload sessions idle for 24 h and upload files no session owns.
  The registry stays online. Pushes touch `referenced_at` / `last_referenced_at` of everything they use in the transaction that records the manifest, and every GC delete re-checks those timestamps in its own `WHERE`, so a concurrent push wins (tested).

### Events
The registry is part of the server, so a manifest PUT records the manifest, its references and the tag, queues the scan and the signature check and writes a `pushed` activity event in one transaction. Deletes (tag, manifest, repository) write an audit entry and a `deleted` event. Denied pulls (`require_signed_images`) are audited as `registry.pull_denied`. Webhooks for registry events come with the webhooks milestone (M6).

### Vulnerability scanning (Trivy)
- A `trivy` container runs in **server mode** (`trivy server --listen 0.0.0.0:4954`) and keeps its DB in a volume, updated daily.
- The server runs the Trivy client (`trivy image --server $BIGIT__TRIVY__SERVER --format json --scanners vuln --offline-scan`, from the same pinned image) as a subprocess against `localhost:5000/<name>@<digest>` (its own registry listener). It authenticates with a pull-only registry token for that one repository (`bigit.scanner = true`, passed in `TRIVY_REGISTRY_TOKEN`, never on the command line). The report is parsed with caps (64 MiB, 10 000 findings kept, fields clipped, only `https` links) and stored as counts plus rows in `image_vulnerabilities`.
- Statuses: `pending`, `scanning`, `done`, `failed` (after three attempts with back-off), `unsupported` (artifacts that are not images). Scans run on push for image manifests (each platform of an index separately). All tags pushed or pulled in the last 30 days are rescanned nightly; Developers can rescan a tag.
- The UI shows per-tag severity badges and a findings table (CVE, package, installed and fixed version, severity, link). The findings can be filtered, and a "Fix with AI" (CVE-fix MR) button is offered when AI is enabled.
- Optional project policy: "block pull when critical CVEs exist" (P2).

### Signing (cosign)
- Signatures are stored the OCI 1.1 way, as referrer artifacts (`artifactType: application/vnd.dev.cosign.artifact.sig.v1+json`), and BiGit also accepts the legacy tag scheme `sha256-<digest>.sig`. Attestations (`.att`) are stored but only listed.
- A server task (and the pull path, for a manifest not checked since its last signature push) verifies each signature against `trusted_signing_keys`: project keys, the keys of every ancestor group and instance keys. Keys are ECDSA P-256 or Ed25519 public keys (`cosign.pub`); verification uses the RustCrypto `p256`/`ed25519-dalek` crates (sigstore-rs is not used, see DECISIONS.md). A signature counts when its simple-signing payload names the manifest's digest and a trusted key verifies the `dev.cosignproject.cosign/signature` annotation. It records `verified`, and `key_id` when one matches. Adding a key re-checks unverified manifests; removing one revokes its verifications at once.
- The UI shows a badge for each tag: **Verified** (green, with the key name), **Signed – unknown key** (yellow), or **Unsigned** (gray).
- If a project sets `require_signed_images = true`, a manifest GET by tag or digest returns `403 DENIED` with the message "image is not signed by a trusted key" when no verified signature exists. Pulls of signature and attestation artifacts (recognized by their content: cosign artifact types, simple-signing or DSSE layers, never by tag name) are always allowed, so are the scanner's pulls, and so are pulls by the CI job token while its job is still running, so a pipeline can push an image and sign it before anything pulls it.
- Keyless (Fulcio/Rekor) verification is out of scope for v1. Only public keys are supported.

### UI
Container registry page: repository list, tags table (tag, digest short, size, platforms, pushed by and when, scan badge, signature badge), copyable `docker pull` command, tag delete (Maintainer+), cleanup policy form, and "how to log in and push" instructions. The instructions show the PAT flow and the CI example.

## 2. Package registries (served by bigit-server at `bigit.nshub.net`)

Storage path: `/data/packages/<type>/<project_id>/...`. Permissions: Reporter+ can read and Developer+ can publish, either with a PAT holding `read_package`/`write_package`, a deploy token, or `CI_JOB_TOKEN`.

### npm
- Endpoint: `https://bigit.nshub.net/api/v1/packages/npm/` at the instance level, which resolves `@scope` to a group whose path equals the scope. A project-level endpoint `/api/v1/projects/:id/packages/npm/` also exists.
- Supported: `GET /:package` (packument), `GET /:package/-/:file.tgz`, `PUT /:package` (publish with attachments), and `dist-tags` (`GET`, `PUT`, `DELETE`). `npm deprecate` and `unpublish` are supported for Maintainer+.
- Package names must be scoped (`@group/name`), and the scope must match a group the user can publish to.
- `.npmrc` example: `@team:registry=https://bigit.nshub.net/api/v1/packages/npm/` + `//bigit.nshub.net/api/v1/packages/npm/:_authToken=${BIGIT_TOKEN}`

### Cargo
- The registry is per group. It is a sparse index at `sparse+https://bigit.nshub.net/api/v1/packages/cargo/<group_path>/index/`.
- `config.json` returns `{"dl": ".../api/v1/crates", "api": "https://bigit.nshub.net/api/v1/packages/cargo/<group_path>", "auth-required": true}`.
- Supported: `PUT /api/v1/crates/new`, `DELETE /api/v1/crates/:name/:version/yank`, `PUT .../unyank`, `GET /api/v1/crates/:name/:version/download`, and `GET /api/v1/crates?q=` (search). Owners endpoints are stubbed.
- The publish target project is chosen through crate metadata `package.metadata.bigit.project`, or defaults to the group's `packages` project, which is created on first use.
- `~/.cargo/config.toml`:
  ```toml
  [registries.bigit]
  index = "sparse+https://bigit.nshub.net/api/v1/packages/cargo/team/index/"
  credential-provider = "cargo:token"
  ```

### Generic
- `PUT /api/v1/projects/:id/packages/generic/:name/:version/:file` uploads a file.
  - An optional `?status=hidden` hides the package.
  - The upload is streamed and can be up to 5 GB.
  - The response includes the SHA-256.
- `GET` on the same path downloads the file. A `:version` of `latest` resolves to the newest version by semver order.

### Package UI
The package list shows type, name, latest version, and updated time. Each package page has a version list, files with their size and SHA-256, a rendered README (npm and cargo), install snippets per type, delete (Maintainer+), and the pipeline that published it.
