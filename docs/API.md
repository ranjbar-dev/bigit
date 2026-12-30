# BGit — REST API

Base: `https://bgit.nshub.net/api/v1`. OpenAPI 3.1 is generated from code by utoipa and served at `/api/v1/openapi.json`. The UI at `/-/api-docs` is visible to logged-in users only.

## Conventions
- **Auth**, tried in this order:
  1. Session cookie `__Host-bigit_session`. Cookie mutations require the matching Origin, `__Host-bigit_csrf` cookie and `X-CSRF-Token` header. GET /csrf returns `{token}`. Read it again after session rotation.
  2. A personal access token: `Authorization: Bearer bgt_...` or GitLab's `PRIVATE-TOKEN: bgt_...` (used only when the request has no session cookie). Token requests need no Origin and no CSRF token. See "Personal access tokens" below.
  3. `JOB-TOKEN: <CI_JOB_TOKEN>`, or HTTP basic auth with user `gitlab-ci-token`. A job token is accepted only on: Git over HTTP and LFS for the job's own project as user `gitlab-ci-token` (read-only; an AI job token may push its task's `ai/` branch), the container registry token service (`docker login` as `gitlab-ci-token`) and the package registries for its own project, and the `/runner/jobs/:id/*` routes (trace, state, artifacts upload and the artifacts of `needs`/`dependencies`, cache). It is not accepted on any other `/api/v1` route, nor for wikis, snippets or another project's repository.
  4. Runner token (`bgr_...`), only on `/runner/*`.
- **Personal access tokens** (PRD AUTH-6, SECURITY.md §2) work on every REST route except the session-only ones listed here and the protocol routes with their own credentials (runner, pipeline trigger, registry token, package protocols, unsubscribe), and need `read_api` or `api` for `GET` and `api` for every other method (the same rule as GitLab). A token with only Git, registry or package scopes gets 403; an unknown, malformed, expired or revoked token, a token of a blocked user and a token of a user whose forced 2FA enrollment is due get 401. Tokens never carry sudo mode, so routes that need it answer 403 (administrator routes: 404 to non-administrators).
  - **Session-only routes**, where a token is not a credential and the request is answered as an anonymous one: the `/auth/*` routes, `GET /csrf`, `GET|DELETE /user/sessions[/:id]`, `PUT /user/password`, `POST /user/email/confirm`, `GET /user/webauthn`, the notification settings (`/user/notification_settings[/overrides]`), the event stream, and every route that needs sudo mode in the identity module (credential creation and deletion, TOTP and passkey enrollment, email change, project access and deploy tokens) and every `/admin/*` route. A dead token on a project access or deploy token route gets 401 instead.
  - Project, group and deploy tokens (`bgp_`, `bgd_`) have only repository, registry and package scopes: they authenticate Git, LFS, registry and package protocol requests, and get 401 from the other REST routes.
  - `last_used_at` is updated at most every ten minutes. Write rate limits (issues, comments, …) count per user, whatever the credential.
- **Project addressing:** use `:id` (numeric) or the URL-encoded full path (`group%2Fsub%2Fproj`). Groups work the same way.
- **Pagination:** keyset pagination with `?per_page=` (default 20, max 100) and `?cursor=`. Responses carry a `Link` header with `rel="next"`, plus `X-Next-Cursor`.
- **Errors:** RFC 9457 `application/problem+json`, shaped as `{type, title, status, detail, errors: {field: [msg]}}`. `type` is `about:blank` and `title` the HTTP status phrase.
  - **Refusal codes.** When a request that presents a session cookie (or `POST /auth/sudo` with the signed-in user's own password) is refused for a reason the caller may know, the problem adds a stable `code` and a precise `detail`: `wrong_password` (401, sudo only), `session_expired` (401: the cookie's session is expired, revoked or rotated, e.g. by a re-authentication in another tab), `second_factor_required` (401: the sign-in still waits for TOTP, a recovery code or a passkey), `csrf_failed` and `origin_mismatch` (403), `sudo_required` (403: the route needs sudo mode and the session is not in it), `read_only_session` (403, impersonation), `enrollment_required` (403, forced 2FA enrollment), `rate_limited` (429 from any throttled sign-in, reset, invitation or sudo route, with `Retry-After`), `account_locked` (429, sudo only, with `Retry-After` until the soft lock ends) and `busy` (429: password hashing is at capacity). Anonymous requests, failed sign-ins and every other credential check keep the bare status, so nothing about other accounts is revealed. Hidden resources stay 404 without a code. The server logs each refusal with `reason` (the code), `user_id` and `request_id`, and the request log line carries `method`, `status` and `problem`.
- **Time:** RFC 3339 UTC. **IDs:** integers. **Markdown fields** come back as both `description` (raw) and `description_html` (sanitized).
- **Idempotency:** mutating CI and registry calls accept `Idempotency-Key`.
- **Rate limits:** throttled operations include `RateLimit-Limit`, `RateLimit-Remaining` and `RateLimit-Reset` (seconds until the window restarts). Exhausted buckets include `Retry-After` in seconds. Requests over the limit get a 429.
- **Permissions:** return 404 (not 403) for resources the caller cannot see, so private resources do not leak.
- **Realtime:** `GET /-/events/stream?topics=issue:123,mr:789,todos,project:42:repository` (SSE, session auth; see "Notifications and realtime events", including page areas). `pipeline:<id>`, `job:<id>` and `project:<id>:pipelines` topics come with CI (see "CI/CD (M4)").

## Endpoint catalog

### Auth and user
Passkey registration and sign-in start with an empty POST and return `{public_key}` containing the WebAuthn browser options. The challenge is bound to an HttpOnly secure cookie for five minutes. Finish with `{credential}` using browser JSON and include `name` for registration. Registration and deletion require sudo. Login finish returns AuthState. GET /user/webauthn returns the user's key list.
Project payloads include `archived`, `wiki_enabled`, `snippets_enabled`, the clone URLs `http_url_to_repo` (`<external URL>/<full_path>.git`) and `ssh_url_to_repo` (`git@<host>:<full_path>.git`, or `ssh://git@<host>:<port>/<full_path>.git` off port 22; host and port come from `BIGIT__SSH__PUBLIC_HOST` and `BIGIT__SSH__PUBLIC_PORT`, defaulting to the external URL's host and 22), and the merge request settings `merge_method` (`merge`, `squash` or `ff`), `squash_option` (`never`, `always`, `default_on`, `default_off`), `only_allow_merge_if_all_discussions_are_resolved`, `reset_approvals_on_push`, `remove_source_branch_after_merge`, `only_allow_merge_if_pipeline_succeeds` ("Pipelines must succeed") and `allow_merge_on_skipped_pipeline` ("Skipped pipelines are considered successful"). Project PATCH accepts any of `name`, `path`, `visibility` (Owner), the seven merge request settings and the feature toggles `wiki_enabled` and `snippets_enabled` (Maintainer+; GitLab's Settings > Merge requests and Settings > General > Visibility, project features). A disabled wiki or snippet feature answers 404 on its API routes and over Git, even to Owners. Feature changes are audited as `project.features` (or inside `project.merge_settings`/`project.update` when combined) with old and new values. A request that mixes both needs Owner and is applied atomically. Unknown enumeration values and an empty body return 400, project members below Maintainer get 403 (non-members 404), archived projects 409. Merge setting changes are audited as `project.merge_settings` (or inside `project.update`) with old and new values. `merge_method=squash` squashes every merge into one commit on the target, with no merge commit; `ff` requires the source to contain the target. GitLab's `rebase_merge` is not offered (see DECISIONS.md). Transfer takes `{namespace_id}`. Archive, unarchive and restore use empty bodies and return the project. Delete requires sudo and returns 204. Owners can restore by numeric ID for seven days. Direct member PATCH takes `{access_level}` and returns a member, DELETE returns 204. Members (`GET|POST|PATCH /projects/:id/members`, `/groups/:id/members`) are `{user_id, username, name, avatar_path, is_bot, access_level}`. Project and membership mutations use numeric IDs.

User includes `default_visibility` and `enrollment_required`. While true, only sign-in, sign-out, CSRF, sudo, current user and enrollment routes remain available. Group responses include `require_2fa`, `grace_days` and `description` (group `visibility` is settable but not yet returned; see DECISIONS.md). Group policy changes require owner access and sudo. GET /user also returns `sudo_expires_at` (RFC 3339) while the session is re-authenticated; the field is absent otherwise. POST /auth/sudo and a verified sign-in start a 10-minute window. POST /admin/users answers 409 when the username or email address is already in use. While true, only sign-in, sign-out, CSRF, sudo, current user and enrollment routes remain available. Group responses include `require_2fa` and `grace_days`. Group policy changes require owner access and sudo.

`DELETE /user/totp` (sudo) turns the authenticator app off: the secret and every recovery code are deleted, the user's other sessions are revoked, the current session is rotated (read `GET /csrf` again), a `totp_disabled` security email is queued and `totp.disabled` is audited. 404 when TOTP is not enabled; 409 when the instance or a group above one of the user's memberships requires 2FA (grace period or not) and no passkey remains. `POST /user/totp/recovery_codes` (sudo) replaces all recovery codes with ten new ones shown once (`{recovery_codes}`; audited `totp.recovery_codes`, security email). Removing the last passkey under the same enforcement, with no TOTP, is 409 too.

`GET /users?search=&cursor=&per_page=&exclude_project_id=&exclude_group_id=` (signed-in users only, 404 otherwise; a personal access token with `read_api` works; 1800 lookups per hour per user, 429 after that) is the instance user picker ("Add member"). Active non-bot users only (never blocked or pending accounts), ordered by lowercased username in byte order, `per_page` 1–20 (default 20), keyset paged: `cursor` is the `X-Next-Cursor` of the previous page (the last lowercased username; `Link: rel="next"` keeps the other parameters). `search` (optional, at most 64 characters, case-insensitive) keeps users whose username or name starts with it; empty or absent lists everyone from the start. `exclude_project_id` or `exclude_group_id` (at most one, positive) leaves out the direct members of that project or group; the caller must be able to read it (404 otherwise, so the filter cannot probe a hidden membership). Items are `UserRef` (`id, username, name, avatar_path, is_bot`); no e-mail, state or admin flag. Invalid parameters (an unknown one, a malformed cursor, both exclusions) answer 400.

Project and group **lists** (`GET /projects`, `GET /groups`, `GET /groups/:id/projects`, `GET /groups/:id/subgroups`) add `members: {count, users}` to each item for the row's avatars: active non-bot members of the project or group and of every ancestor group, each once, highest `access_level` first, then by user id; at most 5 `UserRef`s, `count` is the total. One extra query per page. Single-resource responses (`GET /projects/:id`, `GET /groups/:id`) leave `members` out.

Project lists (`GET /projects`, `GET /groups/:id/projects`, `GET /users/:username/projects`) also add `last_pipeline: {id, status, warnings}` for the row's status icon: the newest pipeline of the project's default branch (not of a tag with the same name, and not an AI task pipeline). It is absent when there is no such pipeline and when the caller cannot read the project's pipelines (Reporter, or internal, with CI/CD on), and always for MCP clients, whose tokens have a permission of their own for pipelines. One extra query per page. Pages follow `project:<id>:pipelines` to keep it current.

**Project and group avatars.** Every `Project` and `Group` carries `avatar_path`: `/-/avatars/project/:id?v=<version>` or `/-/avatars/group/:id?v=<version>`, or null without an avatar.
- `PUT /projects/:id/avatar` (Maintainer; 409 when archived) and `PUT /groups/:id/avatar` (Owner) take `SetAvatar`: exactly one of `avatar_png` and `avatar_gif` (none or both: 400), with the limits and re-encoding of the personal profile below (413 for a GIF over 2 MiB; the body limit of these routes is 3 MiB). 60 uploads per hour per user, 429 after that. They return the `Project` or `Group`.
- `DELETE /projects/:id/avatar` and `DELETE /groups/:id/avatar` (same roles) remove it and return the `Project` or `Group`.
- Below the role: 403 for someone who can see the project or group, 404 for everyone else, anonymous included. Each change writes an audit event (`avatar.update`, `avatar.remove`).
- `GET /-/avatars/project/:id` and `GET /-/avatars/group/:id` serve the image to whoever may read the project or see the group (limited viewers of a group included); everyone else, anonymous included, gets 404, as does a project or group without an avatar. `?still=1`, the content type, ETag, caching and sandbox headers are those of `/-/avatars/:id`.

**Project list.** `GET /projects` takes `personal=true` (only projects in the caller's own namespace), `membership=true` (only projects the caller has a role on, directly or through a group), `archived=true|false` and `search` (1–255 characters, case-insensitive part of the name or full path), next to `cursor` and `per_page`. `GET /projects/counts` returns `{all, personal, member, inactive}`: every readable project, active personal projects, active projects with a role, archived projects with a role.

**Personal namespace.** Everyone owns the namespace `/<username>`; `GET /user` returns its ID as `namespace_id`. `POST /projects`, `POST /projects/import` and `POST /projects/:id/transfer` accept it as `namespace_id` from its owner only (404 for anybody else). A personal project has direct members only. The namespace's owner is always an Owner of it: their membership cannot be changed or removed (404).

**User profiles.** `:username` is case-insensitive. Any signed-in user (404 otherwise; tokens with `read_api` work); 404 for unknown and pending accounts and the ghost.
- `GET /users/:username` → `{id, username, name, avatar_path, is_bot, state (active|blocked), created_at}`. Never an e-mail address.
- `GET /users/:username/calendar` → `{from, to, total, days: [{date, count}]}`: issues, merge requests, pushes and comments per UTC day of the last year; days without any are left out.
- `GET /users/:username/events?cursor=&per_page=` → activity, newest first, keyset paged by event ID: `{id, action (pushed|opened|closed|reopened|merged|approved|commented), target_type (push|issue|merge_request), created_at, project, iid, title, note_id, refs}`. `refs` holds at most three refs of a push: `{name, kind (branch|tag), change (created|pushed|removed), before, after, title, more}`; `more` says that the push added more commits than `after`.
- `GET /users/:username/projects?contributed=` → `[Project]`: personal projects, or with `contributed=true` those with activity in the last year. `GET /users/:username/groups` → `[Group]`: groups the person is a direct member of.
- Everything is filtered for the caller: activity and projects only where they could read them (pushes and merge requests like Reporter, confidential issues by their own rule), groups only when visible to them. Counts and pages do not reveal hidden items. Registry pushes and deleted comments are not listed.

`GET /projects/:id/users` and `GET /groups/:id/users` (`search`, `cursor`, `per_page` 1–100, default 20) list the people who can be picked there (assignees, reviewers, author/assignee/reviewer filters; GitLab's project users and group users with parents): active non-bot members of the project or group and of every ancestor group, each once with the highest `access_level`, as `[ProjectMember]` (`id, username, name, avatar_path, access_level`), ordered and keyset paged by lowercased username like `GET /users`. `search` is a case-insensitive substring of the username or name (1–255 characters; `%` and `_` are literal). Any reader of the project (Guest+, or any signed-in user on an internal project) or group (Guest+, inherited counts, or limited visibility through a membership inside it); otherwise, and for anonymous callers, 404. A personal access token with `read_api` works. Merge requests accept Reporter+ assignees and reviewers, so the picker shows Guests disabled there.
`GET /users?search=&per_page=` (signed-in users only, 404 otherwise; 1800 lookups per hour per user) is the user picker: case-insensitive prefix of the username or name (1–64 characters), active non-bot users only, ordered by username, at most 20 (`per_page` ≤ 20). Items are `UserRef` (`id, username, name, avatar_path, is_bot`); no e-mail, state or admin flag. Every other response that names a person carries at least `id`, `username`, `name` and `avatar_path` (issue and merge request search authors, AI task `requested_by`, package `creator`, registry tag `pushed_by` included), so clients never fetch users one by one.

Admin list and audit operations require admin sudo. Admin user actions return 204. POST /admin/users/:id/impersonate exchanges an administrator session for a short-lived read-only session for an active non-admin user. `User` and `Session` include `impersonator_id` during impersonation. Logout ends the session and returning to the original account requires signing in again. Instance settings use `{require_2fa,grace_days,default_visibility}`, and group PATCH takes `{require_2fa,grace_days}` together with the group settings below. Grace periods range from 0 through 30 days. Audit events list newest first and accept actor ID, exact action, RFC 3339 from/to filters and csv or json format. JSON events carry `actor` (`UserRef`, null for the system or a deleted account) beside `actor_id`, loaded in one batch per page; CSV keeps `actor_id` only.
SSH key creation takes `{title,public_key,expires_at?}` and GPG key creation takes `{public_key}`. Token creation takes `{name,scopes,expires_at}` and returns `{token,info}` once. All timestamps use RFC 3339. These lists accept cursor and per_page. Deletion returns 204. All credential management mutations require sudo.
The M1 contract uses `AuthState` after login, invitation acceptance and MFA verification. It contains `mfa_required`, `mfa_methods`, and `user` (null before verification). POST /admin/users takes `{username,email,name}` and queues an email invitation. POST /auth/invitations/:token/accept takes `{password}`. POST /auth/sudo takes `{password}` to reauthenticate: the signed-in user's current password, exactly as typed (no trimming or Unicode normalization, as at sign-in), checked against that user (by id) with the same Argon2id verification as sign-in. It needs a fully signed-in session (a pending sign-in gets 401 `second_factor_required`) but no second factor of its own: the session already passed it at sign-in. Wrong passwords are 401 `wrong_password` and count towards the soft lock; a soft-locked account gets 429 `account_locked` with `Retry-After` (not counted); the sign-in bucket for the address and account (10 per 15 minutes) gives 429 `rate_limited`. On success the session and CSRF cookies rotate (read `GET /csrf` again), sudo mode lasts 10 minutes, the failure count resets and `auth.sudo` is audited; the previous cookie answers 401 `session_expired`. Logout, sudo and session revocation return 204. Other successful operations return 200. See web/openapi.json for the generated request and response schemas.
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
GET|PUT  /user/notification_settings ; GET /user/notification_settings/overrides
GET    /user/mcp ; POST /user/mcp/tokens ; PUT|DELETE /user/mcp/tokens/:id   (session only; changes need sudo)
POST   /mcp                              MCP server for AI clients (own tokens, `bgm_…`)
GET|PUT|DELETE /user/telegram ; POST /user/telegram/link ; POST /user/telegram/test   (session only)
GET /projects/:id/issues/:iid/subscription ; POST .../subscribe|unsubscribe (same for merge_requests)
POST   /notifications/unsubscribe/:token   (one-click unsubscribe from a notification email)
GET    /todos ; POST /todos/:id/done|restore ; POST /todos/mark_all_done
GET|POST|DELETE /projects/:id/issues/:iid/todo (same for merge_requests)
GET    /users?search=&cursor=&per_page=&exclude_project_id=|exclude_group_id= ; GET /users/:username
```

### Groups and projects
Group and project responses include the requester's effective `access_level` (0 for a visible internal project without membership, and for a group seen through limited visibility, which also carries `limited: true`; see "Limited group visibility"). Maintainers can create children and Owners can grant membership. Group, project, session and direct membership lists take a positive numeric cursor and per_page (1–100). Direct membership lists use the user ID as the cursor.
Group creation takes `{name,path,parent_id?}` where parent_id identifies a group; subgroups need Maintainer on the parent (GitLab's default "Roles allowed to create subgroups") and at most 10 levels.
Group settings and lifecycle (Owner; GitLab: Group > Settings > General):
- `PATCH /groups/:id` takes any of `{name, path, description, visibility, require_2fa, grace_days}` and returns the group. The 2FA fields also need sudo. A group is never more visible than its parent nor less visible than a subgroup or project inside it (409). A new path moves the subgroups and projects with it and keeps permanent redirects from every old path (`GET /groups/:old` and `GET /projects/:old` answer 308 once the caller is authorized); old paths stay reserved. Audited as `group.update` (`group.security` for the 2FA policy).
- `POST /groups/:id/transfer {group_id?}` moves the group under another group the caller owns, or to the top level when `group_id` is omitted. 409 for the same parent, its own subtree, more than 10 levels, a taken path or a visibility conflict. Redirects as for a rename; audited `group.transfer`.
- `DELETE /groups/:id {confirm}` needs sudo and `confirm` equal to the group's full path (400 otherwise). It soft-deletes the group with every subgroup and project (204); Owners restore it with `POST /groups/:id/restore` within 7 days (404 afterwards, 409 when the parent group is deleted). Audited `group.delete`/`group.restore`. Project creation takes `{name,path,namespace_id,visibility}`. Supply the namespace_id from the group response. Membership creation takes `{user_id,access_level}` using 10 Guest, 20 Reporter, 30 Developer, 40 Maintainer or 50 Owner.
Project responses also carry `description` (plain text, `""` when none). There is no `last_activity_at`: BGit records no project activity time (see DECISIONS.md).
A group's projects and subgroups (GitLab: the group overview's "Subgroups and projects"). `:id` is the group ID or its URL-encoded full path. The group needs Guest+ (inherited from an ancestor counts) or limited visibility (below); otherwise, and for anonymous callers, 404. A personal access token with `read_api` works. Both lists page by keyset: `per_page` (1–100, default 20), `cursor` = the `X-Next-Cursor` of the previous page (the last item's ID); the `Link` `rel="next"` header keeps the other parameters. Invalid or unknown parameters answer 400.
- `GET /groups/:id/projects` returns `[Project]`, each with the caller's `access_level` (the higher of the inherited group role and a direct project membership). Parameters: `search` (1–255 characters, case-insensitive substring of the name or path; `%` and `_` are literal), `include_subgroups` (`true` adds the projects of every non-deleted subgroup, any depth; default `false`), `order_by` = `created_at` (default; pages by project ID) or `name` (pages by name, then ID), `sort` = `asc` or `desc` (default `desc` for `created_at`, `asc` for `name`). GitLab's `last_activity_at`, `updated_at`, `path` and `id` orderings are not offered. Only projects the caller may read are listed: a Guest+ role on the project's group (or an ancestor), a direct project membership, or an internal project. Pending-deletion projects and projects of deleted subgroups are left out; archived projects are listed with `archived: true`.
- `GET /groups/:id/subgroups` returns the direct, non-deleted subgroups the caller can read as `[Group]` (with `parent_id` and the caller's `access_level`), ordered by name, then ID: those where the caller has a role, and those holding one of the caller's direct project or group memberships (listed with `limited: true`, `access_level` 0). Parameters: `search` (as above, on name or path), `cursor`, `per_page`.

#### Limited group visibility (project-only members)
A signed-in person with no role in a group who is a direct member of a project or subgroup inside it, at any depth (unexpired membership, project not pending deletion; archived projects count), sees that group and every ancestor on the way to it in a limited way (GitLab CE `GroupPolicy` `has_projects` → `read_group`; docs/SECURITY.md §3). The group response carries `limited: true` and `access_level: 0`; the role is never raised and nothing is inherited by the group's other projects or subgroups. Anonymous callers, people with nothing inside the group and bot users (project, deploy and AI tokens) still get 404. Sessions and personal access tokens with `read_api` behave the same; deploy tokens, project access tokens and CI job tokens gain nothing (they never reach these endpoints). `GET /groups` (the Groups page) lists these groups too, with `limited: true`, next to the groups with a role.

| Endpoint | Limited viewer |
|---|---|
| `GET /groups/:id` (by ID, by path, 308 from an old path) | 200, `limited: true`, `access_level: 0` |
| `GET /-/avatars/group/:id` | 200: the group's avatar (it is part of the overview) |
| `GET /groups/:id/projects` | 200: only projects they may read (own memberships, internal projects) |
| `GET /groups/:id/subgroups` | 200: only subgroups that hold one of their memberships |
| `GET /groups/:id/members` | 200: the group's direct members, read-only (GitLab `read_group_member`) |
| `GET /groups/:id/users` | 200: the group's and its ancestors' members (picker source) |
| `GET /groups/:id/issues`, `/issues_statistics` | 200: issues of projects they may read; counts cover only those |
| `GET /groups/:id/merge_requests`, `/merge_requests_statistics` | 200: merge requests of projects where they are Reporter+ (or internal) |
| `GET /groups/:id/labels`, `/milestones`, `/milestones/:milestone_id` | 200; milestone progress counts only issues they may read |
| `GET /groups/:id/boards`, `/boards/:board_id`, `/boards/:board_id/lists`, `/lists/:list_id/issues` | 200; list issues and counts only from projects they may read |
| `GET /search?group_id=` | 200; results filtered by their own access as always |
| `POST /projects/:id/issues/:iid/move` on a group board | allowed with Reporter+ in the issue's project |
| `POST/PATCH/DELETE` labels, milestones, boards, board lists of the group | 403 (visible, not changeable) |
| `PATCH/DELETE /groups/:id`, `POST /groups/:id/transfer`, `/restore` | 404 |
| `POST /groups/:id/members`, `PATCH/DELETE /groups/:id/members/:user_id` | 404 |
| `POST /groups` with this `parent_id`, `POST /projects` in its namespace | 404 |
| `/groups/:id/runners`, `/runners/reset_registration_token`, `/variables[/:key]` | 404 |
| `/groups/:id/hooks[...]`, `/groups/:id/signing_keys[...]` | 404 |
| `GET /users?exclude_group_id=` | 404 |
| Realtime `group:<id>[:<family>]` topics | not delivered (activity in hidden projects would show) |

No limited response holds a hidden project, subgroup, issue, merge request or member of a hidden project, nor a count that includes them; the group payload has no project, subgroup or member counts.
```
GET|POST /groups ; GET|PATCH|DELETE /groups/:id ; POST /groups/:id/transfer
GET    /groups/:id/subgroups|projects|members|users|labels|milestones|boards
POST|PATCH|DELETE /groups/:id/members[/:user_id]
POST /groups/:id/restore
GET /projects/counts ; GET /users/:username[/calendar|/events|/projects|/groups]
GET|POST /projects ; GET|PATCH|DELETE /projects/:id ; POST /projects/:id/restore|archive|unarchive|transfer
GET|POST|PATCH|DELETE /projects/:id/members[/:user_id] ; GET /projects/:id/users
GET|POST|DELETE /projects/:id/deploy_keys ; /deploy_tokens ; /access_tokens
POST   /projects/import                  (see "Import, mirroring and LFS (M7)")
```
Deploy keys (AUTH-8; GitLab: Settings > Repository > Deploy keys): `GET /projects/:id/deploy_keys` (Maintainer; `after`, `per_page`), `POST` `{title, key, can_push?, expires_at?}` and `DELETE /projects/:id/deploy_keys/:key_id` (Maintainer and sudo; 204). Keys are validated like user SSH keys (Ed25519, ECDSA, RSA ≥ 3072 bits); a key already registered anywhere, as a user key or another deploy key, is 409, as is an archived project. Responses are `{id, title, key_type, key, fingerprint_sha256, can_push, expires_at, last_used_at, created_at}`. A deploy key authenticates only Git over SSH (and `git-lfs-authenticate`) for its own project: read-only by default, push with `can_push`, never wikis, snippets, the API or the web UI. Pushes by a deploy key are refused on every protected branch and tag (GitLab's "Allowed to push: Deploy keys" is not offered). Behind each key is a blocked-from-login bot member (Reporter, or Developer with `can_push`) that expires with the key; deleting the key blocks the bot. `last_used_at` is updated on each SSH authentication. Creation and deletion are audited (`deploy_key.create`, `deploy_key.delete`).
```
GET    /projects/:id/import
GET|POST|PATCH|DELETE /projects/:id/mirrors[/:mid] ; POST /projects/:id/mirrors/:mid/sync
GET|PUT /projects/:id/lfs
```

### Repository
```
GET  /projects/:id/repository/tree?ref=&path=&recursive=
GET  /projects/:id/repository/files/:path?ref=        (metadata + content base64 for small files)
GET  /projects/:id/repository/files/:path/raw?ref=
GET  /projects/:id/repository/blame/:path?ref=
POST|PUT|DELETE /projects/:id/repository/files/:path   (web edit → commit; see "Repository content (M7)")
POST /projects/:id/repository/commits                  {branch, commit_message, start_branch?, actions[]}
GET  /projects/:id/templates/:type ; /templates/:type/:name   (type: issues | merge_requests)
GET  /projects/:id/repository/commits?ref=&path=&since=&until=
GET  /projects/:id/repository/commits/:sha ; /commits/:sha/diff ; /commits/:sha/statuses ; /commits/:sha/signature
POST /projects/:id/statuses/:sha                       (external commit status)
GET  /projects/:id/repository/compare?from=&to=&straight=
GET|POST|DELETE /projects/:id/repository/branches[/:name]
GET|POST|DELETE /projects/:id/repository/tags[/:name]
GET  /projects/:id/repository/archive.{zip,tar.gz}?sha=
GET  /projects/:id/repository/checksums?sha=   → SHA256SUMS of every regular file (`sha256sum -c` format; 422 when a stored file does not match its Git object ID)
GET|POST|PATCH|DELETE /projects/:id/protected_refs[/:pid]
GET|POST /projects/:id/releases ; GET|PUT|DELETE /projects/:id/releases/:tag_name ; GET /releases/permalink/latest
GET|POST /projects/:id/releases/:tag_name/assets/links ; PUT|DELETE .../assets/links/:link_id
```

### Git transport (not under /api)
```
GET  /:full_path.git/info/refs?service=git-upload-pack|git-receive-pack
POST /:full_path.git/git-upload-pack | git-receive-pack
POST /:full_path.git/info/lfs/objects/batch ; GET /:full_path.git/info/lfs/objects/:oid
PUT  /:full_path.git/info/lfs/objects/:oid/:size ; POST /:full_path.git/info/lfs/objects/verify
GET|POST /:full_path.git/info/lfs/locks ; POST /:full_path.git/info/lfs/locks/verify|/:id/unlock
SSH: git@bgit.nshub.net:full_path.git   (also git-lfs-authenticate)
Wikis and snippets (same endpoints and SSH form): /:full_path.wiki.git ; /snippets/:id.git ; /:full_path/snippets/:id.git
```

### Issues, MRs, discussions, and boards
```
GET|POST /projects/:id/issues ; GET|PATCH /projects/:id/issues/:iid ; PUT /projects/:id/issues/bulk
POST /projects/:id/issues/:iid/move|reorder
GET|POST /projects/:id/merge_requests ; GET|PATCH /projects/:id/merge_requests/:iid ; GET /projects/:id/merge_requests_statistics
GET  /groups/:id/issues ; GET /groups/:id/merge_requests ; GET /groups/:id/issues_statistics ; GET /groups/:id/merge_requests_statistics
GET  /projects/:id/merge_requests/:iid/changes?version_id=&start_version_id= ; /changes/file ; /raw_diffs ; /versions ; /commits ; /pipelines (M4)
GET  /projects/:id/merge_requests/:iid/approvals ; POST /approve?sha= ; POST /unapprove
PUT  /projects/:id/merge_requests/:iid/merge  {squash, merge_commit_message, squash_commit_message, should_remove_source_branch, sha}
GET  /projects/:id/merge_requests/:iid/closes_issues
POST /projects/:id/merge_requests/:iid/rebase
GET  /projects/:id/merge_requests/:iid/mergeability   → {checks:[{name,status,message}]}
PUT  /projects/:id/merge_requests/:iid/files_viewed
GET|POST /projects/:id/{issues|merge_requests}/:iid/discussions
POST /projects/:id/{...}/discussions/:did/notes ; PATCH|DELETE notes/:nid ; PUT discussions/:did/resolve
POST /projects/:id/merge_requests/:iid/suggestions/:note_id/apply ; POST .../suggestions/batch_apply {note_ids}
POST|DELETE /projects/:id/{...}/:iid/reactions
PUT  /projects/:id/{issues|merge_requests}/:iid/tasks ; PUT .../:iid/notes/:nid/tasks  {index, checked, expected}
POST /projects/:id/preview_markdown {text} → {html} ; GET /projects/:id/members/all?search=
POST /projects/:id/uploads?filename=  (raw body) ; GET /-/uploads/:project_id/:secret/:filename (not under /api)
GET|POST|PATCH|DELETE /projects/:id/labels ; /milestones
GET|POST /{projects|groups}/:id/boards ; GET|PUT|DELETE .../boards/:board_id
GET|POST .../boards/:board_id/lists ; PUT|DELETE .../lists/:list_id ; GET .../lists/:list_id/issues
```

### Wiki and snippets
```
GET|POST /projects/:id/wikis ; GET|PUT|DELETE /projects/:id/wikis/:slug ; GET /projects/:id/wikis/:slug/history|diff
POST /projects/:id/wikis/attachments?filename= (raw body) ; GET /projects/:id/wikis/uploads/:secret/:filename
GET|POST /snippets ; GET /snippets/all ; GET|PUT|DELETE /snippets/:id ; GET /snippets/:id/files/:ref/:file_path/raw
GET|POST /projects/:id/snippets ; GET|PUT|DELETE .../snippets/:snippet_id ; GET .../snippets/:snippet_id/files/:ref/:file_path/raw
```
See "Boards, wikis, snippets, releases and repository content (M7)" below.

### CI/CD (user-facing): see "CI/CD (M4)" below
```
GET  /projects/:id/pipelines ; POST /projects/:id/pipeline {ref, variables}
GET|DELETE /projects/:id/pipelines/:pid ; GET .../:pid/jobs ; POST .../:pid/retry|cancel
GET  /projects/:id/jobs/:jid ; .../trace?offset=&limit= ; .../artifacts ; .../artifacts/tree?path= ; .../artifacts/*path
POST /projects/:id/jobs/:jid/retry|cancel|play|erase ; POST .../artifacts/keep ; DELETE .../artifacts
GET  /projects/:id/jobs/artifacts/:ref/raw/*path?job=
GET  /projects/:id/pipelines/:pid/test_report ; .../test_report_summary ; GET /projects/:id/jobs/:jid/test_report
GET  /projects/:id/merge_requests/:iid/test_report_summary
GET  /projects/:id/merge_requests/:iid/pipelines ; POST .../merge_when_pipeline_succeeds|cancel_merge_when_pipeline_succeeds
POST /projects/:id/ci/lint {content?, ref?} ; GET|PUT /projects/:id/ci/settings
GET  /projects/:id/inherited_variables   → variables of the project's groups (names and flags only)
GET|POST /projects/:id/variables ; PUT|DELETE .../variables/:key?environment_scope= (same for /groups/:id, /admin/ci/variables)
POST /projects/:id/variables/:key/reveal?environment_scope= {password} → {value} (same for /groups/:id; session only)
GET|POST /projects/:id/pipeline_schedules ; GET|PUT|DELETE .../:sid ; POST .../:sid/play|take_ownership ; POST|DELETE .../:sid/variables[/:key]
GET|POST /projects/:id/triggers ; DELETE .../triggers/:tid ; POST /projects/:id/trigger/pipeline {token, ref, variables}
GET|POST /projects/:id/statuses/:sha
GET  /projects/:id/badges/pipeline.svg?ref=
GET  /projects/:id/runners ; /groups/:id/runners ; /runners/all ; PUT|DELETE /runners/:rid
POST /projects/:id/runners/reset_registration_token ; /groups/:id/runners/reset_registration_token ; /runners/reset_registration_token
```

### Runner protocol (`bgr_` / `bgj_` tokens): see CI_SPEC.md §5
```
POST /runner/register        {registration_token, description, tags, run_untagged, executors, max_concurrent, version, platform, architecture} → 201 {id, token}
POST /runner/verify {token} → {id} ; DELETE /runner {token} → 204
POST /runner/jobs/request    {token, last_update, executors, capacity} (long-poll ≤ 50s) → 201 job payload | 204 ; X-BiGit-Last-Update
PUT  /runner/jobs/:id        {token, state, failure_reason, exit_code, checksum} → {remote_state} + Job-Status
PUT  /runner/jobs/:id/ai_result  JOB-TOKEN (AI job token) {output, usage?, pushed?} → {task_id, status} (agent jobs only, AI_AGENTS.md §2.2)
PATCH /runner/jobs/:id/trace  JOB-TOKEN, Content-Range: bytes a-b → 202 | 416 ; Range, Job-Status, X-BiGit-Trace-Update-Interval
POST /runner/jobs/:id/artifacts?artifact_type=&artifact_format=&expire_in= (multipart `file`, JOB-TOKEN) ; GET /runner/jobs/:id/artifacts (deps)
GET|PUT /runner/cache/:project_id/:key (JOB-TOKEN)
```

### Registry and packages
```
GET  /-/registry/token?service=bigit-docker.nshub.net&scope=repository:g/p:pull,push   (Docker token auth, Basic credentials)
     → {token, access_token, expires_in, issued_at} ; 401 + WWW-Authenticate: Basic without credentials (no anonymous pulls)
GET  /internal/registry/jwks                       (public keys of the registry tokens; never routed by Caddy)
GET  /projects/:id/registry/repositories?cursor=&per_page=           (Reporter+; 404 when the registry is off)
GET|DELETE /projects/:id/registry/repositories/:rid                   (DELETE: Maintainer, audited)
GET  /projects/:id/registry/repositories/:rid/tags?cursor=<name>&per_page=   (badges: platforms, scan, signature)
GET|DELETE /projects/:id/registry/repositories/:rid/tags/:tag         (detail: config, layers, platform manifests; DELETE: Maintainer, audited)
GET|POST /projects/:id/registry/repositories/:rid/tags/:tag/scan      (POST: Developer, queues a rescan → 202)
GET  /projects/:id/registry/repositories/:rid/tags/:tag/vulnerabilities?digest=&severity=CRITICAL,HIGH&cursor=&per_page=
GET  /projects/:id/registry/repositories/:rid/tags/:tag/signatures
GET|PUT /projects/:id/registry/cleanup_policy ; POST /projects/:id/registry/cleanup_policy/dry_run   (Maintainer)
GET|PUT /projects/:id/registry/settings     {registry_enabled, require_signed_images} (GET Reporter+, PUT Maintainer, audited); answers also storage_size and quota_bytes (read-only, 0 = unlimited)
GET|POST /projects/:id/signing_keys ; DELETE /projects/:id/signing_keys/:key_id    (Maintainer, audited)
GET|POST /groups/:id/signing_keys ; DELETE /groups/:id/signing_keys/:key_id        (group Maintainer, audited)
GET|POST /admin/signing_keys ; DELETE /admin/signing_keys/:key_id                  (administrator in sudo mode)
-- OCI distribution API (registry host only, OCI error JSON, Bearer registry JWT):
GET /v2/ ; GET /v2/<name>/tags/list?n=&last= ; GET|HEAD|PUT|DELETE /v2/<name>/manifests/<tag|digest>
GET|HEAD|DELETE /v2/<name>/blobs/<digest> (Range) ; POST /v2/<name>/blobs/uploads/[?digest=|?mount=&from=]
GET|PATCH|PUT|DELETE /v2/<name>/blobs/uploads/<id> ; GET /v2/<name>/referrers/<digest>?artifactType= ; /v2/_catalog → 404
GET  /projects/:id/packages?package_type=npm|cargo|generic&package_name=&status=default|hidden|yanked&cursor=&per_page=
     → [Package] newest first (keyset on id; X-Next-Cursor/Link); hidden versions only with status=hidden   (Reporter+)
GET  /projects/:id/packages/:pkg_id → PackageDetail {…Package, metadata, readme_html, tags, files, versions, registry_url}   (Reporter+)
DELETE /projects/:id/packages/:pkg_id ; DELETE /projects/:id/packages/:pkg_id/package_files/:file_id   (Maintainer, audited)
GET  /projects/:id/packages/:pkg_id/package_files/:file_id/download   (Reporter+; attachment, nosniff, ETag = sha256)
GET|PUT /projects/:id/packages/settings  {packages_enabled} → {packages_enabled, used_bytes, files_count, quota_bytes}
     (GET Reporter+, PUT Maintainer, audited); with packages off the package pages and protocols answer 404
-- protocol endpoints (token auth only: PAT read_package/write_package or read_api/api, deploy/project token with
-- read_package/write_package, CI_JOB_TOKEN (its own project); Bearer, bare Authorization (cargo), Basic with the
-- token as password, JOB-TOKEN, PRIVATE-TOKEN, DEPLOY-TOKEN; no credential → 401, scope missing → 403,
-- hidden project → 404; Reporter reads, Developer publishes and yanks, Maintainer deprecates/unpublishes/deletes):
/api/v1/packages/npm/... and /api/v1/projects/:id/packages/npm/...   (npm registry API, errors {"error": "..."})
     GET|PUT /@scope%2fname[/-rev/:rev] ; DELETE /@scope%2fname/-rev/:rev ; GET /@scope/name/-/:file.tgz ;
     DELETE /@scope/name/-/:file.tgz/-rev/:rev ; GET /-/package/@scope%2fname/dist-tags ;
     PUT|DELETE /-/package/@scope%2fname/dist-tags/:tag ; GET /-/whoami ; GET /-/ping
/api/v1/packages/cargo/:namespace_path/index/config.json|1/a|2/ab|3/a/abc|ab/cd/abcd   (sparse index, ETag)
/api/v1/packages/cargo/:namespace_path/api/v1/crates/new (PUT) | ?q=&per_page= (GET) | :name/:version/download (GET)
     | :name/:version/yank (DELETE) | :name/:version/unyank (PUT)   (errors {"errors":[{"detail": "..."}]})
PUT|GET|HEAD /api/v1/projects/:id/packages/generic/:name/:version/:file[?status=hidden][&select=package_file]
     PUT → 201 {message, package_id, package_file_id, file_name, size, file_sha256} (or the PackageFile with
     select=package_file); 409 when the version already has that file; 413 over the size cap or quota;
     GET :version=latest → newest by SemVer. Problem+json errors.
```

### Webhooks, search, and admin
```
GET|POST /projects/:id/hooks ; GET|PATCH|DELETE /projects/:id/hooks/:hid   (same under /groups/:id/hooks)
POST .../hooks/:hid/test/:trigger ; GET .../hooks/:hid/deliveries[/:did] ; POST .../deliveries/:did/redeliver
GET  /search?scope=projects|issues|merge_requests|users|blobs&search=&project_id=&group_id=&page=&per_page=
GET|PUT|DELETE /admin/telegram             {token} on PUT; the token is never returned
GET|PUT /admin/settings/outbound_requests
GET|POST /admin/users ; GET|PATCH|DELETE /admin/users/:id ; POST /admin/users/:id/block|unblock|reset_2fa|impersonate|resend_invite
GET|PUT /admin/settings ; GET /admin/audit_events?actor=&action=&from=&to=&format=csv|json
GET  /admin/health ; GET /admin/jobs ; POST /admin/jobs/:id/retry
GET  /admin/ci/pipelines ; GET /admin/ci/jobs
POST /admin/registry/gc ; GET /admin/runners
```

`GET /admin/health` (admin + sudo) → `{audit_chain:{status,checked_at,events_checked,broken_events,first_broken_id}}`, where `status` is `ok`, `broken` or `unknown`: the last audit chain verification (worker, at most every 23 h, or `bigit-admin audit-verify`). `GET /admin/jobs` and `POST /admin/jobs/:id/retry` are not built yet.

**Admin user management** (ADM-1; administrator in sudo mode, session only; anonymous and signed-in non-administrators get 404, an administrator outside the sudo window 403, a read-only impersonation session 404 on reads and 403 on writes; GitLab CE `lib/api/users.rb` and `Users::DestroyService` are the reference):

- `GET /admin/users` → `[AdminUser]` `{id, username, email, name, is_admin, state, totp_enabled, two_factor_enabled, is_bot, avatar_path, created_at, last_sign_in_at}`. Query: `search` (1–64 characters, case-insensitive prefix of the username, name or email), `username` (exact, case-insensitive), `state` (`active`, `blocked`, `pending`), `admins=true`, `two_factor` (`enabled`: an authenticator app or a passkey; `disabled`), `bots=true` (bot accounts only; people otherwise), `order_by=id` (creation order, the only keyset order), `sort` (`desc` default, `asc`), `cursor` (id of the last row), `per_page` (1–100, default 20). Unknown parameters and other values → 400. Next page in `Link`/`X-Next-Cursor`.
- `GET /admin/users/:id` → `AdminUserDetail`: the `AdminUser` profile fields plus `is_ghost`, `last_activity_at` (last request of the user's own sessions), `passkeys`, `ssh_keys`, `gpg_keys`, `personal_access_tokens` (active; counts only), `invitation_expires_at` (pending accounts), `memberships` (direct group and project memberships `{source_type, source_id, full_path, name, access_level, expires_at}` by path, at most 100, `memberships_truncated`), and `deletion_blockers` (`{kind: group|project, id, full_path}`: groups the user is the only active Owner of, directly or through an ancestor, and projects in the personal namespace).
- `PATCH /admin/users/:id` `{name?, username?, email?, is_admin?}` → 200 `AdminUserDetail`. Unknown fields → 422 (as on every JSON body); nothing to change or an invalid value → 400; the username follows the invitation rules (reserved names include `ghost` and `new`) and renames the personal namespace; an email set here counts as confirmed (GitLab's skip-confirmation): every session ends, open password-reset, email-change and invitation links stop working, the previous primary stays a verified secondary address, and the previous and new addresses are notified. 409: an administrator removing their own administrator access, the last active administrator, a bot account (bots, `bigit-bot` and the ghost are never edited or made administrators), a username or email in use, or a personal namespace that holds projects. Granting or removing administrator access is audited `user.admin_granted`/`user.admin_revoked` and emailed to the user; removing it ends the user's sudo window and every impersonation session they started. Other changes are audited `user.updated` with `{fields: [...]}` (names only).
- `DELETE /admin/users/:id` `{confirm: "<username>"}` → 204. 400 when `confirm` differs from the username (422 for other fields); 409 for yourself, the last active administrator, a bot account, or when `deletion_blockers` is not empty. Contributions move to the Ghost User and credentials go (DATA_MODEL.md, "Deleting a user"); audited `user.deleted` `{username}`; the username and email become free.
- `POST /admin/users/:id/resend_invite` → 204: a new single-use invitation for a pending account; earlier links expire. 404 when the account is not pending.
- `POST /admin/users/:id/block` answers 409 for the last active administrator (and 400 for yourself, as before).
- The last-administrator rule locks the active administrator rows in one transaction with the write, so two administrators demoting, blocking or deleting each other at the same moment cannot both succeed. Account writes (edit, delete, resend, block, unblock, reset 2FA) are limited to 300 per hour per administrator and address.
- Not offered: GitLab's `deactivate`/`activate` (BGit has no deactivated state), projects limit and can-create-group (no such columns), and the EE Auditor and External access levels.

### AI assist (see AI_AGENTS.md; "AI assist (M8)" below)
```
GET  /projects/:id/ai/settings ; PUT /projects/:id/ai/settings
POST /projects/:id/ai/tasks ; GET /projects/:id/ai/tasks[/:task_id]
GET  /projects/:id/ai/tasks/:task_id/log
POST /projects/:id/ai/tasks/:task_id/cancel|retry
GET  /projects/:id/ai/chat_options
GET|POST /projects/:id/ai/chats ; GET|PATCH|DELETE /projects/:id/ai/chats/:chat_id
POST /projects/:id/ai/preview
POST /projects/:id/ai/chats/:chat_id/messages
GET|PUT /admin/ai/settings ; GET /admin/ai/usage?days=
PUT  /runner/jobs/:id/ai_result   (JOB-TOKEN: the AI job token)
PUT  /runner/jobs/:id/ai_usage ; GET /runner/jobs/:id/ai_attachments/:file_id
```

### Internal (Unix socket / internal network only, never routed by Caddy)
```
POST /internal/hooks/pre-receive | post-receive
GET  /internal/registry/jwks       (registry token keys; the registry runs in the server process, so there is no events endpoint)
POST /internal/ssh/authorize      (if SSH ever moves out of process)
```

## Webhook payloads
JSON bodies are shaped close to GitLab's (`object_kind`, `project`, `user`, `object_attributes`, `changes`) so that existing integrations work. Headers, signatures and delivery rules: see "Webhooks (M6)".

### Public instance metadata
- GET `/-/health` returns 200 with `{"status":"ok"}` after startup migrations and pool initialization. It reports liveness only.
- GET `/api/v1/openapi.json` returns the OpenAPI 3.1 document. Neither endpoint discloses account, repository, or infrastructure data.

### Repository conventions (M2)

Commits (`GET /commits`, `/commits/:sha`, blame ranges, compare, merge request commits and wiki page history) carry `author_user` and `committer_user`: the active account that owns `author_email` / `committer_email` as a **verified** address (primary or secondary), as a `UserRef`, or `null`. GitLab CE resolves commit authors the same way (`Commit#author`, by confirmed email). One batched lookup per response, never per commit. They are always `null` for anonymous viewers, unverified addresses never match, and no email address beyond the one already in the commit is returned. Commits created through the API answer with both `null`.

Compare follows GitLab: with `straight=false` (the default) the diffs run from `merge_base(from, to)` to `to` (a three-dot comparison, as the new merge request page shows), with `straight=true` from `from` to `to`. `commits` are always `from..to`. The response carries `merge_base_sha` (null when `straight=true` or when the refs share no history; the diff then starts at `from`). Limits are unchanged (100 files, 2 MiB of patch text, 100 commits).

Project selectors accept a numeric ID or a URL-encoded full path. Encode file paths and ref names as one segment. The repository defaults to the project default branch. Private repositories require Reporter to read. Internal repositories allow authenticated reads. Developers can update unprotected refs, Maintainers manage protection rules, and archived projects are read-only. Hidden repositories return 404.

- Tree, blame, commit, branch, tag and protection lists return arrays with the standard cursor headers. The tree uses `kind` values tree, blob or commit and an octal mode. A file response carries base64 content for files up to 1 MiB and null content otherwise. The raw endpoint returns bytes.
- Branch and tag creation accepts `{name,ref_name}` with an existing starting revision. Ref responses contain name, target SHA, protected and default. Delete returns 204. Commit signatures use verified, unverified, unknown_key or bad.
- Protection creation and PATCH take a complete Protection record. Push and merge levels use 0 for nobody or 30, 40, 50 for Developer, Maintainer, Owner. Each matching rule must allow the change. Required approvals and code-owner requirements prevent direct pushes. The generated RepositoryApi defines the data types.
- The internal pre-receive and post-receive routes are available only over the local Unix socket. Both take `{project_id,user_id,updates:[{old_sha,new_sha,ref_name}]}` with a per-push Bearer credential and respond with `{allowed,message}`. They are omitted from the public schema.

`GET /projects/:id/repository/tree/commits?ref=&path=&cursor=&per_page=` (Reporter+, like `tree`) lists `{path, commit_id, title, committed_at}`: the last commit of each entry of the same directory page, at most 25 per request (default 25). `GET /projects/:id/repository/summary` returns `{commit_count, branch_count, tag_count, repository_size, readme, license, changelog, contributing, ci_config, created_at}` for the default branch; the file fields are paths or null.

Project creation supports optional initialize_with_readme, gitignore (Rust, Node or Python), and license (MIT or Apache-2.0). Project.default_branch identifies the primary branch. RepositoryFile.rendered_html contains sanitized Markdown when applicable. GET /projects/:id/languages maps language names to percentages of recognized source bytes at the default ref.

GET and POST /projects/:id/access_tokens and /projects/:id/deploy_tokens use the personal token request and response schema with a 100-character name limit and repository, registry or package scopes. DELETE appends /:token_id. All require an Owner in sudo mode. Project and deploy credentials are scoped to the issuing project and independent of the issuer's memberships.

GET /api/v1/ssh_host_key is public. It returns `{fingerprint}` with the SHA256 fingerprint of the active Ed25519 host key for `/-/ssh-help`.

## Personal profile

GET /user also returns theme, locale and avatar_path. PATCH /user accepts any subset of name, theme (system, light, dark), locale (BCP 47 formatting preference) and at most one of avatar_png, avatar_gif or remove_avatar (two of them: 400). It returns User.
- `avatar_png`: a base64 PNG still, at most 512 KiB and 512 px per side. The server fully decodes it and re-encodes the pixels as a new PNG, so metadata and ancillary chunks are dropped; animated PNGs are rejected.
- `avatar_gif`: a base64 GIF, which may be animated. Limits, checked before and while decoding: at most 2 MiB encoded (413 above; the request body limit for this route is 3 MiB), a logical screen of at most 512 × 512, at most 120 frames, at most 64 × 512 × 512 frame pixels in total, at most 60 s per loop (delays under 20 ms count, and are stored, as 20 ms), every frame inside the canvas, no data after the trailer, and an 8 s decoding budget on a blocking thread; anything else refused is 400. The server composites every frame on the canvas (disposal applied) and writes a new looping GIF from the pixels plus a PNG of the first frame, so no original bytes, comments or application extensions survive. A single-frame GIF is stored as a PNG.
- Any signed-in user can fetch a user's avatar at /-/avatars/:id (as in GitLab, avatars appear in member lists and activity): `image/gif` for an animated avatar, `image/png` otherwise; `?still=1` always returns the PNG still (first frame), with its own ETag (`"<version>-s"`). Anonymous requests get 401 and users without an avatar 404. The avatar_path carries a ?v= content version (of the GIF when animated); responses use `Cache-Control: private, max-age=3600`, an ETag (If-None-Match returns 304), `nosniff`, and `Content-Security-Policy: default-src 'none'; sandbox`. Only `v` and `still` are accepted as query parameters (400 otherwise).

POST /user/email accepts {email} in sudo mode. POST /user/email/confirm accepts {token} from the emailed link in the requesting user's authenticated session. Both return 204 on acceptance. An address already used by any account also gets 204, but nothing is stored or sent. A new request replaces the pending one. Confirmation expires in 30 minutes, is single use, and returns 404 for an unknown, expired, replaced or foreign token. On success the old primary address stays as a verified secondary address, every other session of the user is revoked, and the previous address is notified. The link uses /-/profile/account#confirm_email=TOKEN.

PUT /user/password accepts {current_password, new_password} and returns 204. The current password is verified in the request itself with the same constant-time Argon2id check as sign-in; that verification is the re-authentication SECURITY.md §2 requires, so no separate sudo step is needed. The new password follows the reset and invitation policy (12–128 characters, not on the bundled breached-password list) and must differ from the current one. Errors: 400 when the new password is rejected by the policy or equals the current one, 403 when the current password is wrong (also counted towards the account soft-lock), for read-only impersonation sessions and during forced 2FA enrollment, 429 when rate limited. On success, in one transaction, the new hash is stored, every other session is revoked, pending password reset links are spent, the current session is rotated (new session and CSRF cookies, the absolute expiry is kept; read GET /csrf again), the change is audited as `password.change`, and a security email is sent.

GET /user/notification_settings takes optional source_type (project or group) and source_id. PUT takes the same optional fields and level (watch, participating, mention, disabled, or global for inheritance on a specific resource). Both return Notifications. The account default is participating. Security messages always remain enabled.

### Notifications and realtime events (M3)
These routes come from the generated NotificationApi.

**Subscriptions.** `GET /projects/:id/(issues|merge_requests)/:iid/subscription` returns `{subscribed}`; `POST .../subscribe` and `POST .../unsubscribe` set it and return the same shape (GitLab returns the whole issue; BGit returns only the flag). Anyone who can read the issue or merge request may use them (issues: Guest, or the author or an assignee for confidential issues; merge requests: Reporter); everyone else gets 404. Tokens need `read_api` for GET and `api` for POST. Toggles count against the per-user `edit` bucket. Without an explicit choice a user is subscribed while they participate (author, assignee, reviewer, commenter or mentioned). A subscription sends every notification about the target whatever the level, including `disabled`; an explicit unsubscribe stops everything except being mentioned again.

**MCP server.** `POST /mcp` is MCP's Streamable HTTP transport without sessions or streams: one JSON-RPC message per request, answered with JSON (202 for notifications; GET is 405). Methods: `initialize`, `ping`, `tools/list`, `tools/call`. It accepts only MCP tokens (`Authorization: Bearer bgm_…`), which no other route accepts: 401 for a missing, unknown, expired or revoked token or an inactive owner, 403 from an address that is not on the token's allowlist or with a foreign `Origin`, 429 above 600 requests per minute and token. Each tool is one operation of this API, made as the token's owner, if the token has the tool's permission; `tools/list` shows only those. `GET /user/mcp` returns `{url, current_ip, available_permissions: [{key, group, label, write}], tokens: [{id, name, token_prefix, permissions, access, allowed_ips, expires_at, last_used_at, last_used_ip}]}`. `POST /user/mcp/tokens {name, permissions, access?, allowed_ips, expires_at}` returns `{id, token}` once (`expires_at` is RFC 3339, at most 365 days ahead, 400 otherwise; omitted or null creates a token that never expires, listed with `expires_at: null`); `PUT /user/mcp/tokens/:id {name, permissions, access?, allowed_ips}` and `DELETE` return 204. At least one permission and one address are required; IPv4 blocks wider than `/8` and IPv6 blocks wider than `/32` are refused (400). At most 50 live tokens per user (409).

MCP token `access` contains both `project_ids` and `group_ids`. Each is independently `null` for all current and future resources the owner can see, or a list of up to 5,000 distinct positive IDs. An empty list allows none. Use the paginated `GET /projects` and `GET /groups` lists for choices. An unavailable selection returns 404. Omitting `access` or sending `access: null` defaults to all on creation and preserves both selections on update. To restore all, send `{"access":{"project_ids":null,"group_ids":null}}` with the other required fields. Selecting a group gives no additional project or subgroup access.

**Telegram.** `GET /user/telegram` returns `{bot_username, account, available_events}`: `bot_username` is null until an administrator sets up a bot, `account` is null or `{username, name, connected_at, reachable, events, scope}`, and `available_events` lists every `{key, group, label}`. `PUT` takes `{events, scope}` (the complete list of events that are on; `scope` is `own` or `projects`) and returns the same document: 400 for an unknown event or scope, 404 without a connected account. `POST .../link` returns `{url, expires_at}`, a single-use `https://t.me/<bot>?start=<token>` link valid for 10 minutes that replaces an earlier one (404 without a bot; 10 per 15 minutes). `POST .../test` queues a test message (204; 404 when no reachable account is connected; 10 per 15 minutes). `DELETE` disconnects (204, also when nothing was connected). All are session-only, like the other notification settings. `GET /admin/telegram` (administrator in sudo mode, as are the next two) returns `{username, connected_accounts}`; `PUT {token}` checks the token with Telegram before storing it (400 when Telegram refuses it, 502 when Telegram cannot be reached); `DELETE` removes the bot.

**Overrides.** `GET /user/notification_settings/overrides?cursor=&per_page=` (signed-in session, like the other notification settings) lists `[{source_type, source_id, level, name, full_path}]` for every group and project whose level is not `global`, ordered by `(source_type, source_id)` with keyset pagination (`X-Next-Cursor` is `group:<id>` or `project:<id>`). Groups and projects the user can no longer read are left out.

**Emails.** Notification emails have a plain-text and an HTML part (`bigit_mail::template`) and are sent from the worker to the verified primary address of active, non-bot users who can read the target when the email is sent. Recipients follow GitLab: participants at `participating` and `watch`, project and group members with `watch`, subscribers, and directly involved users (mentioned, newly assigned, review requested) at any level but `disabled`; never the user who made the change. Events: new issue or merge request, new comment (including diff comments), new mentions in an edited description, reassignment, review requested, close, reopen, merge, approve, unapprove and new commits pushed to a merge request. Headers: `Message-ID`/`In-Reply-To`/`References` thread every email about an issue or merge request under its first one; `List-Id: <path.to.project.<project id>.<host>>`; `X-BiGit-Project`, `X-BiGit-Project-Id`, `X-BiGit-Project-Path`, `X-BiGit-Issue-ID`/`-IID` or `X-BiGit-MergeRequest-ID`/`-IID`, `X-BiGit-NotificationReason` (`assigned`, `review_requested`, `mentioned`, `subscribed`, absent otherwise); `Auto-Submitted: auto-generated`, `Precedence: bulk`, `X-Auto-Response-Suppress: All`; and `List-Unsubscribe: <https://…/api/v1/notifications/unsubscribe/TOKEN>` with `List-Unsubscribe-Post: List-Unsubscribe=One-Click` (RFC 8058).

**One-click unsubscribe.** `POST /notifications/unsubscribe/:token` needs no session, cookie, Origin or CSRF token (mail programs post it unattended), which makes it the one route outside the policy extractor. The token is the credential: sealed with the instance master key (XChaCha20-Poly1305, purpose-bound), naming one user and one issue or merge request, valid for 60 days. It answers 204 for any valid token (also when repeated or when the target is gone) and unsubscribes that user from that target only; unknown, altered or expired tokens get 404. 60 requests per client address and hour, then 429.

**Event stream.** `GET /-/events/stream?topics=` takes 1–50 comma-separated topics: `issue:<id>` and `mr:<id>` (database ids, not iids) and `todos` (the caller's own to-do count). Only a signed-in browser session is accepted (no tokens): 401 otherwise, 400 for a malformed or unsupported topic, 429 beyond 10 open streams per user or 50 per client address, 503 while the server shuts down. Topics the caller cannot read are accepted and stay silent, exactly like targets that do not exist. Access is checked again for every event, and a stream whose session ends (sign-out, revocation, expiry, blocked account) is closed within 30 seconds. Streams end after 30 minutes; the browser's `EventSource` reconnects on its own. Responses carry `Cache-Control: no-store`, `X-Accel-Buffering: no` and are never compressed. Events:
- `ready` `{"topics":[…]}` first, echoing the requested topics (with `retry: 5000`).
- `update` `{"topic":"issue:123","change":"updated|notes|reactions|approvals|versions|count"}`: something changed and was committed. Refetch it: `updated` → the issue or merge request; `notes` → its discussions; `reactions` → award emoji; `approvals` → `/approvals`; `versions` → versions, commits and changes; `count` → `GET /todos` count; `pipelines` (merge requests only) → a pipeline of the head commit was created or changed status: refetch `/pipelines`, `/mergeability` and `/test_report_summary`.
- `resync` `{}`: events may have been lost (the client was too slow, or the server lost its database listener). Refetch everything shown.
- Comment lines every 20 seconds keep the connection open.
There is no `Last-Event-ID` replay: after any reconnect, refetch what is on screen.

**Page areas (live updates).** The stream also accepts area topics, which tell an open page that one of the lists or settings it shows changed. They carry no content: `update` is `{"topic":"project:42:issues","change":"updated"}` and the page refetches what it shows of that area. A burst of changes to one area within 150 ms is one event.

| Topic | Who may follow it (same rule as the page) | Published when |
|---|---|---|
| `project:<id>` | project read (Guest, or any signed-in user on internal) | the project, its members, labels, milestones change |
| `project:<id>:repository` | Reporter, or internal | any ref change (HTTP and SSH pushes, web edits, merges, branch and tag API, pull mirrors, imports), default branch, protected refs |
| `project:<id>:issues` | issues enabled and readable | issues, assignees, labels on issues, boards, milestones; a confidential issue only for users who may see it |
| `project:<id>:merge_requests` | merge requests readable (Reporter, or internal) | merge requests (also of forks targeting the project), assignees, reviewers, labels |
| `project:<id>:pipelines` | CI readable (Reporter, or internal) | pipelines and jobs created or changing status (not AI task pipelines), commit statuses, schedules |
| `project:<id>:releases`, `:wiki`, `:snippets` | the feature's read rule | releases, their links and milestones; wiki pages (written through the API, the web editor or a wiki push); project snippets (a private snippet only for users who may see it) |
| `project:<id>:registry`, `:packages` | the feature's read rule | image repositories, tags, scans, signatures and their checks, cleanup policies; packages, files, tags |
| `project:<id>:ai_tasks` | AI tasks readable (Reporter) | AI tasks created or changing status (each task only for users who may see it) |
| `project:<id>:webhooks`, `:mirrors`, `:settings` | Maintainer | webhooks and their deliveries; mirrors and their updates; CI/CD variables, trigger tokens, deploy keys, project access tokens, protected refs |
| `project:<id>:import` | Reporter | the import's status, stage and counts |
| `project:<id>:runners` | Maintainer with CI enabled | project runners and group runners above it: registered, changed, contacted (at most once a minute) or removed |
| `group:<id>` | group read (Guest; not limited visibility) | the group, its subgroups and projects as listed, members, labels, milestones |
| `group:<id>:issues`, `:merge_requests`, `:registry` | group read (Guest; not limited visibility) | the same changes in any project below the group, with the same per-item checks |
| `group:<id>:settings` | Maintainer | group CI/CD variables |
| `group:<id>:runners`, `:webhooks` | Owner | group runners; group webhooks and their deliveries |
| `user:<id>` | that user only | their projects and groups dashboards (membership and listed project or group changes), account, emails, SSH and GPG keys, tokens, sessions, passkeys, notification settings |
| `instance:explore` | any signed-in user | internal projects, groups and snippets |
| `instance:admin` | administrators | users, projects, groups, settings, invitations, the audit log |
| `instance:runners` | administrators and Maintainers of any project or group | instance runners |

Area topics the caller may not follow are accepted and stay silent like other topics. Access is checked again for every event; a caller who lost access to an area stops getting its events for the rest of the stream. Besides the per-user and per-address caps, one session may open at most 300 streams per minute (429 beyond; every page with other topics reopens its tab's stream). A runner going offline (no contact for 2 hours) produces no event.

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
- **Group statistics.** `GET /groups/:id/issues_statistics` takes the group list's filters (not `state`, `order_by`, `sort`, `cursor` or `per_page`: 400) and returns `{all, opened, closed}` over exactly the issues the caller's group list shows. Groups need Guest+ or limited visibility (404 otherwise; see "Limited group visibility").
- **Group list.** `GET /groups/:id/issues` takes the same filters, sorting and paging and lists the issues of every project in the group and its subgroups that the caller can read (issue tracker enabled; confidential issues only where the caller is Reporter+, the author or an assignee). Groups need Guest+ or limited visibility (404 otherwise; see "Limited group visibility"). Created order pages by issue id (`X-Next-Cursor` is the last id); updated order uses the same `key-id` cursor as the project list. Each page reads at most one page of rows per visible project.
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
- `GET /todos?state=pending|snoozed|done` returns only to-dos whose target the user can still read (personal to-dos always), keyset paged by id. `pending` leaves out snoozed to-dos, `snoozed` lists pending ones snoozed into the future. Filters: `project_id` (the target's project or a personal to-do's linked project), `author_id`, `action` (`assigned`, `mentioned`, `directly_addressed`, `review_requested`, `approval_required`, `build_failed`, `marked`, `unmergeable`, `personal`), `type` (`issue`, `mr`, `personal`); `sort=created_desc` (default) or `created_asc`. Unknown values are 400.
- A `Todo` carries `updated_at` and `snoozed_until`; `project` and `target` are null for a personal to-do (its `project` is the linked project while the caller can read it). Personal to-dos also carry `title`, `description` (plain text) and `due_date`.
- **Personal to-dos** (beyond GitLab, see DECISIONS.md): `POST /todos {title, description?, due_date?, project_id?}` creates one for the caller (201, rate-limited like other edits): title 1–255 characters (trimmed), notes at most 10 000 bytes, `due_date` `YYYY-MM-DD`, `project_id` a project the caller can read (else 404). `PATCH /todos/:id {title?, description?, due_date?, project_id?}` changes one (`""` clears notes or the date, `project_id: 0` removes the link); `DELETE /todos/:id` deletes it (204). Both answer 404 for someone else's to-do and 400 for one of the caller's issue or merge request to-dos.
- `POST /todos/bulk {ids, action, snoozed_until?}` applies `done`, `restore`, `snooze` (needs `snoozed_until`, RFC 3339, in the future and at most 366 days ahead) or `unsnooze` to 1–100 of the caller's to-dos and returns `{updated}`; ids of other users' to-dos are ignored. Done and restored to-dos lose their snooze; only pending ones can be snoozed.
- `POST /todos/:id/done` returns 204, or 404 if the to-do belongs to someone else.
- `POST /todos/:id/restore` moves a done to-do back to pending; same responses as `done`.
- `POST /todos/mark_all_done` marks every pending, not snoozed to-do as done and returns 204.
- `GET /projects/:id/(issues|merge_requests)/:iid/todo` returns `{pending}`: whether the caller has a pending to-do for it. `POST` adds one (`marked`) unless one is pending, `DELETE` marks the caller's pending ones as done; both return the same shape. Any reader of the target.
- To-dos are created when a user is assigned or asked for a review, and when a user who can read the issue is mentioned, also by themselves. A failed pipeline of an open merge request's head commit creates `build_failed` for its author and for the user whose automatic merge waits for it (a later passing pipeline of that commit resolves it); an automatic merge that fails creates `unmergeable` for the same people. Their `author` is the recipient. A mention on the first line of the text counts as directly addressed. Commenting on or updating an issue marks the actor's pending to-dos for that issue as done.

Editor support:
- `GET /markdown/image?url=` serves a remote image of rendered Markdown (the renderer writes these addresses): any signed-in user, `http` addresses are fetched over `https`, public hosts only, at most 5 MiB, `image/png`, `jpeg`, `gif`, `webp` or `svg+xml` by content, cached privately for an hour. 400 for anything but an http(s) address, 404 for every failure, 3600 requests per hour per user (429).
- **Rendered Markdown** (every `*_html` field and `RepositoryFile.rendered_html`) shows raw HTML from an allowlist: text formatting, headings, lists, tables, `details`, `img` with `width`, `height` and `align`, `a`, and `align` on blocks. Other HTML elements disappear; a name that is no HTML element (`<remote>`) stays visible as text. In repository files, relative links open the file's or directory's page at the same ref, relative images load from the raw endpoint, and headings have `user-content-` ids.
- `POST /projects/:id/preview_markdown {text}` renders Markdown (at most 100 KiB) exactly as stored text would render for the caller: references link only to items the caller can read. Any reader of the project.
- `GET /projects/:id/members/inherited` and `GET /groups/:id/members/inherited` list the active people whose role comes from an ancestor group: `[{user_id, username, name, avatar_path, access_level, source: {id, name, full_path}}]`, each once with the highest inherited role and the nearest group that grants it, keyset paged by user ID. People whose direct role is at least as high are left out (they are in `/members`). Readable by whoever can read `/members`.
- `GET /projects/:id/members/all?search=&cursor=&per_page=` lists active users with direct or inherited (ancestor group) membership and their highest `access_level`, ordered by user ID with keyset pagination. Any reader of the project.
- `GET /todos/count` returns `{pending}`: pending, not snoozed to-dos (personal ones, and those whose target the caller can still read), counted up to 1000.
- `PUT .../tasks {index, checked, expected}` on an issue or merge request description, or on a note, checks or unchecks the `index`-th task item. `expected` is the full text the client toggled; if the stored text differs the request returns 409 (compare-and-set in the database). A missing item returns 422. Descriptions need the right to update the issue or merge request (a system note is written); notes need the author or Maintainer and higher.
- Issues, merge requests and notes carry `award_emoji: [{name, count, user_reacted}]`, loaded set-based for the whole page.

Rate limits (per user, per hour; `RateLimit-*` headers report the bucket's real limit, 429 with `Retry-After` when exhausted): issue creation 300, note creation 600, merge request creation 120, uploads 200, reactions 600, previews and task toggles 1200. Authentication and credential buckets stay at 10 per 15 minutes.

## Merge requests (M3)

These routes come from the generated MergeRequestApi (`/projects/:id/merge_requests/...`). Access:
- **Reading** needs Reporter or higher (any signed-in user on an internal project) and merge requests enabled; otherwise every route returns 404. Archived projects are read-only (409).
- **Creating** needs Developer (push access). Source and target are branches of the same project. An open merge request for the same pair returns 409; a source with nothing to merge or unrelated history returns 422.
- **Editing** title, description, draft, target branch and close/reopen: the author (Reporter+) or Developer+. Labels, assignees, reviewers (at most 20, Reporter+ members) and milestone: Developer+. Forbidden fields are rejected with 403, never ignored.
- **Commenting**: any reader. Resolving threads: the author or Developer+. Notes are edited and deleted by their author or Maintainer+.
- **Approving**: Developer+ other than the author; `?sha=` must match the current head (409). Approvals are reset on push when the project's `reset_approvals_on_push` is set.
- **Merging** needs the target branch's merge access level (Developer+ without a protection rule). Personal access tokens need `read_api` for GET and `api` otherwise.

Listing filters: `state` (opened, closed, merged, locked, all), `labels`, `milestone`, `author_id`, `author_username`, `assignee_id`, `assignee_username`, `reviewer_id`, `reviewer_username` (`None`/`Any` allowed for the ids; an id and a username for the same role must agree, and `None`/`Any` with a username is 400), `draft`, `source_branch`, `target_branch`, `search`; `order_by` created_at|updated_at, `sort`, keyset `cursor` and `per_page` (≤100). A username that matches nobody gives an empty list.

Statistics: `GET /projects/:id/merge_requests_statistics` takes the same filters (not `state`, `order_by`, `sort`, `cursor` or `per_page`: 400) and returns `{all, opened, merged, closed}`; `opened` includes merge requests being merged (`locked`). Same access as the list. `GET /groups/:id/merge_requests_statistics` does the same over the group list (every project in the group and its subgroups whose merge requests the caller can read; Guest+ on the group, 404 otherwise).

Group list: `GET /groups/:id/merge_requests` takes the list's filters, sorting and paging and lists the merge requests of every project in the group and its subgroups whose merge requests the caller can read (Reporter+, or any signed-in user on an internal project). Groups need Guest+ or limited visibility (404 otherwise; see "Limited group visibility"). Created order pages by merge request id; updated order by `key-id`.

Versions and diffs:
- Every push to the source branch records a version `{head_commit_sha, base_commit_sha, start_commit_sha, commits_count}` and re-traces diff thread positions onto it; threads whose line left the diff become `outdated`.
- `GET /changes?version_id=&start_version_id=` returns `{diff_refs, files:[{old_path,new_path,status,hunks:[{lines:[{type,old_line,new_line,text,line_code}]}],viewed,collapsed,too_large,...}]}`; files beyond the response budget are `collapsed` and fetched with `GET /changes/file?old_path=&new_path=&version_id=`. `GET /raw_diffs` returns the unified diff as text/plain (10 MiB cap). `PUT /files_viewed {files:[{path,viewed}]}` (≤100).
- Multi-line comments: a position may carry `line_range: {start, end}` where each end is `{line_code, type (new|old|null), old_line, new_line}`. `end` must be the anchored line, `start` must be a line of the same file's diff at or before it, and the range spans at most 1000 lines (400 otherwise). The range is traced with the position on every push and dropped when its start leaves the diff.
- `POST /discussions {body, position?}`: a position `{base_sha,start_sha,head_sha,old_path,new_path,old_line,new_line}` must name an existing version and a line of its diff (400 otherwise). Notes return `position` (traced to the latest version) and, once applied, `suggestion_applied_at`; discussions return `outdated`.

Mergeability and merge:
- `GET /mergeability` returns `{checks:[{name,status,message}], mergeable, detailed_merge_status, user_can_merge, merge_method, squash_option, sha, conflicts, default_merge_commit_message, default_squash_commit_message}`. Checks: `not_open`, `draft_status`, `commits_status`, `conflict`, `need_rebase` (fast-forward only), `discussions_not_resolved`, `not_approved`, `ci_must_pass` (with "Pipelines must succeed"), `code_owner_approval`. The conflict check (merge-tree) is cached per (target head, source head).
- `PUT /merge {sha?, squash?, merge_commit_message?, squash_commit_message?, should_remove_source_branch?}`: a stale `sha`, a merge in progress or an already merged request returns 409; failing checks return 422. The ref moves through the protected-branch policy with merge semantics (merge access level, approvals count toward `required_approvals`, signed-commit rules verify every source commit; the merge or squash commit BGit writes is exempt) and a compare-and-swap update, so of two simultaneous merges one wins and the other gets 409. Merge commit, squash (one commit authored by the merge request author) or fast-forward follow the project's `merge_method` and `squash_option`. Merging into the default branch closes the issues in `GET /closes_issues` (from `Closes #`-style keywords in the description and commit messages) that the merger may close.
- `POST /rebase` (Developer+) rebases the source onto the target through the push policy and returns `{sha, rebased}`; conflicts return 409.
- `POST /suggestions/:note_id/apply {commit_message?}` and `POST /suggestions/batch_apply {note_ids, commit_message?}` (Developer+) write one commit to the source branch (author: the suggestion author, committer: the applier). Applied or outdated suggestions, or lines that changed since, return 409.

Uploads:
- `POST /projects/:id/uploads?filename=` takes the raw file as the request body (any project reader, ≤10 MiB, 413 above). The type is sniffed from the bytes, never from the name. Returns `{alt, url, full_path, markdown, size}`.
- `GET /-/uploads/:project_id/:secret/:filename` checks that the caller can read the project first (404 otherwise). PNG, JPEG, GIF and WebP are served inline; everything else as an attachment, always with `nosniff` and a sandbox CSP.

## CI/CD (M4)
These routes come from the generated CiApi (`crates/bigit-server/src/pipelines.rs`).

**Who may do what** (GitLab roles; hidden projects, projects with CI disabled, and resources of other projects answer 404):

| Action | Minimum |
|---|---|
| Read pipelines, jobs, traces, artifacts, MR pipelines, schedules, commit statuses, badge | Reporter (any signed-in user on an internal project) |
| Run a pipeline, retry, cancel, play a manual job, create a schedule or play it, write a commit status, CI lint | Developer, and on a protected ref the right to push or merge there |
| Edit or delete a schedule, schedule variables | the schedule's owner, or Maintainer |
| Keep a job's artifacts | Developer |
| Erase a job, delete a job's artifacts, take ownership of a schedule, triggers, project variables and runners, CI settings, project registration token | Maintainer |
| Group variables | group Maintainer |
| Group runners and registration token | group Owner |
| Delete a pipeline | Owner |
| Instance CI summaries, runners, variables and registration token | administrator in sudo mode |
| "Merge when pipeline succeeds" | the same as merging |

**Admin CI/CD.** `GET /admin/ci/pipelines` and `GET /admin/ci/jobs` return read-only summaries across all non-deleted projects, including private projects and retried jobs. AI tasks are separate. Both take `status`, `cursor` (exclusive ID from `X-Next-Cursor`), and `per_page` (1–100, default 20), newest first. Each row has `id, project_path, can_read, ref, sha, status, created_at, duration` (seconds). Pipelines add `source, warnings`. Jobs add `pipeline_id, name, stage, allow_failure, runner_id, runner_description`. Only link to details when `can_read` is true. Project permissions still apply to details, logs and artifacts.

`GET /runners/all` alone includes `running_jobs`, the count of assigned jobs still running, independent of connectivity and pause state. Use `after` with `X-Next-Cursor` to continue.

**Pipelines.** Lists are newest first with keyset pagination (`before=<id>`, `per_page` ≤ 100) and filters `status`, `ref`, `sha`, `source`, `username` (the user who started it). List items and `GET .../pipelines/:pid` carry `stages` (`name`, `position`, `status`, and `warnings`: the stage passed but a job allowed to fail failed in it, GitLab's "passed with warnings"). `POST /projects/:id/pipeline` returns 201, or 400 when the configuration creates no pipeline for the ref. A configuration error still creates a pipeline with status `failed` and `yaml_errors`. Run-time variables (≤50) are sealed with the pipeline and never returned. Pushes queue pipeline creation (one per project, sha, ref and source). `[ci skip]` or `[skip ci]` in the commit message, or `git push -o ci.skip`, creates a pipeline with status `skipped` and no jobs (projects without CI configuration get none). `git push -o ci.variable="KEY=VALUE"` adds run-time variables to the push's pipelines (at most 50; invalid keys, values over 10 000 bytes and other options are ignored, never failing the push); they are sealed while queued. Configuration-error and skipped pipelines finish like any other: BGit's commit status, the pipeline email, merge request refresh. Pipelines also carry `queued_duration` (seconds until the first job started), `coverage` (average of the current jobs' coverage) and `commit_title`. Deleting a pipeline that is still pending or running is 409.

**Jobs.** `GET /projects/:id/jobs` lists the jobs of every pipeline (AI tasks excluded), newest first, with `scope[]=` status filters (repeatable), `before=<job id>` and `per_page` ≤ 100; `X-Next-Cursor` names the next `before`. `GET /projects/:id/artifacts` takes the same parameters and lists only jobs that still have artifacts (GitLab's Build > Artifacts page). Both need Reporter. `include_retried=true` lists retried jobs too. `retry` returns 201 with the new job; retrying a job already retried is 409. `cancel` on a running job asks its runner to stop: the job stays `running` until the runner reports, then becomes `canceled`. `play` starts a manual job as the caller (GitLab's `job_variables_attributes` is not accepted: 400; see DECISIONS.md). `erase` removes the trace and artifacts (409 while the job runs). The trace is read in UTF-8-safe slices (`offset`, `limit` ≤ 1 MiB) and reports `size`, `next_offset`, `complete` and `truncated` (more than 16 MiB were produced). `artifacts` streams the zip as an attachment; `artifacts/tree?path=` lists one directory of the archive from its central directory (nothing is extracted; 422 for an unreadable archive). `artifacts/*path` streams one file out of the archive (stored or deflated; never extracted to disk; capped at the size the archive declares and CRC-checked) with the upload serving headers: an attachment unless the content sniffs as a safe raster image, `nosniff`, a sandboxing CSP, `private, no-store`; 400 for an unsafe or directory path, 404 for a missing entry. `GET /projects/:id/jobs/artifacts/:ref/raw/*path?job=name` serves the same from the job named `job` in the newest successful pipeline of `ref` (URL-encode `/` in the ref). `POST .../artifacts/keep` (Developer) clears the expiry and returns the job; `DELETE .../artifacts` (Maintainer, 204, audited) removes the archive and reports but keeps the log. Jobs carry `artifacts` (`[{file_type: archive|junit, file_format, size, filename, expire_at}]`), `artifacts_expire_at`, `queued_duration`, `user` (`{id, username, name, avatar_path}`, as do pipeline `user`, schedule `owner` and trigger token `owner`), `playable`, `retryable`, `cancelable`, and `runner.tag_list`; `coverage` is parsed from the log with the job's `coverage` regex when it finishes (last match, 0–100).

**Test reports.** `artifacts:reports:junit` uploads are parsed when they arrive (XML without DTD processing: entities other than the predefined ones are never expanded, so XXE and entity expansion are inert; at most 64 MiB inflated over at most 100 files). Totals are kept for every case; failed and errored cases are kept with their name, class name, file, time, message (≤ 4 KiB) and output (≤ 16 KiB), at most 1000 per job. An unreadable report is kept as a `suite_error`; the job's status never changes. `GET .../pipelines/:pid/test_report` returns `{total_time, total_count, success_count, failed_count, skipped_count, error_count, test_suites}`; suites group the current jobs by name (`rspec 1/3` and `rspec 2/3` form `rspec`) and list only failed and errored `test_cases` (`truncated` when more exist). `.../test_report_summary` returns `{total: {time, count, success, failed, skipped, error, suite_error}, test_suites: [{name, …_count, total_time, build_ids, suite_error}]}`. `GET .../jobs/:jid/test_report` returns one job's suite (404 without a report). `GET .../merge_requests/:iid/test_report_summary` compares the newest pipeline of the head commit with the newest finished branch pipeline of the target branch: `{status: parsed|not_found, head_pipeline_id, base_pipeline_id, total, new_failures (≤ 100), new_failures_count, existing_failures_count, resolved_failures_count}`; cases match by suite, class name and name. All test report reads need Reporter.

**Variables.** Lists and changes never answer with a value. `POST /projects/:id/variables/:key/reveal?environment_scope=` and `POST /groups/:id/variables/:key/reveal?environment_scope=` `{password}` return `{value}` to a Maintainer who gives their own current password in that request, every time: sudo mode is neither needed nor enough, and tokens (API, MCP) are not accepted. Refusals carry the codes of `POST /auth/sudo` (`wrong_password` 401, `account_locked`, `rate_limited` and `busy` 429 with `Retry-After`); 60 attempts per person and address in 15 minutes, and wrong passwords count towards the account's soft lock. Each reveal is audited as `ci_variable.reveal` with the key, never the value. Instance variables cannot be revealed. Keys match `[A-Za-z0-9_]{1,255}`; values ≤ 10 000 bytes. A masked value must be at least 8 characters from the maskable set. Protected variables are only given to jobs on protected refs. `environment_scope` defaults to `*` and selects among same-key variables; instance variables have only `*`. A duplicate key and scope is 409. Changes are audited without values. Lists have 100 entries per page; `X-Next-Cursor` names the next `after`. `GET /projects/:id/inherited_variables` (project Maintainer, no group role needed) lists the variables of every group above the project with `group_path` and `can_reveal` (the caller is a Maintainer of that group, so its reveal endpoint answers them), read-only and without values; `after`, 100 per page, `X-Next-Cursor`. Instance variables are not listed.

**Runners.** `GET /runners/all` (administrator in sudo mode) lists every runner, instance, group and project, with filters `type` (`instance_type`, `group_type`, `project_type`), `status` (`online`, `offline`, `never_contacted`), `paused` and `tag_list` (comma-separated; runners having all of them); 400 for other values. Runner tokens (`bgr_`) and registration tokens (`bgrt_`) are shown once and stored as hashes. A registration token is valid for 30 days and resetting it revokes the previous one. `access_level: ref_protected` limits a runner to protected refs. `maximum_timeout` (600–2 592 000 s, 0 clears it) caps job timeouts.

**Schedules.** Five-field cron and an IANA time zone (400 otherwise). A due schedule fires once per slot as its owner; if the owner can no longer run pipelines on the ref, the schedule is deactivated with `deactivated_reason`. Schedule variable values are write-only.

**Triggers.** Trigger tokens (`bgtt_`) are shown once. `POST /projects/:id/trigger/pipeline` is authenticated by the token alone (no session): it creates a `trigger` pipeline as the token's owner with the owner's current permissions, and answers 404 for an unknown token (60 requests per project and minute).

**Commit statuses.** `state` is `pending|running|success|failed|canceled|skipped`; `name` defaults to `default` (`bigit-ci` is reserved for BGit's own pipeline status); `target_url` must be http(s). Posting the same `(sha, ref, name)` again updates it.

**Badge.** `GET /projects/:id/badges/pipeline.svg?ref=` returns the newest pipeline status of the ref (default branch by default) as escaped SVG, `private, max-age=30`; private projects answer 404 to anyone who cannot read them.

**Merge requests.** Merge request responses carry `merge_when_pipeline_succeeds` (bool), `merge_user` (who set it, or who merged; `UserRef` or null) and `head_pipeline` (`{id, iid, status, ref, sha}` of the newest pipeline of the head commit, or null). With "Pipelines must succeed" (`only_allow_merge_if_pipeline_succeeds`) the merge check `ci_must_pass` requires the newest pipeline of the head commit to have succeeded, or to have been skipped when `allow_merge_on_skipped_pipeline` is set; "merge when pipeline succeeds" merges on the same condition. `merge_when_pipeline_succeeds` (204) needs the right to merge, an open merge request whose other checks pass (422 otherwise) and an unfinished pipeline for the head (409 otherwise). When that pipeline succeeds, the merge runs as the user who set it, with every check evaluated again; if it fails the automatic merge is canceled. A push to the source branch cancels it too. Each change adds a system note and an audit event.

**Events.** The event stream also accepts `pipeline:<id>` (`updated`, `jobs`), `job:<id>` (`updated`, `trace`) and `project:<id>:pipelines` (a page area, change `updated`: a pipeline or job of the project was created or changed status; refetch the pipeline list), with the same per-event authorization (Reporter on the project or any signed-in user on an internal one, CI enabled; AI task pipelines are not announced). Merge request topics get `pipelines` when a pipeline of the head commit is created or changes status.

**Pipeline emails.** When a pipeline fails, the user who started it gets a plain-text email (project, ref, short SHA, commit title, pipeline link, the failed jobs with stage and link, who triggered it; no log content); when a pipeline succeeds after the previous finished pipeline of the same ref failed, a "fixed" email. Only at notification level `participating` or `watch`, for an active, verified account that can still read the project's pipelines when the email is sent.

## Webhooks (M6)
These routes come from the generated IntegrationsApi (`crates/bigit-server/src/integrations.rs`). Sending is done by the worker (`crates/bigit-worker/src/webhooks.rs`).

**Who may do what** (hidden projects and groups, and hooks or deliveries of another scope, answer 404):

| Action | Minimum |
|---|---|
| Project hooks: list, create, read, edit, delete, test, delivery log, redeliver | project Maintainer (writes are 409 on an archived project) |
| Group hooks (fire for every project in the group and its subgroups) | group Owner |
| `GET`/`PUT /admin/settings/outbound_requests` | administrator in sudo mode (anonymous: 404; signed-in non-admin: 404; admin without sudo: 403) |

- **Hook fields:** `url`, `token` (required on create, 8–256 characters without control characters, write-only: it is never returned), `name`, `description`, the event booleans `push_events` (default true), `tag_push_events`, `issues_events`, `confidential_issues_events`, `merge_requests_events`, `note_events`, `confidential_note_events`, `pipeline_events`, `job_events`, `push_events_branch_filter` with `branch_filter_strategy` (`wildcard` default, `regex`, `all_branches`), and `active`. Responses add `project_id` or `group_id`, `alert_status` (`executable`, `temporarily_disabled`, `disabled`), `disabled_until`, `recent_failures` and timestamps. At most 100 hooks per project or group (409). Lists use `?after=<id>&per_page=`.
- **URLs:** `http` or `https`, no user info, at most 2048 bytes; the fragment is dropped. Loopback, private, link-local, CGNAT, multicast, reserved and IPv4-mapped addresses, `localhost`, `*.localhost` and single-label names, ports below 1024 other than 80 and 443, and plain `http` are refused with 400, unless the destination is on the outbound allowlist. Names are not resolved when a hook is saved: they are resolved and checked at every delivery (so DNS rebinding does not help), where plain `http` or a refused address fails as `blocked`. Every redirect is checked the same way.
- **Outbound allowlist:** `{"outbound_local_requests_allowlist": ["10.0.0.5", "10.1.0.0/16", "hooks.internal", "hooks.internal:8080", "*.corp.example"]}`, at most 1000 entries, merged with `BIGIT__OUTBOUND_ALLOWLIST` (comma-separated). An entry allows that destination over plain HTTP and on any port. Unspecified, multicast and broadcast addresses can never be allowed; link-local addresses (including the `169.254.169.254` metadata service) only if an entry names them. Changes are audited (`admin.outbound_requests`).
- **Events:** `push_events` (`object_kind: push`; up to 20 commits, oldest first, with `added`/`modified`/`removed`, and `total_commits_count`), `tag_push_events`, `issues_events` and `confidential_issues_events` (`issue`; actions `open`, `close`, `reopen`, `update`, with `changes: {field: {previous, current}}`), `merge_requests_events` (`merge_request`; `open`, `close`, `reopen`, `update`, `approved`, `unapproved`, `merge`; `oldrev` on a push), `note_events` and `confidential_note_events` (`note`, on issues and merge requests), `pipeline_events` (`pipeline`, on every status change) and `job_events` (`build`). Confidential issues, and notes on them, raise only the `confidential_*` event. User emails are `[REDACTED]`. The branch filter applies to push events only.
- **Request:** `POST` with `Content-Type: application/json`, `User-Agent: BiGit-Webhook/<version>`, and:
  - `X-BiGit-Event`: `Push Hook`, `Tag Push Hook`, `Issue Hook`, `Confidential Issue Hook`, `Merge Request Hook`, `Note Hook`, `Confidential Note Hook`, `Pipeline Hook`, `Job Hook`.
  - `X-BiGit-Delivery`: a UUID, the same for every retry and redelivery of one event (use it to deduplicate).
  - `X-BiGit-Webhook-Id`, and `X-BiGit-Timestamp` (Unix seconds of this attempt).
  - `X-BiGit-Signature: sha256=<hex HMAC-SHA256(token, raw body)>`.
  - `X-BiGit-Signature-V2: t=<timestamp>,sha256=<hex HMAC-SHA256(token, "<timestamp>.<delivery uuid>.<raw body>")>`. Receivers should prefer V2 and reject timestamps more than five minutes old, which stops replays. Compare signatures in constant time.
- **Delivery:** 5 s connect and 10 s total timeout (including redirects and the body), at most 5 redirects (each re-checked), TLS verified against Mozilla's roots plus `BIGIT__WEBHOOK_CA_FILE`. A 2xx answer succeeds. Timeouts, DNS, connection, TLS and protocol errors, 408, 429 and 5xx are retried 3 times after 1 minute, 10 minutes and 1 hour (4 attempts, each a new log row with `trigger: retry`); other 4xx answers and blocked destinations are not retried. At most 120 deliveries per hook per minute (the rest are logged `rate_limited` and retried); bodies are capped at 4 MiB (`payload_too_large`).
- **Failure handling** (as GitLab): 4 consecutive failed deliveries pause the hook for 1 minute, doubling per further failure up to 1 day (`temporarily_disabled`); 40 disable it until it is saved (`disabled`). Paused and disabled hooks are skipped. Saving the hook or a successful test resets the count.
- **Delivery log:** `GET .../deliveries?before=<id>&per_page=` (newest first) returns `{id, hook_id, delivery_uuid, event, event_name, trigger (event|retry|redelivery|test), attempt, status (pending|succeeded|failed), url, response_status, error_class, duration_ms, created_at, delivered_at}`. `GET .../deliveries/:did` adds `request_headers` (signatures shown as `[REDACTED]`), `request_body`, `response_headers` and `response_body` (first 16 KiB). A destination reached only through the outbound allowlist is internal (`bigit_core::net::target::public_destination`): its response body is never stored, so `response_body` is null, and `response_headers` keeps only `content-type`, `content-length` and `date`; `response_body` is also null when nothing answered. Rows are kept for 7 days. `error_class` is one of `blocked`, `invalid_url`, `dns`, `connect`, `tls`, `timeout`, `too_many_redirects`, `protocol`, `http_status`, `rate_limited`, `payload_too_large`, `hook_disabled`, `hook_paused`.
- **Test and redeliver:** `POST .../test/:trigger` (an event field such as `push_events`) builds a payload from the newest matching object (the default branch head for pushes) and queues it with `trigger: test`; it answers 201 with the pending delivery, or 400 when there is nothing to send. Tests are sent to paused and inactive hooks and do not count as failures. `POST .../deliveries/:did/redeliver` queues the same body and delivery UUID again (409 while pending). Both share a limit of 60 per user per hour.
- Creating, editing and deleting a hook is audited (`webhook.create`, `webhook.update` with the changed field names, `webhook.delete`) without the token.

## Search (M6)
`GET /api/v1/search?scope=&search=` searches what the caller can read (sign-in required; anonymous callers get 404). It is rate limited to 1800 requests per user per hour, and answers 503 when the index is not available.

- **Scopes:** `projects`, `issues`, `merge_requests`, `users` and `blobs` (code on each project's default branch; `code` is accepted as an alias). The response is `{scope, projects, issues, merge_requests, users, blobs, page, per_page, next_page}` with only the list for the scope filled.
- **Narrowing:** `project_id` (id or full path) or `group_id` (id or full path, including subgroups); a project or group the caller cannot see is 404.
- **Query:** words (matched whole, case-insensitive; code also matches the parts of `camelCase` and `snake_case` identifiers) and `"quoted phrases"`, all of which must match. For `blobs`: `filename:`, `path:` (a directory prefix), `extension:` and `lang:` filters, each negatable with a leading `-`. At most 256 characters and 32 terms; `*` and `?` wildcards and regular expressions are refused (400).
- **Paging:** `page` (from 1) and `per_page` (default 20, at most 100); at most 1000 results deep (`page × per_page`; deeper is 400). `next_page` is set when more results may follow.
- **Access:** private projects and their issues and merge requests need membership (direct or through an ancestor group); internal ones are readable by every signed-in user. Confidential issues need Reporter or authorship or assignment, and merge requests and code need Reporter (anyone on an internal project). Only active users are listed. The index is filtered by the caller's access, and every returned page is re-checked in Postgres, so a change of access applies at once.
- **Code results:** `{project_id, project_path, path, filename, ref, blob_id, startline, lines: [{number, text, highlights: [[start, end]]}], web_url}`, at most 12 lines in up to 3 chunks with one line of context. Highlight offsets are UTF-16 code units, end exclusive. Files over 1 MiB, binary or non-UTF-8 files, minified files, lock files and vendored directories (`node_modules/`, `vendor/`, …) are not indexed, nor more than 50 000 files or 512 MiB per project.

## Boards, wikis, snippets, releases and repository content (M7)
All paths are under `/api/v1`. Hidden projects, groups, boards, pages and snippets are 404; a visible resource the caller may not change is 403; changes to an archived project are 409.

### Issue boards (ISS-5)
- **Boards:** a project or group has any number of boards (`{id, name, project_id|group_id, hide_backlog_list, hide_closed_list, lists}`), created with `POST .../boards {name}` (none exist until then). Anyone who can read the project's issues (Guest+ in a group, or limited visibility) reads boards; Reporter+ creates, renames and deletes boards and lists. Group boards show issues of every project in the group and its subgroups that the caller can read.
- **Lists:** every board has a `backlog` list (open issues without any of the board's list labels) and a `closed` list, with label lists between them: `{id, board_id, list_type: backlog|label|closed, label, position, issues_count}` (only label lists have a label and position). `POST .../lists {label_id}` appends a label list; `PUT .../lists/:list_id {position}` moves a list (others shift). A group board's labels come from the group or its ancestors.
- **Issues in a list:** `GET .../lists/:list_id/issues` with the issue list filters (`labels`, `milestone`, `assignee_id`/`assignee_username`, `author_id`/`author_username`, `search`, `confidential`), keyset paged with `cursor` (opaque) and `per_page`; confidential issues follow the issue list rules.
- **Ordering:** issues have a `relative_position` shared by every project under the same top-level group (a sparse `bigint`, gap 1024); lists and boards order by it ascending, unpositioned issues last, then newest first.
- **Move:** `POST /projects/:id/issues/:iid/move {board_id, from_list_id?, to_list_id?, move_before_id?, move_after_id?}` swaps the `from` list's label for the `to` list's (moving to the closed list closes the issue, out of it reopens it; the backlog has no label) and positions the issue between the neighbours (issue ids as rendered in the target list: `move_before_id` is the issue above). Without neighbours the position is unchanged. Neighbours that are not adjacent are 409 (reload and retry). Reporter+.
- **Reorder:** `PUT /projects/:id/issues/:iid/reorder {move_before_id?, move_after_id?}` only repositions. Positions are rebalanced automatically when a gap runs out.
- **Realtime:** board changes publish `board:<id>:updated` on the `board` channel to readers of the board.

### Wikis (WIKI-1)
- **Storage:** each project wiki is its own Git repository (branch `main`), created on first write. Pages are `<slug>.md` files. A slug is the title with whitespace runs turned into `-`; `/` separates directories (at most 20 levels and 1024 bytes; segments may not start or end with `.`, contain spaces or any of `\ : * ? " < > | # % [ ]`, the first may not be `uploads`, and the last may not end in `.md`). The title of `guide/getting-started` is `getting started`; `home` is the start page and `_sidebar` the sidebar.
- **Pages:** `GET /wikis` lists `{slug, title, format}`; `GET /wikis/:slug?render_html=&version=` adds `content`, `rendered_html` and `last_commit_sha` (`version` is a commit). `POST /wikis {title, content, format?, message?}` (format `markdown` only) creates the page at the slug of its title (409 if taken); `PUT /wikis/:slug {title?, content?, message?, last_commit_sha?}` edits, and a changed title renames (moves) the page; `last_commit_sha` older than the page's last change is 409. `DELETE` removes the page. URL-encode slugs with `/` as `%2F`.
- **History and diff:** `GET /wikis/:slug/history?cursor=&per_page=` lists the page's commits; `GET /wikis/:slug/diff?from=&to=` returns `{from, to, diff}` (unified diff of the page between two commits).
- **Links:** `[[Page]]`, `[[Text|Page]]` and relative links resolve to wiki pages; `uploads/<secret>/<name>` links resolve to attachments.
- **Attachments:** `POST /wikis/attachments?filename=` with the raw file as body (at most 10 MiB) commits `uploads/<32 hex>/<name>` and returns `{file_name, file_path, branch, link: {url, markdown}}`; they are served by `GET /wikis/uploads/:secret/:filename` with the upload headers (images inline, everything else as an attachment, `nosniff`).
- **Access:** readers of the project (Guest+, any signed-in user on an internal project) read an enabled wiki; Developers+ edit it. `wiki_enabled = false` hides everything (404). Writes are limited to 600 per user per hour.
- **Git:** `/<project>.wiki.git` over HTTP and SSH with the same read and write rules (passwords and personal access tokens only). Pushes may only create or fast-forward `main`; every file must be a page or attachment (regular files, at most 10 MiB, 10 000 entries).

### Snippets (SNIP-1)
- **Shape:** `{id, title, description, description_html, visibility (private|internal), author, project_id, files: [{path, raw_url}], head_sha, repository_path, http_url_to_repo, ssh_url_to_repo, created_at, updated_at}`. `repository_path` is the clone path relative to the instance (`/snippets/<id>.git` or `/<project>/snippets/<id>.git`); `http_url_to_repo` and `ssh_url_to_repo` are the full clone URLs, built like a project's from the external URL and the SSH host and port (never from the request). One to ten files, each a single file name (no directories) of at most 1 MiB; descriptions are Markdown up to 100 KiB.
- **Personal:** `GET /snippets` (the caller's), `GET /snippets/all` (personal snippets the caller can read; `author_id` keeps one person's), keyset paged with `cursor` (the last id) and `per_page`. `POST /snippets {title, description?, visibility?, files: [{file_path, content}]}`. Signed-in users only; private ones are visible to their author only, internal ones to every signed-in user. Only the author edits or deletes.
- **Project:** `GET|POST /projects/:id/snippets`, `GET|PUT|DELETE /projects/:id/snippets/:snippet_id`. Readable by project members (Guest+); on an internal project, internal snippets are readable by every signed-in user. Reporter+ creates; the author or a Maintainer+ edits and deletes. `snippets_enabled = false` hides them (404).
- **Update:** `PUT {title?, description?, visibility?, files?: [{action: create|update|delete|move, file_path, previous_path?, content?}]}`; file changes are one commit, and a result without files is 400.
- **Raw files:** `GET .../files/:ref/:file_path/raw` (`ref` is `main` or a commit id) answers UTF-8 text as `text/plain; charset=utf-8` and anything else as `application/octet-stream` attachments, always with `X-Content-Type-Options: nosniff` and a sandboxing CSP; never as HTML.
- **Limits:** 120 snippet creations and 600 updates per user per hour.
- **Git:** `/snippets/<id>.git` and `/<project>/snippets/<id>.git` over HTTP and SSH (passwords and personal access tokens only); readers fetch, the author (or a project Maintainer+) pushes `main` only, fast-forward, with the same file rules. A push updates the snippet's file list.

### Releases (REPO-10)
- **Shape:** `{tag_name, name, description, description_html, created_at, released_at, upcoming_release, author, commit_id, milestones, assets: {count, sources: [{format, url}], links: [{id, name, url, link_type}]}}`, newest `released_at` first, keyset paged.
- **Access:** reading needs repository access (Reporter+, any signed-in user on an internal project). Developers+ create, edit and delete releases; on a protected tag the caller also needs the tag's push access level.
- **Create:** `POST /releases {tag_name, ref?, name?, description?, released_at?, milestones?: [title], assets?: {links: [...]}}`. A missing tag is created from `ref` (lightweight tag) with the same policy as pushing it; one release per tag (409). `released_at` in the future marks an upcoming release.
- **Links:** `GET|POST /releases/:tag_name/assets/links`, `PUT|DELETE .../links/:link_id`; `{name, url, link_type: other|runbook|image|package}`, `http(s)` URLs without credentials, at most 2048 characters and 50 links per release. `GET /releases/permalink/latest` is the newest non-upcoming release.

### Repository content (REPO-9) and templates (ISS-6)
- **Commits:** `POST /repository/commits {branch, commit_message, start_branch?, actions: [{action: create|update|delete|move|chmod, file_path, previous_path?, content?, encoding?: text|base64, last_commit_id?, execute_filemode?}]}` (at most 100 actions, 10 MiB per file) commits as the caller and moves the branch with the protected-branch rules of a push (409 when the branch moved or `last_commit_id` is stale). `start_branch` creates `branch` from another branch.
- **Files:** `POST|PUT|DELETE /repository/files/:path` with `{branch, commit_message, start_branch?, content, encoding?, last_commit_id?}` are one-action commits answering `{file_path, branch, commit_id}`. Developer+ (or the protected-branch push level).
- **Templates:** `GET /templates/issues|merge_requests` lists `{key, name}` from `.bigit/issue_templates/*.md` and `.bigit/merge_request_templates/*.md` on the default branch (`.gitlab/…` too; `.bigit` wins); `GET /templates/:type/:name` returns `{name, content}`.
## Import, mirroring and LFS (M7)
These routes come from the generated RemotesApi (`crates/bigit-server/src/remotes.rs`). The Git LFS protocol is served next to Git smart HTTP and follows the Git LFS API specification instead.

**Who may do what** (hidden projects answer 404; writes on an archived project answer 409):

| Action | Minimum |
|---|---|
| `POST /projects/import`, `POST /projects` with `import_url` | may create projects in the namespace (group Maintainer); 30 imports per user per hour, at most 3 waiting or running per user (429) |
| `GET /projects/:id/import` | project Reporter (or any signed-in user on an internal project) |
| Mirrors: list, read, create, edit, delete, sync | project Maintainer (anonymous and no access: 404; lower roles: 403) |
| `GET /projects/:id/lfs` / `PUT` | Reporter / Maintainer (audited `project.lfs_settings`) |
| LFS batch `download`, object `GET`, lock list | read access to the repository over Git |
| LFS batch `upload`, object `PUT`, `verify`, lock create, lock verify, unlock | write access (Developer) |
| Force unlock of another user's lock | Maintainer |

### Import (REPO-7)
- `POST /projects/import` takes `{source, url, source_project?, username?, password?, name, path, namespace_id, visibility}` and answers `{project, import}`. `source` is `url` (any Git repository over HTTPS), `github` (a GitHub repository by URL; the same as `url`) or `gitlab`. For `gitlab`, `url` is the instance (for example `https://gitlab.example.com`), `source_project` is the project's full path or numeric ID, and `password` a personal access token with `read_api` and `read_repository` (sent as `Authorization: Bearer`). `username` defaults to `oauth2` for the repository clone. Credentials are write-only: sealed per import, used only by the importer, and deleted when the import ends.
- `POST /projects` also accepts `import_url` (a public repository; no credentials, not combinable with the README, `.gitignore` or license options).
- The project is created at once with an empty repository. `GET /projects/:id/import` answers `{project_id, import_source, import_url, source_project, import_status (scheduled|started|finished|failed), import_stage (repository|labels|milestones|issues|merge_requests|done), import_error, stats, created_at, started_at, finished_at}`, or 404 for a project that was not imported. `import_error` is a fixed message; nothing the source says is shown. `stats` counts `branches`, `labels`, `milestones`, `issues`, `merge_requests`, `notes` and `skipped_*`.
- URLs: `https` (plain `http` only for allowlisted destinations), no credentials, query or fragment, no private or local destination unless on the outbound allowlist (as for webhooks; 400 otherwise). The clone is checked again when it runs (see Mirroring).
- The repository stage fetches branches and tags (for GitLab also `refs/merge-requests/*/head`) and sets the default branch from the source's `HEAD`. A repository larger than `BIGIT__MIRROR__MAX_BYTES` (default 2 GiB) fails. GitLab: the API's `http_url_to_repo` must be on the instance's host.
- GitLab stages: labels (commas in names become spaces; colors must be `#rrggbb`, else a default), milestones (number, state, dates), issues (number, title, description, state, `closed_at`, confidential, due date, milestone, labels, assignees, timestamps, and comments in their threads; system notes are skipped), merge requests of the project itself (number, branches, state `opened`/`closed`/`merged`, draft, head, base and start commits, merge commit, timestamps, labels, assignees, comments). Merge requests from forks or whose commits are missing are skipped and counted. Users are mapped only when the importing user is an active instance administrator, and only by the source user's public email against an active BGit user's verified primary email (never by username); a non-admin's import attributes everything to the importing user. Anything by an unmapped user is attributed to the importing user with ``*Created by: `name` (imported from GitLab)*`` appended to the text (code-formatted, so it mentions no one). Assignees are kept only when mapped and at least Reporter in the target project. Timestamps later than the import are clamped to the import time. Imported Markdown is rendered by the sanitizing renderer like any other content. Limits per import: 1000 labels, 1000 milestones, 10 000 issues, 10 000 merge requests, 2000 comments per issue or merge request, 100 KiB per text (longer text is cut).
- Retries: a `429` from the source waits for `Retry-After` (at most 60 s), `5xx` and connection errors back off; a run that still fails is retried later (up to 5 attempts, from 2 minutes doubling). An import resumes at its stage and never creates an entity twice. 401/403/404 from the source fail at once.

### Mirroring (REPO-8)
- Mirror fields: `{id, project_id, direction (pull|push), url, auth_method (none|password), credentials_set, enabled, only_protected_branches, keep_divergent_refs, mirror_overwrites_diverged_branches, mirror_trigger_builds, interval_minutes (5–1440, default 30), update_status (none|scheduled|started|finished|failed), last_error, last_update_started_at, last_update_at, last_successful_update_at, next_run_at, created_at}`. Create with `{direction, url, auth_method?, username?, password?, ...flags}`; `username` and `password` are write-only (never returned or logged; the audit log records only the URL and method). Changing the URL or method needs the credentials again (400).
- At most one pull mirror (409) and ten push mirrors (422) per project. URLs as for imports; SSH remotes are not supported.
- `POST .../mirrors/:mid/sync` answers 202, 409 when the mirror is disabled, and 429 with `Retry-After` within 60 seconds of the previous request (also 60 syncs per user per hour).
- Runs: on the interval, after every push (push mirrors), and on sync. One run per project at a time; no mirror runs while the project is being imported. A failed run is retried after the interval doubled per consecutive failure (at most 1 day).
- Pull mirrors fetch into a private namespace and then update the project's branches and tags in one atomic step: new refs are created, branches fast-forwarded; a branch or tag that diverged is left alone and reported in `last_error`, unless `mirror_overwrites_diverged_branches`, which also deletes refs that are gone upstream (never the default branch). Protected branch rules are not applied to mirror updates. The update is recorded as a push by the mirror's creator (who must still have write access): activity, merge request refresh, webhooks, search, push mirrors, and pipelines only with `mirror_trigger_builds`.
- Push mirrors push `refs/heads/*` and `refs/tags/*`, forced and pruned unless `keep_divergent_refs` (then rejected refs are reported). `only_protected_branches` limits both directions to refs matching protected branch and tag rules.
- `last_error` is one of a fixed set of messages (`the remote URL is not allowed`, `authentication failed`, `repository not found`, `the remote answered with a redirect, which is not followed`, `could not connect to the remote`, `TLS verification failed`, `the operation timed out`, `the remote repository exceeds the size limit`, `the Git operation failed`, `N ref(s) diverged and were not updated: ...`, `the mirror's creator can no longer write to the project`).

### Git LFS (REPO-6)
- `GET /projects/:id/lfs` answers `{lfs_enabled, objects_count, storage_size, max_object_size, storage_limit}`; `PUT` takes `{lfs_enabled}`. With LFS off, the LFS API answers 404 `Git LFS is not enabled on this project`.
- **Credentials:** those of Git over HTTP (Basic with a password when the user has no 2FA, a personal access token with `api`, `read_repository` or `write_repository`, a deploy or project token, or a CI job token as `gitlab-ci-token`, which is read-only), or `Authorization: RemoteAuth <token>` from the batch response or SSH. Without credentials the answer is 401 with `LFS-Authenticate: Basic realm="BGit"`. Responses are `application/vnd.git-lfs+json`; errors are `{message}`.
- **Batch:** `POST .git/info/lfs/objects/batch` with `{operation: download|upload, transfers?, objects: [{oid, size}], hash_algo?}`. Only the `basic` adapter (422 otherwise) and `sha256` (409 otherwise); at most 1000 objects (413). Per object: `error {code: 404}` for a download of an object the project does not have, `422` for an invalid oid or size or a size above `BIGIT__LFS__MAX_OBJECT_SIZE` (default 5 GiB). An upload that would exceed the project's `BIGIT__LFS__PROJECT_LIMIT` (default 10 GiB) answers 507. Objects the project already has need no upload action. Actions carry `header.Authorization: RemoteAuth <token>` and `expires_in`: the token is sealed with the instance key, names the project, the user and the operation, and lasts 30 minutes.
- **Transfer:** `PUT .../objects/:oid/:size` streams the body (a `Content-Length` other than the size is 400); the SHA-256 is checked while streaming (422 on mismatch) and the size must match (400). `GET .../objects/:oid` supports a single `Range`. `POST .../objects/verify` with `{oid, size}` answers 200 when the project has the object, 404 otherwise.
- Objects are stored once (content addressed) and linked to each project that uploaded them; a project can only download objects linked to it, and linking needs the full upload, so knowing an oid gives nothing. Usage (`objects_count`, `storage_size`) counts linked objects.
- **Locks:** `POST .../locks` `{path}` → 201 `{lock: {id, path, locked_at, owner: {name}}}`, 409 `{lock, message}` when the path is locked. `GET .../locks?path=&id=&cursor=&limit=` (limit 1–100, default 100) → `{locks, next_cursor?}`. `POST .../locks/verify` `{cursor?, limit?}` → `{ours, theirs, next_cursor?}`. `POST .../locks/:id/unlock` `{force?}`: the owner, or a Maintainer with `force`.
- **SSH:** `git-lfs-authenticate <path> download|upload` answers `{href, header: {Authorization: "RemoteAuth <token>"}, expires_in}` for a key whose user can read (download) or write (upload) the project. `git-lfs-transfer` is not supported (clients fall back to HTTPS).

## AI assist (M8)
All under `/api/v1`, `{id}` is a project id or URL-encoded path. Hidden projects and
tasks are 404. Contract: `crates/bigit-server/src/ai_api.rs` (utoipa).

| Endpoint | Minimum role | Notes |
|---|---|---|
| `GET /projects/:id/ai/settings` | Reporter | `ProjectAiSettings`: `enabled`, `available`, `backend`, `effective_backend`, `backends`, `auto_review`, `kinds`, `daily_limit`, `user_daily_limit`, `can_chat` (the viewer may write in the AI chat), `site_url`, `deploy_jobs`, `deploy_default`, `preview_available` (the instance has a preview host) |
| `PUT /projects/:id/ai/settings` | Maintainer | `UpdateProjectAiSettings` (omitted fields unchanged; `backend: ""`, `site_url: ""` and limit `0` clear; `deploy_jobs` at most 10 names; 400 for a site address BGit may not reach or that is its own); 409 when archived; audited `project.ai_settings` |
| `POST /projects/:id/ai/tasks` | Developer | `CreateAiTask` (`kind`, `target_type`, `target_id`, `backend?`, `instructions?`, `apply?`, `source_branch?`, `target_branch?`, `from_ref?`, `to_ref?`, `content?`, `from?`, `vulnerability_id?`) → 201 `AiTask`. 403 when AI is off, paused or the kind not allowed; 409 archived project or the task's `ai/` branch busy; 422 target not eligible (closed or confidential issue, job not failed); 429 quota, concurrency or rate limit |
| `GET /projects/:id/ai/tasks` | Reporter | `?status=&target_type=&target_id=&cursor=&per_page=` (≤ 100, keyset on id), newest first; tasks on issues the viewer cannot see are left out |
| `GET /projects/:id/ai/tasks/:task_id` | Reporter | `AiTask`: status `queued\|running\|succeeded\|failed\|canceled`, `trigger` `api\|mention\|auto`, `links`, `result`, usage, `job_id`, `merge_request_iid` |
| `GET /projects/:id/ai/tasks/:task_id/log` | Reporter | `text/plain`, the last 4 MiB of the agent job log, `Cache-Control: no-store` |
| `POST /projects/:id/ai/tasks/:task_id/cancel` | Developer, or the requester | 409 when finished; revokes the job token; audited |
| `POST /projects/:id/ai/tasks/:task_id/retry` | Developer | 201 new task (`retried_from_id`); 409 while the task is active |
| `GET /projects/:id/ai/chat_options` | may write in the chat (403 otherwise) | `AiChatOptions`: `models`, `efforts`, `runner_online`, `limits` (`five_hour`, `seven_day`: `used_percent`, `resets_at`; null before the first run and with an API key) |
| `GET /projects/:id/ai/chats` | Reporter | `[AiChat]`, newest first; `?search=&cursor=&per_page=` (≤ 100, keyset on id; `search`: text in the title or a message), `X-Next-Cursor` |
| `POST /projects/:id/ai/chats` | may push to the default branch (at least Developer) | `SendAiChatMessage` (`message` ≤ 16000 bytes, may be empty with files or notes; `model?`, `effort?`, `attachments?`: secrets of up to 10 project uploads; `page_notes?`: up to 10 `AiPageNote`; `deploy?`, default `deploy_default`; `backend?`) → 201 `AiChatDetail`. 403 also when AI or the `chat` kind is off; 409 archived; 422 empty repository; 429 as for tasks |
| `GET /projects/:id/ai/chats/:chat_id` | Reporter | `AiChatDetail`: `chat`, the newest 100 `turns` oldest first (`task`, `attachments`, `page_notes`, `deploy`, `model`, `effort`, `model_used`, `context_tokens`, `context_window`, `fix_attempt`, `reply_html`, `commit_sha`, `commit_title`, `pipeline` with its manual, deploy (`deploys`) and failed `jobs`), `truncated`. Stop, log and retry: the task endpoints; manual jobs: `POST /projects/:id/jobs/:job_id/play` |
| `POST /projects/:id/ai/chats/:chat_id/messages` | as for a new chat | as above; 409 also while the chat works on its last message |
| `PATCH /projects/:id/ai/chats/:chat_id` | the chat's author (Developer) or Maintainer | `{title}` → `AiChat`; 400 empty or over 200 characters (cut to 80) |
| `DELETE /projects/:id/ai/chats/:chat_id` | the chat's author (Developer) or Maintainer | 204; messages, replies, notes and attachment links are gone, commits, pipelines and usage counts stay; 409 while the AI works in it; audited `ai.chat_deleted` |
| `POST /projects/:id/ai/preview` | may write in the chat | 201 `AiPreview`: `url` (single use, one minute; `&to=<path>` opens another page), `origin`, `site_url`; 422 without a site address or preview host |
| `GET /admin/ai/settings` | Admin (sudo) | `AiSettings` |
| `PUT /admin/ai/settings` | Admin (sudo) | `AiSettings` (all fields); 400 invalid; audited `ai.settings` |
| `GET /admin/ai/usage` | Admin (sudo) | `?days=1..90` → `AiUsage {rows, runners}` |
| `PUT /runner/jobs/:id/ai_usage` | the job's live AI job token | `{model?, context_tokens?, context_window?, limits?}` → 204; values out of range are dropped; 403 for any other token |
| `GET /runner/jobs/:id/ai_attachments/:file_id` | the job's live AI job token | A file of the job's chat (`application/octet-stream`); 404 for any other file |
| `PUT /runner/jobs/:id/ai_result` | the job's live AI job token | `AiResult` → `AiResultApplied`; 403 (+`job-status`) for any other token or a finished job; 400 malformed; 413 too large; 422 rejected by validation (the task fails); idempotent once applied |

The bot has no API access. `@bigit-bot` mentions in issue and merge request comments
start tasks for Developer+ authors (`implement`/`triage` on issues, `review` on merge
requests, otherwise a question); automatic reviews follow `auto_review`.
