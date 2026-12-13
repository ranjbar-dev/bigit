# BiGit — REST API

Base: `https://bigit.nshub.net/api/v1`. OpenAPI 3.1 is generated from code by utoipa and served at `/api/v1/openapi.json`. The UI at `/-/api-docs` is visible to logged-in users only.

## Conventions
- **Auth**, tried in this order:
  1. Session cookie `__Host-bigit_session`. Cookie mutations require the matching Origin, `__Host-bigit_csrf` cookie and `X-CSRF-Token` header. GET /csrf returns `{token}`. Read it again after session rotation.
  2. `Authorization: Bearer bgt_...` (PAT, project token, or deploy token).
  3. `JOB-TOKEN: <CI_JOB_TOKEN>`, or HTTP basic auth with user `gitlab-ci-token`.
  4. Runner token (`bgr_...`), only on `/runner/*`.
- **Project addressing:** use `:id` (numeric) or the URL-encoded full path (`group%2Fsub%2Fproj`). Groups work the same way.
- **Pagination:** keyset pagination with `?per_page=` (default 20, max 100) and `?cursor=`. Responses carry a `Link` header with `rel="next"`, plus `X-Next-Cursor`.
- **Errors:** RFC 9457 `application/problem+json`, shaped as `{type, title, status, detail, errors: {field: [msg]}}`.
- **Time:** RFC 3339 UTC. **IDs:** integers. **Markdown fields** come back as both `description` (raw) and `description_html` (sanitized).
- **Idempotency:** mutating CI and registry calls accept `Idempotency-Key`.
- **Rate limits:** throttled operations include `RateLimit-Limit`, `RateLimit-Remaining` and `RateLimit-Reset` (seconds until the window restarts). Exhausted buckets include `Retry-After` in seconds. Requests over the limit get a 429.
- **Permissions:** return 404 (not 403) for resources the caller cannot see, so private resources do not leak.
- **Realtime:** `GET /-/events/stream?topics=pipeline:123,job:456,mr:789` (SSE, session auth).

## Endpoint catalog

### Auth and user
Passkey registration and sign-in start with an empty POST and return `{public_key}` containing the WebAuthn browser options. The challenge is bound to an HttpOnly secure cookie for five minutes. Finish with `{credential}` using browser JSON and include `name` for registration. Registration and deletion require sudo. Login finish returns AuthState. GET /user/webauthn returns the user's key list.
Project payloads include `archived`. Project PATCH accepts any of `name`, `path`, `visibility`. Transfer takes `{namespace_id}`. Archive, unarchive and restore use empty bodies and return the project. Delete requires sudo and returns 204. Owners can restore by numeric ID for seven days. Direct member PATCH takes `{access_level}` and returns a member, DELETE returns 204. Project and membership mutations use numeric IDs.

User includes `default_visibility` and `enrollment_required`. While true, only sign-in, sign-out, CSRF, sudo, current user and enrollment routes remain available. Group responses include `require_2fa` and `grace_days`. Group policy changes require owner access and sudo.

Admin list and audit operations require admin sudo. Admin user actions return 204. POST /admin/users/:id/impersonate exchanges an administrator session for a short-lived read-only session for an active non-admin user. `User` and `Session` include `impersonator_id` during impersonation. Logout ends the session and returning to the original account requires signing in again. Instance settings use `{require_2fa,grace_days,default_visibility}`, and group PATCH takes `{require_2fa,grace_days}`. Grace periods range from 0 through 30 days. Audit events list newest first and accept actor ID, exact action, RFC 3339 from/to filters and csv or json format.
SSH key creation takes `{title,public_key,expires_at?}` and GPG key creation takes `{public_key}`. Token creation takes `{name,scopes,expires_at}` and returns `{token,info}` once. All timestamps use RFC 3339. These lists accept cursor and per_page. Deletion returns 204. All credential management mutations require sudo.
The M1 contract uses `AuthState` after login, invitation acceptance and MFA verification. It contains `mfa_required`, `mfa_methods`, and `user` (null before verification). POST /admin/users takes `{username,email,name}` and queues an email invitation. POST /auth/invitations/:token/accept takes `{password}`. POST /auth/sudo takes `{password}` to reauthenticate. Logout, sudo and session revocation return 204. Other successful operations return 200. See web/openapi.json for the generated request and response schemas.
```
POST   /auth/login                      {login,password} → {mfa_required, mfa_methods} | session
POST   /auth/mfa/totp                   {code}
POST   /auth/mfa/recovery               {code}
POST   /auth/webauthn/login/start|finish   (passwordless + 2nd factor)
POST   /auth/logout
POST   /auth/password/forgot             {email} → 204 even for unknown accounts
POST   /auth/password/reset              {token,password} → 204 and revoke sessions
POST   /auth/invitations/:token/accept
GET    /user                             current user
PATCH  /user                             profile, theme, locale
PUT    /user/password
POST   /user/totp/setup → {otpauth_uri, qr_svg} ; POST /user/totp/enable {code} → {recovery_codes}
DELETE /user/totp
POST   /user/webauthn/register/start|finish ; GET|DELETE /user/webauthn/:id
GET|POST|DELETE /user/sessions[/:id]
GET|POST|DELETE /user/tokens[/:id]       (POST returns the plaintext token exactly once)
GET|POST|DELETE /user/ssh_keys[/:id]
GET|POST|DELETE /user/gpg_keys[/:id]
GET|PUT  /user/notification_settings
GET    /todos ; POST /todos/:id/done ; POST /todos/mark_all_done
GET    /users?search= ; GET /users/:username
```

### Groups and projects
Group and project responses include the requester's effective `access_level` (0 for a visible internal project without membership). Maintainers can create children and Owners can grant membership. Group, project, session and direct membership lists take a positive numeric cursor and per_page (1–100). Direct membership lists use the user ID as the cursor.
Group creation takes `{name,path,parent_id?}` where parent_id identifies a group. Project creation takes `{name,path,namespace_id,visibility}`. Supply the namespace_id from the group response. Membership creation takes `{user_id,access_level}` using 10 Guest, 20 Reporter, 30 Developer, 40 Maintainer or 50 Owner.
```
GET|POST /groups ; GET|PATCH|DELETE /groups/:id ; POST /groups/:id/transfer
GET    /groups/:id/subgroups|projects|members|labels|milestones|boards
POST|PATCH|DELETE /groups/:id/members[/:user_id]
GET|POST /projects ; GET|PATCH|DELETE /projects/:id ; POST /projects/:id/restore|archive|unarchive|transfer|fork
GET|POST|PATCH|DELETE /projects/:id/members[/:user_id]
GET|POST|DELETE /projects/:id/deploy_keys ; /deploy_tokens ; /access_tokens
POST   /projects/import                  {source, url, credentials?, target_namespace}
GET|POST|PATCH|DELETE /projects/:id/mirrors[/:mid] ; POST /projects/:id/mirrors/:mid/sync
```

### Repository
```
GET  /projects/:id/repository/tree?ref=&path=&recursive=
GET  /projects/:id/repository/files/:path?ref=        (metadata + content base64 for small files)
GET  /projects/:id/repository/files/:path/raw?ref=
GET  /projects/:id/repository/blame/:path?ref=
POST|PUT|DELETE /projects/:id/repository/files/:path   (web edit → commit)
GET  /projects/:id/repository/commits?ref=&path=&since=&until=
GET  /projects/:id/repository/commits/:sha ; /commits/:sha/diff ; /commits/:sha/statuses ; /commits/:sha/signature
POST /projects/:id/statuses/:sha                       (external commit status)
GET  /projects/:id/repository/compare?from=&to=
GET|POST|DELETE /projects/:id/repository/branches[/:name]
GET|POST|DELETE /projects/:id/repository/tags[/:name]
GET  /projects/:id/repository/archive.{zip,tar.gz}?sha=
GET|POST|PATCH|DELETE /projects/:id/protected_refs[/:pid]
GET|POST|PATCH|DELETE /projects/:id/releases[/:tag]
```

### Git transport (not under /api)
```
GET  /:full_path.git/info/refs?service=git-upload-pack|git-receive-pack
POST /:full_path.git/git-upload-pack | git-receive-pack
POST /:full_path.git/info/lfs/objects/batch ; PUT|GET /:full_path.git/info/lfs/objects/:oid
POST|GET /:full_path.git/info/lfs/locks[/verify|/:id/unlock]
SSH: git@bigit.nshub.net:full_path.git   (also git-lfs-authenticate)
```

### Issues, MRs, discussions, and boards
```
GET|POST /projects/:id/issues ; GET|PATCH /projects/:id/issues/:iid ; PUT /projects/:id/issues/bulk
POST /projects/:id/issues/:iid/move|reorder
GET|POST /projects/:id/merge_requests ; GET|PATCH /projects/:id/merge_requests/:iid
GET  /projects/:id/merge_requests/:iid/changes?version_id= ; /versions ; /commits ; /pipelines
POST /projects/:id/merge_requests/:iid/approve|unapprove
PUT  /projects/:id/merge_requests/:iid/merge  {squash, merge_commit_message, should_remove_source_branch, merge_when_pipeline_succeeds, sha}
POST /projects/:id/merge_requests/:iid/rebase
GET  /projects/:id/merge_requests/:iid/mergeability   → {checks:[{name,status,message}]}
PUT  /projects/:id/merge_requests/:iid/files_viewed
GET|POST /projects/:id/{issues|merge_requests}/:iid/discussions
POST /projects/:id/{...}/discussions/:did/notes ; PATCH|DELETE notes/:nid ; PUT discussions/:did/resolve
POST /projects/:id/merge_requests/:iid/suggestions/:note_id/apply
POST|DELETE /projects/:id/{...}/:iid/reactions
GET|POST|PATCH|DELETE /projects/:id/labels ; /milestones ; /boards ; /boards/:bid/lists
```

### Wiki and snippets
```
GET|POST /projects/:id/wikis ; GET|PUT|DELETE /projects/:id/wikis/:slug ; GET /projects/:id/wikis/:slug/history
GET|POST /snippets ; /projects/:id/snippets ; GET|PATCH|DELETE .../snippets/:sid ; GET .../snippets/:sid/raw/:file
```

### CI/CD (user-facing)
```
GET|POST /projects/:id/pipelines            (POST {ref, variables})
GET  /projects/:id/pipelines/:pid ; /pipelines/:pid/jobs ; POST /pipelines/:pid/retry|cancel ; DELETE
GET  /projects/:id/jobs/:jid ; /jobs/:jid/trace?offset= ; POST /jobs/:jid/retry|cancel|play
GET  /projects/:id/jobs/:jid/artifacts[/*path] ; /artifacts/browse?path= ; POST /jobs/:jid/artifacts/keep
GET  /projects/:id/jobs/artifacts/:ref/download?job=
POST /projects/:id/ci/lint                  {content} → {valid, errors, merged_yaml, jobs}
GET|POST|PATCH|DELETE /projects/:id/variables ; /groups/:id/variables ; /admin/ci/variables
GET|POST|PATCH|DELETE /projects/:id/pipeline_schedules[/:sid] ; POST .../:sid/play
GET|POST|DELETE /projects/:id/triggers ; POST /projects/:id/trigger/pipeline {token, ref, variables}
GET|POST|PATCH|DELETE /runners (scoped) ; POST /projects/:id/runners/registration_token
GET  /projects/:id/pipelines/latest/badge.svg?ref=
```

### Runner protocol (`bgr_` token): see CI_SPEC.md §5
```
POST /runner/register        {registration_token, description, tags, executors, ...} → {id, token}
POST /runner/verify ; DELETE /runner
POST /runner/jobs/request    (long-poll ≤ 50s) → 201 job payload | 204
PUT  /runner/jobs/:id        {token, state, failure_reason, exit_code}
PATCH /runner/jobs/:id/trace  Content-Range: bytes a-b → 202 {remote_state: running|canceling}
POST /runner/jobs/:id/artifacts (multipart, JOB-TOKEN) ; GET /runner/jobs/:id/artifacts (deps)
GET|PUT /runner/cache/:project_id/:key
```

### Registry and packages
```
GET  /-/registry/token?service=bigit-docker.nshub.net&scope=repository:g/p:pull,push   (Docker token auth)
GET  /projects/:id/registry/repositories ; /registry/repositories/:rid/tags ; DELETE .../tags/:tag
GET  /projects/:id/registry/repositories/:rid/tags/:tag/scan ; /signatures
GET|PUT /projects/:id/registry/cleanup_policy
GET|POST|DELETE /projects/:id/signing_keys ; /groups/:id/signing_keys
GET  /projects/:id/packages ; GET|DELETE /projects/:id/packages/:pkg_id
-- protocol endpoints:
/api/v1/packages/npm/{scope-or-project}/...        (npm registry API)
/api/v1/packages/cargo/{group_path}/index/...      (sparse index) ; /api/v1/packages/cargo/{group_path}/api/v1/crates/new|... 
PUT|GET /api/v1/projects/:id/packages/generic/:name/:version/:file
```

### Webhooks, search, and admin
```
GET|POST|PATCH|DELETE /projects/:id/hooks ; /groups/:id/hooks ; POST .../hooks/:hid/test/:event
GET  .../hooks/:hid/deliveries ; POST .../deliveries/:did/redeliver
GET  /search?scope=projects|issues|merge_requests|users|code&search=&project_id=&group_id=
GET|POST|PATCH /admin/users ; POST /admin/users/:id/block|unblock|reset_2fa|impersonate
GET|PUT /admin/settings ; GET /admin/audit_events?actor=&action=&from=&to=&format=csv|json
GET  /admin/health ; GET /admin/jobs ; POST /admin/jobs/:id/retry
POST /admin/registry/gc ; GET /admin/runners
```

### AI assist (see AI_AGENTS.md)
```
POST /projects/:id/ai/tasks        {kind, target_type, target_id, backend?, instructions?}
GET  /projects/:id/ai/tasks[/:tid] ; POST /projects/:id/ai/tasks/:tid/cancel
POST /projects/:id/merge_requests/:iid/ai/review|describe
POST /projects/:id/jobs/:jid/ai/fix
POST /projects/:id/ai/release_notes {from_tag,to_tag} ; POST /projects/:id/ai/ci_convert {content, from}
GET|PUT /admin/ai/settings ; POST /admin/ai/pause|resume
```

### Internal (Unix socket / internal network only, never routed by Caddy)
```
POST /internal/hooks/pre-receive | post-receive
POST /internal/registry/events    (push/delete notifications from bigit-registry)
POST /internal/ssh/authorize      (if SSH ever moves out of process)
```

## Webhook payloads
JSON bodies are shaped close to GitLab's (`object_kind`, `project`, `user`, `object_attributes`, `changes`) so that existing integrations work. Request headers: `X-BiGit-Event`, `X-BiGit-Delivery` (UUID), `X-BiGit-Signature: sha256=<hex HMAC of raw body>`, and `X-BiGit-Timestamp`.

### Public instance metadata
- GET `/-/health` returns 200 with `{"status":"ok"}` after startup migrations and pool initialization. It reports liveness only.
- GET `/api/v1/openapi.json` returns the OpenAPI 3.1 document. Neither endpoint discloses account, repository, or infrastructure data.

### Repository conventions (M2)

Project selectors accept a numeric ID or a URL-encoded full path. Encode file paths and ref names as one segment. The repository defaults to the project default branch. Private repositories require Reporter to read. Internal repositories allow authenticated reads. Developers can update unprotected refs, Maintainers manage protection rules, and archived projects are read-only. Hidden repositories return 404.

- Tree, blame, commit, branch, tag and protection lists return arrays with the standard cursor headers. The tree uses `kind` values tree, blob or commit and an octal mode. A file response carries base64 content for files up to 1 MiB and null content otherwise. The raw endpoint returns bytes.
- Branch and tag creation accepts `{name,ref_name}` with an existing starting revision. Ref responses contain name, target SHA, protected and default. Delete returns 204. Commit signatures use verified, unverified, unknown_key or bad.
- Protection creation and PATCH take a complete Protection record. Push and merge levels use 0 for nobody or 30, 40, 50 for Developer, Maintainer, Owner. Each matching rule must allow the change. Required approvals and code-owner requirements prevent direct pushes. The generated RepositoryApi defines the data types.
- The internal pre-receive and post-receive routes are available only over the local Unix socket. Both take `{project_id,user_id,updates:[{old_sha,new_sha,ref_name}]}` with a per-push Bearer credential and respond with `{allowed,message}`. They are omitted from the public schema.

Project creation supports optional initialize_with_readme, gitignore (Rust, Node or Python), and license (MIT or Apache-2.0). Project.default_branch identifies the primary branch. RepositoryFile.rendered_html contains sanitized Markdown when applicable. GET /projects/:id/languages maps language names to percentages of recognized source bytes at the default ref.

GET and POST /projects/:id/access_tokens and /projects/:id/deploy_tokens use the personal token request and response schema with a 100-character name limit and repository, registry or package scopes. DELETE appends /:token_id. All require an Owner in sudo mode. Project and deploy credentials are scoped to the issuing project and independent of the issuer's memberships.

GET /api/v1/ssh_host_key is public. It returns `{fingerprint}` with the SHA256 fingerprint of the active Ed25519 host key for `/-/ssh-help`.

## Personal profile

GET /user also returns theme, locale and avatar_path. PATCH /user accepts any subset of name, theme (system, light, dark), locale (BCP 47 formatting preference), avatar_png (base64 PNG up to 512 KiB, 512 px per side) or remove_avatar. It returns User. The server fully decodes the upload and re-encodes the pixels as a new PNG, so metadata and ancillary chunks are dropped; animated PNGs are rejected. Any signed-in user can fetch a user's re-encoded PNG at /-/avatars/:id (as in GitLab, avatars appear in member lists and activity); anonymous requests get 401 and users without an avatar 404. The avatar_path carries a ?v= content version; responses use `Cache-Control: private, max-age=3600`, an ETag (If-None-Match returns 304), `nosniff`, and `Content-Security-Policy: default-src 'none'; sandbox`.

POST /user/email accepts {email} in sudo mode. POST /user/email/confirm accepts {token} from the emailed link in the requesting user's authenticated session. Both return 204 on acceptance. An address already used by any account also gets 204, but nothing is stored or sent. A new request replaces the pending one. Confirmation expires in 30 minutes, is single use, and returns 404 for an unknown, expired, replaced or foreign token. On success the old primary address stays as a verified secondary address, every other session of the user is revoked, and the previous address is notified. The link uses /-/profile/account#confirm_email=TOKEN.

PUT /user/password accepts {current_password, new_password} and returns 204. The current password is verified in the request itself with the same constant-time Argon2id check as sign-in; that verification is the re-authentication SECURITY.md §2 requires, so no separate sudo step is needed. The new password follows the reset and invitation policy (12–128 characters, not on the bundled breached-password list) and must differ from the current one. Errors: 400 when the new password is rejected by the policy or equals the current one, 403 when the current password is wrong (also counted towards the account soft-lock), for read-only impersonation sessions and during forced 2FA enrollment, 429 when rate limited. On success, in one transaction, the new hash is stored, every other session is revoked, pending password reset links are spent, the current session is rotated (new session and CSRF cookies, the absolute expiry is kept; read GET /csrf again), the change is audited as `password.change`, and a security email is sent.

GET /user/notification_settings takes optional source_type (project or group) and source_id. PUT takes the same optional fields and level (watch, participating, mention, disabled, or global for inheritance on a specific resource). Both return Notifications. The account default is participating. Security messages always remain enabled.

## Issues and planning (M3)

These routes come from the generated PlanningApi. Access works as follows:
- **Reading.** Issues need Guest or higher. Any signed-in user can read issues on an internal project.
- **Confidential issues** are visible only to Reporter or higher, the author and the assignees. Everyone else gets 404, and confidential issues are left out of lists, counts, to-dos and cross-references.
- **Hidden resources.** If the project is hidden, or its issue tracker is disabled, every route returns 404.
- **Archived projects** are read-only: mutations return 409.
- **Personal access tokens** need `read_api` for GET and `api` for other methods.

Issue routes:
- **Listing.** `GET /projects/:id/issues` accepts these filters: `state` (opened or closed), `confidential`, `author_id`, `author_username`, `assignee_id` (a user ID, `None` or `Any`), `assignee_username`, `labels` (comma-separated; every listed label must match; `None` or `Any`), `milestone` (a title, `None` or `Any`), and `search` (title or description, case-insensitive).
  - Sorting uses `order_by` (`created_at` or `updated_at`) and `sort` (`asc` or `desc`). The default is `created_at desc`.
  - Pagination is keyset-based through `cursor` and `per_page` (at most 100), returned in the `Link` and `x-next-cursor` headers. Unknown parameters return 400.
- **Statistics.** `GET /projects/:id/issues_statistics` takes the same filters and returns `{all, opened, closed}`.
- **Create and update.** `POST /projects/:id/issues` and `PATCH /projects/:id/issues/:iid`. Their fields are listed in a separate block below.
- **Bulk.** `PUT /projects/:id/issues/bulk {iids (at most 100), state_event?, add_labels?, remove_labels?, assignee_ids?, milestone_id?}` returns `{iids}` listing the visible issues that were updated. It needs Reporter or higher and runs in one transaction.

Create and update fields:
- **Content.** `title`, `description`, `state_event` (close or reopen) and `confidential` can be set by the author, an assignee, or Reporter or higher.
- **Metadata.** `labels`, `add_labels`, `remove_labels`, `assignee_ids` (at most 20), `milestone_id` (0 removes it) and `due_date` (`YYYY-MM-DD`; `""` removes it) need Reporter or higher. If someone without that role sends any of them, the request is rejected with 403; the fields are never silently ignored.
- **Labels.** Unknown label names return 400. Scoped labels (`scope::value`) are exclusive: the last one in a scope wins.
- **System notes.** Every change writes its system note in the same transaction.

Discussions and notes, under `/projects/:id/issues/:iid` (any reader can comment):
- `GET /discussions` returns threads with their notes.
- `POST /discussions {body}` starts a resolvable thread.
- `POST /notes {body}` adds an individual comment.
- `POST /discussions/:did/notes {body}` replies to a thread.
- `PATCH /notes/:nid` and `DELETE /notes/:nid` work for the note's author or Maintainer and higher.
- `PUT /discussions/:did/resolve {resolved}` needs the right to update the issue.
- System notes cannot be replied to, edited or reacted to (404).
- Note bodies are Markdown up to 100 KiB. Responses include `body_html` sanitized by the server.

Reactions:
- **Routes.** `GET` and `POST /projects/:id/issues/:iid/reactions` and `.../notes/:nid/reactions`. `POST` takes `{name}`, where the emoji name matches `[a-z0-9_+-]{1,64}`. `DELETE ...?name=` removes the caller's own reaction.
- **Errors.** A duplicate reaction returns 409. A missing reaction returns 404.

Labels, `GET|POST /projects/:id/labels` and `PATCH|DELETE /projects/:id/labels/:label_id` (the same routes exist under `/groups/:id`):
- Project lists include labels inherited from ancestor groups. Inherited labels are managed only through their group.
- Writes need Reporter or higher. Group routes need Guest or higher to read.
- Colours are `#rgb` or `#rrggbb`. Names cannot contain commas.
- A duplicate name returns 409.

Milestones, `GET|POST /projects/:id/milestones` and `GET|PATCH|DELETE /projects/:id/milestones/:milestone_id` (the same routes exist under `/groups/:id`):
- **Listing** accepts `state` (active or closed), `search` and `include_ancestors`.
- **Updating.** PATCH accepts `state_event` (close or activate). An empty date string clears that date.
- **Issue counts** cover only the issues the caller can see.
- **Errors.** A start date after the due date returns 400. A duplicate title returns 409.

To-dos (signed-in users only):
- `GET /todos?state=pending|done` returns only to-dos whose target the user can still read, newest first, with keyset pagination.
- `POST /todos/:id/done` returns 204, or 404 if the to-do belongs to someone else.
- `POST /todos/mark_all_done` returns 204.
- To-dos are created when a user is assigned, and when a user who can read the issue is mentioned. A mention on the first line of the text counts as directly addressed. Commenting on or updating an issue marks the actor's pending to-dos for that issue as done.

Rate limits: issue and note creation are not throttled per user yet, but bodies are capped at 100 KiB (see DECISIONS).
