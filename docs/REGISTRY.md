# BiGit — Container & Package Registry

## 1. Container registry (`bigit-registry`, served at `https://bigit-docker.nshub.net`)

### Conformance
- Implements the **OCI Distribution Spec v1.1** and must pass the official `opencontainers/distribution-spec` conformance suite (pull, push, content discovery, content management), which runs in CI.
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
   Passwords are **not** accepted when the user has 2FA turned on. In practice that is everyone, so users must use a PAT.
3. bigit-server checks the policy (Reporter+ = pull, Developer+ = push, Maintainer+ = delete). It grants the intersection of the requested and allowed actions and returns `{token, access_token, expires_in: 300, issued_at}`.
   - The token is a JWT, ES256, with `kid` in the header.
   - Claims: `iss: bigit.nshub.net`, `aud: bigit-docker.nshub.net`, `sub`, `exp`, `nbf`, `jti`, and `access: [{type, name, actions}]`.
4. The registry verifies the JWT with public keys it fetches from `http://bigit-server:8080/internal/registry/jwks` (cached, refreshed on unknown `kid`) and checks scope per request.

### Storage
- Blobs are content-addressed at `/data/registry/blobs/sha256/<aa>/<digest>`. Uploads go first to `/data/registry/uploads/<uuid>` and are hashed as they stream. On `PUT ?digest=` the registry checks the hash, then performs an atomic rename.
- Manifests are stored as blobs too. Their metadata (tags, manifests, subject, and artifactType for referrers) is kept in Postgres. See DATA_MODEL.md.
- **Access isolation:** `registry_blob_links` is updated whenever a blob is uploaded or mounted into a repository. A blob GET on a repository without a link returns 404 even if the blob exists.
- **Garbage collection** (worker job `registry_gc`):
  1. Mark: blobs referenced by any manifest that is reachable from a tag, or referenced as a subject by a referrer of a reachable manifest.
  2. Sweep: unreferenced blobs older than 24 h (a grace period for in-flight uploads).
  3. The registry stays online during GC. New pushes during GC are protected by `last_referenced_at`.

### Events
After each manifest PUT or DELETE, the registry sends a POST to `/internal/registry/events` with `{action, repository, tag, digest, media_type, size, actor}`. bigit-server then:
- upserts `registry_tags` and writes an audit entry for deletes,
- enqueues `scan_image` and `verify_signatures`,
- fires the `registry` webhook event and updates the related MR widget if the push came from a CI job.

### Vulnerability scanning (Trivy)
- A `trivy` container runs in **server mode** (`trivy server --listen 0.0.0.0:4954`) and keeps its DB in a volume, updated daily.
- The worker runs `trivy image --server http://trivy:4954 --format json` against `bigit-docker.nshub.net/<name>@<digest>`. It authenticates with a short-lived, pull-only registry token minted for the scanner, then stores the summary counts and the JSON report path.
- Scans run on push for manifests and for each platform of an index. All tags pushed or pulled in the last 30 days are rescanned nightly.
- The UI shows per-tag severity badges and a findings table (CVE, package, installed and fixed version, severity, link). The findings can be filtered, and a "Fix with AI" (CVE-fix MR) button is offered when AI is enabled.
- Optional project policy: "block pull when critical CVEs exist" (P2).

### Signing (cosign)
- Signatures are stored the OCI 1.1 way, as referrer artifacts (`artifactType: application/vnd.dev.cosign.artifact.sig.v1+json`), and BiGit also accepts the legacy tag scheme `sha256-<digest>.sig`. Attestations (`.att`) are stored but only listed.
- The `verify_signatures` job uses **sigstore-rs** to check each signature against `trusted_signing_keys` (project keys plus the keys of every ancestor group). It records `verified`, and `key_id` when one matches.
- The UI shows a badge for each tag: **Verified** (green, with the key name), **Signed – unknown key** (yellow), or **Unsigned** (gray).
- If a project sets `require_signed_images = true`, a manifest GET by tag or digest returns `403 DENIED` with the message "image is not signed by a trusted key" when no verified signature exists. Pulls by signature and attestation artifacts are always allowed, and so are pulls by the CI job token while the pipeline is still in progress, so a pipeline can push an image and sign it before anything pulls it.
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
