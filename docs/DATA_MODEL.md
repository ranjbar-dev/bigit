# BGit — Data Model (PostgreSQL 16)

Conventions:
- Primary keys are `bigint generated always as identity`. Public-facing IDs use the `id` (numeric) plus a per-project `iid` for issues, MRs, and pipelines.
- Every table has `created_at timestamptz not null default now()`. Mutable tables also have `updated_at`.
- Soft-delete uses `deleted_at timestamptz null` only where the PRD requires it (projects and groups).
- Columns that are encrypted at rest have the suffix `_enc bytea` and store `key_version || nonce || ciphertext`.
- Token columns store the **SHA-256 of the token** (`token_hash bytea unique`) and never the token itself. The first 8 characters are kept as `token_prefix` for display.
- Enums are Postgres `text` columns with `CHECK` constraints, which are easier to migrate than native enums.
- Migrations live in `crates/bigit-db/migrations/NNNN_name.sql` and only move forward.

## Identity and auth
```
users(id, username citext unique, email citext unique, name, avatar_path,
      password_hash, is_admin bool, state ('active'|'blocked'|'pending'),
      is_bot bool default false, is_ghost bool default false, email_verified_at,
      totp_secret_enc, totp_enabled_at, two_factor_required_since, last_login_at, locale, theme)
      -- one ghost row (users_one_ghost); see "Admin user management" below
user_emails(id, user_id, email citext unique, verified_at)
recovery_codes(id, user_id, code_hash, used_at)
webauthn_credentials(id, user_id, name, credential_id bytea unique, passkey jsonb, last_used_at)
sessions(id, user_id, token_hash unique, ip inet, user_agent, mfa_verified bool,
         last_seen_at, expires_at, revoked_at)
personal_access_tokens(id, user_id, name, token_hash unique, token_prefix, scopes text[],
         expires_at not null, last_used_at, revoked_at)
mcp_tokens(id, user_id → users cascade, name, token_hash unique, token_prefix, permissions text[],
         project_ids bigint[] null, group_ids bigint[] null (each null means all, empty means none),
         allowed_ips cidr[] (1-50), expires_at null (never expires), last_used_at, last_used_ip, revoked_at)
ssh_keys(id, user_id null, project_id null (deploy key), title, key_type, public_key,
         fingerprint_sha256 unique, can_push bool, expires_at, last_used_at)
gpg_keys(id, user_id, key_id, fingerprint, public_key, emails text[])
invitations(id, email, invited_by, target_type, target_id, access_level, token_hash, expires_at, accepted_at)
password_resets(id, user_id, token_hash, expires_at, used_at)
```

## Namespaces, groups, and projects
```
namespaces(id, kind ('user'|'group'), path citext, full_path citext unique,
           parent_id null → namespaces, owner_user_id null, depth smallint)
groups(id, namespace_id unique, name, description, visibility, require_2fa bool, avatar_path)
group_avatars(group_id pk → groups, png bytea, gif bytea null)      -- the server's re-encoded image, like user_avatars
project_avatars(project_id pk → projects, png bytea, gif bytea null) -- projects.avatar_path points at /-/avatars/project/<id>?v=<version>
projects(id, namespace_id, name, path citext, full_path citext unique (denormalized),
         description, visibility ('private'|'internal'), default_branch,
         repo_storage_path, wiki_enabled, issues_enabled, mrs_enabled, ci_enabled,
         registry_enabled, packages_enabled, snippets_enabled, lfs_enabled,
         merge_method ('merge'|'squash'|'ff'), squash_option, reset_approvals_on_push bool,
         only_merge_if_pipeline_succeeds bool, allow_merge_on_skipped_pipeline bool, only_merge_if_threads_resolved bool,
         remove_source_branch_default bool, ci_config_path default '.bigit-ci.yml',
         ai_backend ('claude'|'codex'|null), ai_auto_review bool,
         require_signed_images bool, archived_at, deleted_at, forked_from_id)
redirect_routes(id, source_path citext unique, target_type, target_id)  -- for renames/transfers
members(id, user_id, source_type ('group'|'project'), source_id, access_level smallint
        (10 guest, 20 reporter, 30 developer, 40 maintainer, 50 owner), expires_at)
-- the effective permission comes from a recursive CTE over the namespace ancestors, cached per request
```
Indexes on these tables: `namespace_children(parent_id,id)`, `group_namespace(namespace_id,id)` and `projects_by_namespace(namespace_id,id)` (both partial on `deleted_at IS NULL`), `projects_internal(id)` (internal, not deleted), `member_lookup(user_id,source_type,source_id)`, and `projects_by_namespace_name(namespace_id,name,id)` (not deleted; migration `20261214140000_group_projects.sql`) for a group's projects by name. Projects carry no activity timestamp (`last_activity_at`); `updated_at` changes only with project settings.

`readable_projects(viewer)` (migration `20261229120000_people.sql`) returns every project a person can read with one level: their highest role, at least 20 on internal projects, and `member` for an actual role. User profiles and the project counts filter with it. A project in a `user` namespace gets its access from project memberships only; creating or transferring one there gives the namespace's owner an Owner membership, which the members API never changes. Deleting a user moves the soft-deleted projects of their namespace to the ghost's namespace as `<path>-<id>`.

## Repository features
```
protected_refs(id, project_id, kind ('branch'|'tag'), pattern (glob),
               push_access_level, merge_access_level, allow_force_push bool,
               allow_delete bool, require_signed_commits bool,
               required_approvals smallint, code_owner_approval bool)
lfs_objects(id, oid char(64) unique, size bigint)
lfs_objects_projects(lfs_object_id, project_id)
lfs_locks(id, project_id, path, user_id)
mirrors(id, project_id, direction ('pull'|'push'), url, credentials_enc,
        only_protected bool, interval_minutes, last_run_at, last_status, last_error)
imports(id, project_id, source ('gitlab'|'github'|'url'), source_url, status, stats jsonb, error)
releases(id, project_id, tag, name, description_md, author_id null, commit_sha, released_at,
         created_at, updated_at, unique(project_id, tag))   -- index (project_id, released_at desc, id desc)
release_links(id, release_id, name, url (http(s), ≤2048), link_type ('other'|'runbook'|'image'|'package'),
              unique(release_id, name), unique(release_id, url))
release_milestones(release_id, milestone_id, primary key(release_id, milestone_id))
lfs_objects(id, oid text unique (64 lowercase hex), size bigint)      # stored once, content addressed
lfs_objects_projects(project_id, lfs_object_id, created_at, primary key(project_id, lfs_object_id))
lfs_project_usage(project_id pk, objects, size)       # kept by a trigger on lfs_objects_projects
lfs_locks(id, project_id, path (1..4096 bytes), user_id, created_at, unique(project_id, path))
mirrors(id, project_id, direction ('pull'|'push'), url, auth_method ('none'|'password'),
        credentials_enc (sealed {username,password}, AD mirrors:credentials_enc:<id>), enabled,
        only_protected_branches, keep_divergent_refs, overwrite_diverged_branches, trigger_builds,
        interval_minutes (5..1440), update_status ('none'|'scheduled'|'started'|'finished'|'failed'),
        last_error (fixed messages), last_update_started_at, last_update_at, last_successful_update_at,
        failures, next_run_at ('infinity' while running), locked_until, run (claim counter),
        last_manual_at, created_by, created_at, updated_at)   # one pull mirror per project (partial unique index)
imports(id, project_id unique, source ('url'|'github'|'gitlab'), source_url, source_project,
        credentials_enc (sealed, cleared when the import ends), status ('scheduled'|'started'|'finished'|'failed'),
        stage ('repository'|'labels'|'milestones'|'issues'|'merge_requests'|'done'), stats jsonb, error,
        attempts, run_at, locked_until, run, created_by, started_at, finished_at, created_at, updated_at)
import_entities(import_id, kind ('label'|'milestone'|'issue'|'merge_request'), source_id, target_id,
                primary key(import_id, kind, source_id))     # written with the entity: resumable, no duplicates
releases(id, project_id, tag, name, description_md, created_by)
commit_signatures(project_id, sha, status ('verified'|'unverified'|'unknown_key'|'bad'), key_id, user_id, primary key(project_id, sha))
```

## Issues, MRs, and planning
```
internal_ids(usage ('issues'|'merge_requests'|'milestones'|'ci_pipelines'), project_id null, group_id null,
       last_value, unique nulls not distinct(usage, project_id, group_id))  -- next_iid(): race-free upsert
labels(id, project_id null, group_id null, title, color, description, -- scoped if title contains '::'
       unique nulls not distinct(project_id, group_id, title))
milestones(id, project_id null, group_id null, iid, title, description, start_date, due_date,
       state ('active'|'closed'), unique(owner, iid), unique(owner, title))
issues(id, project_id, iid, title, description_md, author_id, state ('opened'|'closed'),
       confidential bool, milestone_id, due_date, closed_at, closed_by_id,
       relative_position bigint, unique(project_id, iid))
issue_assignees(issue_id, user_id)
merge_requests(id, project_id, iid, title, description_md, author_id,
       source_project_id, source_branch, target_branch, state ('opened'|'closed'|'merged'|'locked'),
       draft bool, merge_status ('unchecked'|'checking'|'can_be_merged'|'cannot_be_merged'),
       head_sha, base_sha, merge_commit_sha, squash bool, remove_source_branch bool,
       merge_when_pipeline_succeeds bool, merge_user_id, merged_at, closed_at, closed_by_id, milestone_id,
       locked_at,                                  -- merge in progress ('locked'); stale after 5 min
       merge_status_target_sha, merge_status_head_sha, conflict_paths text[], fast_forward bool,
                                                   -- conflict-check cache for (target head, source head)
       unique(project_id, iid),
       partial unique(project_id, source_project_id, source_branch, target_branch) where open)
mr_versions(id, mr_id, head_sha, base_sha, start_sha, commits_count, created_at)
mr_assignees(mr_id, user_id) / mr_reviewers(mr_id, user_id, state ('pending'|'reviewed'|'requested_changes'))
mr_approvals(mr_id, user_id, head_sha, created_at)
labels_links(label_id, target_type ('issue'|'mr'), target_id)
discussions(id, project_id, noteable_type ('issue'|'mr'|'commit'|'snippet'), noteable_id,
            individual_note bool, resolvable bool, resolved_at, resolved_by_id,
            outdated bool)  -- MR diff thread whose line left the latest version
notes(id, discussion_id, author_id, body_md, system bool, -- system = activity entries
      system_action null,   -- e.g. 'title', 'label', 'cross_reference'
      source_type null, source_id null,  -- cross-reference origin; hidden if the source is unreadable
      position jsonb null,  -- {old_path,new_path,old_line,new_line,base_sha,head_sha,start_sha,line_code}
                            -- traced to the latest MR version on every push
      original_position jsonb null,  -- the position as written (MR diff notes)
      suggestion_applied_at, edited_at)  -- deleted notes are removed (no deleted_at)
reactions(id, user_id, target_type, target_id, emoji, unique(user_id,target_type,target_id,emoji))
issue_links(source_issue_id, target_type, target_id, kind ('closes'|'relates'|'mentions'))
boards(id, project_id null, group_id null, name, hide_backlog_list, hide_closed_list)  -- exactly one owner
board_lists(id, board_id, label_id null, kind ('backlog'|'label'|'closed'), position null)
            -- backlog and closed lists exist once per board; label lists have a label and a
            -- 0-based contiguous position
-- issues.relative_position: sparse bigint (gap 1024) shared by every project under one
--   top-level namespace (root_namespace_id(ns)); index (project_id, state, relative_position, id desc)
-- SQL helpers: board_visible(viewer, board), root_namespace_id(ns), namespace_tree_project_ids(root)
mr_file_views(mr_id, user_id, path, head_sha, blob_sha)  -- "viewed" checkboxes; reset when the file's blob changes
mr_closing_issues(mr_id, issue_id)   -- issues closed on merge into the default branch (description + commits)
mr_links(source_mr_id, target_type ('issue'|'mr'), target_id)  -- MR-sourced mentions (dedupes cross-reference notes)
uploads(id, project_id, uploader_id, secret (32 hex) unique, file_name, size, sha256,
        kind ('png'|'jpeg'|'gif'|'webp'|'pdf'|'zip'|'gzip'|'markup'|'other'), created_at)
        -- stored at uploads/<project_id>/<secret>; served at /-/uploads/<project_id>/<secret>/<file_name>
todos(id, user_id, author_id, project_id null, target_type ('issue'|'mr'|'personal'), target_id null, note_id null,
      action (… |'personal'), state ('pending'|'done'), snoozed_until null,
      title null, description null, due_date null, linked_project_id null → projects ON DELETE SET NULL)
      -- 'personal': title set, project_id/target_id null; otherwise the personal columns are null (todos_shape)
-- SQL helpers: issue_visible(viewer, issue), mr_visible(viewer, mr), noteable_visible(viewer, kind, id),
--              ancestor_group_ids(ns)
```

## Wiki and snippets
```
-- Wiki content lives in <shard>/<project>.wiki.git; there are no wiki tables (titles come
--   from slugs, history from Git)
snippets(id, project_id null, author_id, title, description (≤100 KiB), visibility ('private'|'internal'),
         file_paths text[] (≤10), head_sha null, repo_storage_path (generated: snippets/<shard>/<id>.git),
         created_at, updated_at)
-- snippet files live in a small bare git repo per snippet (versioned); file_paths/head_sha
--   mirror its main branch for list pages
-- SQL helper: snippet_visible(viewer, snippet); noteable_visible accepts 'snippet'
```

## CI/CD
Migration `20261214010000_ci.sql`. Secrets (`value_enc`, `variables_enc`) are sealed with the master key, bound to `table:column:row`. Tokens are stored as SHA-256 hashes with a short prefix.
```
projects + ci_default_timeout_s int (600..2592000, default 3600), ci_auto_cancel_pending bool default true
ci_pipelines(id, project_id, iid, ref, tag, sha, before_sha, source ('push'|'merge_request_event'|'web'|'schedule'|'api'|'trigger'|'ai'),
       mr_id null, schedule_id null, status, warnings, protected, name, info jsonb (PipelineInfo for predefined variables),
       yaml_errors, variables_enc bytea null, user_id, started_at, finished_at, duration_s, created_at, updated_at,
       unique(project_id,iid))
ci_pipeline_requests(id, project_id, ref, tag, sha, before_sha, source ('push'|'merge_request_event'), mr_id default 0, user_id,
       state ('queued'|'done'), attempts, locked_until, pipeline_id, skip bool (push option ci.skip),
       hold_deploy bool (deploy jobs become manual),
       variables_enc bytea null (sealed ci.variable push options, AD ci_pipeline_requests:variables_enc:<id>; cleared when done),
       unique(project_id,sha,ref,source,mr_id))  -- creation outbox
ci_stages(id, pipeline_id, name, position, status, warnings bool (an allow_failure job failed), unique(pipeline_id,position))
ci_jobs(id, pipeline_id, project_id, stage_id, stage_position, name, status
       ('created'|'pending'|'running'|'success'|'failed'|'canceled'|'skipped'|'manual'|'scheduled'),
       when_, start_in_s, allow_failure, retried, retried_from_id, auto_retries, needs text[] null, tags text[],
       resource_group, interruptible, executor_kind ('default'|'agent'), spec jsonb (PlannedJob, no secrets),
       protected, runner_id, user_id, timeout_s, queued_at, run_at, started_at, finished_at, last_seen_at,
       cancel_requested_at, cancel_reason ('canceled'|'timeout'), failure_reason, exit_code, coverage,
       trace_size, trace_checksum, erased_at)
ci_job_trace_chunks(job_id, "offset", data bytea ≤1 MiB, primary key(job_id,"offset"))   -- first 16 MiB of a trace
ci_job_artifacts(id, job_id, project_id, kind ('archive'|'junit'), file_format ('zip'|'gzip'), size, sha256,
       report jsonb, expire_at, locked, unique(job_id,kind))     -- archive file at StorageKey::artifact(project, job);
       -- junit: no file, report = {valid, total, success, failed, skipped, error, time, truncated} or {valid:false, error}
ci_test_cases(id, artifact_id → ci_job_artifacts cascade, job_id → ci_jobs cascade, position, status ('failed'|'error'),
       suite, name, classname, file, execution_time, message ≤4 KiB, system_output ≤16 KiB, unique(job_id,position))
       -- failed and errored JUnit cases only (≤1000 per job); index (artifact_id)
ci_cache_entries(id, project_id, protected, key, secret (file name), size, updated_at, unique(project_id,protected,key))
ci_resource_locks(project_id, name, job_id unique, primary key(project_id,name))
ci_variables(id, scope_type ('instance'|'group'|'project'), scope_id (0 for instance), key, value_enc, description,
       masked, protected, raw, var_type ('env_var'|'file'), environment_scope default '*',
       unique(scope_type,scope_id,key,environment_scope))
ci_pipeline_schedules(id, project_id, description, ref, cron, cron_timezone, active, next_run_at, owner_id,
       last_pipeline_id, deactivated_reason)
ci_schedule_variables(id, schedule_id, key, value_enc, var_type, unique(schedule_id,key))
ci_trigger_tokens(id, project_id, description, token_hash, token_prefix, owner_id, last_used_at)
ci_runners(id, runner_type ('instance'|'group'|'project'), description, token_hash, token_prefix, tags text[],
       run_untagged, locked, paused, protected_only, executors text[] (docker|shell|agent), max_concurrent,
       maximum_timeout_s, version, platform, architecture, ip_address, contacted_at, created_by)
ci_runner_scopes(runner_id, group_id null, project_id null)          -- exactly one of group_id/project_id
ci_runner_registration_tokens(id, scope_type, scope_id, token_hash, token_prefix, expires_at, revoked_at, created_by)
       -- one live token per scope
commit_statuses(id, project_id, sha, ref ('' when none), name, status, description, target_url, pipeline_id null,
       user_id, unique(project_id,sha,ref,name))
repository_tokens (kind 'job'): job_id → ci_jobs (cascade); the CI_JOB_TOKEN
```
SQL function `ci_project_visible(viewer, project)`: active user, project not deleted, CI enabled, and Reporter or internal visibility. Triggers notify `pipeline:<id>` (`updated`, `jobs`) and `job:<id>` (`updated`, `trace`).

Migration `20261221110000_admin_ci_status.sql` adds instance-wide indexes on `(status, id DESC)` for CI pipeline and job lists, excluding AI pipelines and agent jobs. Runner activity uses the existing `ci_jobs_running` partial index.

## Registry and packages
```
registry_repositories(id, project_id, name ('' or the image part, OCI grammar), created_at, unique(project_id,name))
registry_blobs(digest primary key ('sha256:<64 hex>'), size, created_at, last_referenced_at)
       -- file: storage/registry/blobs/sha256/<aa>/<hex>; last_referenced_at fences GC against pushes
registry_blob_links(repository_id, digest → registry_blobs, referenced_at, primary key(repository_id,digest))
       -- per-repo access control for blob GETs and mounts; index (digest)
registry_manifests(repository_id, digest, media_type, size (≤ 4 MiB), content_size, config_digest null,
       config_media_type null, subject_digest null, artifact_type null, annotations jsonb null,
       config jsonb null (image config summary), supply_chain bool (cosign/in-toto artifact),
       signatures_checked_at null, pushed_by, created_at, referenced_at, primary key(repository_id,digest))
       -- partial index (repository_id, subject_digest) for referrers; partial index on signatures_checked_at IS NULL
registry_manifest_references(repository_id, manifest_digest, position, kind ('config'|'layer'|'manifest'),
       digest, media_type, size, platform jsonb null, primary key(repository_id,manifest_digest,position))
       -- cascade with the manifest; indexes (repository_id,digest) and (digest) for GC and index lookups
registry_tags(id, repository_id, name (collate "C", tag grammar), manifest_digest → registry_manifests (cascade),
       pushed_by, pushed_at, last_pulled_at, unique(repository_id,name))
registry_uploads(id (32 hex) primary key, repository_id, size, single_chunk_digest null, busy_until null,
       lease_id (32 hex) null, created_by, created_at, updated_at)   -- resumable upload sessions; file storage/registry/uploads/<id>
registry_cleanup_policies(project_id primary key, enabled, cadence ('1d'|'7d'|'14d'|'1month'|'3month'),
       keep_n (1|5|10|25|50|100) null, older_than_days (7|14|30|60|90) null, name_regex_delete null,
       name_regex_keep null, next_run_at, last_run_at, last_run_deleted, updated_by, updated_at)
image_scans(id, repository_id, manifest_digest, status ('pending'|'scanning'|'done'|'failed'|'unsupported'),
       scanner_version, error, attempts, requested_at, locked_until, scanned_at,
       critical int, high int, medium int, low int, unknown int, unique(repository_id,manifest_digest))
image_vulnerabilities(scan_id → image_scans (cascade), position (severity order), severity, severity_rank,
       vulnerability_id, package_name, installed_version, fixed_version, title, primary_url (https only), target,
       primary key(scan_id,position))
trusted_signing_keys(id, project_id null, group_id null (both null = instance), name, algorithm ('ecdsa-p256'|'ed25519'),
       public_key_pem, fingerprint (sha256 of SPKI), created_by, created_at, unique per scope and fingerprint)
image_signatures(repository_id, manifest_digest, sig_digest, verified bool, key_id → trusted_signing_keys (cascade),
       checked_at, primary key(repository_id,manifest_digest,sig_digest))
SQL function registry_time(timestamptz) → RFC 3339 UTC text
packages(id, project_id (cascade), package_type ('npm'|'cargo'|'generic'), name, normalized_name
       (npm: the name; cargo: lowercase with '-' as '_'; generic: the name), version,
       status ('default'|'hidden'|'yanked'), metadata jsonb (≤1 MiB; npm: version manifest, cargo:
       {index, info}), readme (≤512 KiB) null, creator_id null, pipeline_id → ci_pipelines (set null),
       created_at, updated_at, unique(project_id,package_type,name,version);
       index (project_id, id desc), (project_id, package_type, normalized_name, id),
       (package_type, normalized_name) include (project_id))
package_files(id, package_id (cascade), project_id, package_type, file_name, size, sha256 (hex),
       sha1 null, sha512 null (hex, npm), creator_id null, created_at, unique(package_id,file_name);
       index (project_id, package_type, sha256))
       -- no file_path: the object key is derived, packages/<type>/<project_id>/sha256/<aa>/<hex>
package_tags(project_id, package_type ('npm'), normalized_name, tag, package_id (cascade), updated_at,
       primary key(project_id,package_type,normalized_name,tag))   -- npm dist-tags
package_usage(project_id primary key (cascade), bytes, files)       -- maintained by triggers
package_file_orphans(project_id, package_type, sha256, queued_at, primary key(project_id,package_type,sha256))
       -- objects that may have lost their last reference; filled by the package_files delete trigger
       -- and before a publish moves an object into place; drained by the server cleanup task
```
Package names are unique per top-level namespace and type across projects (an npm scope or a cargo
index spans the namespace): a publish checks this under a transaction advisory lock on the name.

## Integrations, notifications, and admin
```
webhooks(id, scope_type ('project'|'group'), scope_id, url, name, description,
         secret_enc (sealed, AD webhooks:secret_enc:<id>), events text[] (event field names),
         branch_filter_strategy ('wildcard'|'regex'|'all_branches'), push_events_branch_filter,
         active, recent_failures, disabled_until null, last_failure_at null, created_by,
         created_at, updated_at)  -- index (scope_type, scope_id, id); TLS is always verified
webhook_deliveries(id, webhook_id, delivery_uuid, event, trigger ('event'|'retry'|'redelivery'|'test'),
         attempt, source_job_id null, status ('pending'|'succeeded'|'failed'), request_url,
         request_headers jsonb (signatures redacted), request_body text (<= 4 MiB, the exact bytes sent),
         response_status null, response_headers jsonb null, response_body_excerpt null (<= 16 KiB),
         error_class null, duration_ms null, created_at, delivered_at null)
         -- one row per attempt; indexes (webhook_id, id DESC), (created_at) for the 7-day prune,
         --   unique (webhook_id, source_job_id) WHERE trigger='event' (fan-out is idempotent)
         -- triggers on ci_pipelines and ci_jobs (status changes) queue webhook_event jobs;
         --   other events are queued by the server in the same transaction as the change
         -- functions: utc_time, hook_user, hook_project, hook_repository, hook_labels,
         --   hook_issue, hook_merge_request (GitLab-shaped payload parts)
search_queue(id, kind ('all'|'project'|'project_acl'|'namespace'|'namespace_acl'|'issue'|'mr'|'user'
         |'code'|'code_full'), target_id, seq, queued_at)  -- unique (kind, target_id); a change while
         -- queued bumps seq, and the indexer deletes a row only if seq is unchanged
         -- triggers on projects, namespaces, groups, issues, issue_assignees, merge_requests and
         --   users call search_enqueue(kind, id); namespace_ancestors(ns) gives a document's ACL path
search_code_state(project_id PK, indexed_sha null, files, bytes, indexed_at)
         -- the default-branch commit the code index holds; pushes are indexed as a diff from it
notification_settings(user_id, source_type null, source_id null, level ('global'|'watch'|'participating'|'mention'|'disabled'))
telegram_bot(id = 1, token_enc (sealed, AD telegram_bot:token_enc:1), bot_id, username, last_update_id)
telegram_accounts(user_id PK → users cascade, bot_id, chat_id, telegram_username, telegram_name,
         events text[] (keys of bigit_core::telegram::EVENTS), scope ('own'|'projects'),
         unreachable_at, connected_at, unique (bot_id, chat_id), GIN (events))
telegram_links(user_id PK → users cascade, token_hash unique, expires_at)   -- one-time, 10 minutes
         -- triggers on ci_pipelines, ci_jobs and events (pushes) queue telegram_event jobs when a
         -- connected account may want them; the worker fans out to telegram_send jobs
         -- (dedup_key telegram:<source job>:<user>); finished ones are deleted after 7 days
subscriptions(user_id, target_type ('issue'|'mr'), target_id, project_id, subscribed bool,
         created_at, updated_at)  -- PK (target_type, target_id, user_id); explicit choices only
         -- functions: noteable_participants(kind, id), notification_level(user, project)
         --   (project setting, else nearest ancestor group, else account, else participating)
         -- triggers on issues, merge_requests, discussions, notes, reactions, mr_approvals,
         --   mr_versions and todos call pg_notify('bigit_events', '<topic>:<change>') (ids only)
events(id, actor_id, project_id, action, target_type, target_id, data jsonb)  -- activity feed
         -- of user profiles; indexes actor_activity(actor_id, id desc), actor_calendar(actor_id, created_at)
audit_events(id, occurred_at, actor_id null, actor_ip inet, actor_ua, action, entity_type, entity_id,
         details jsonb, prev_hash bytea, row_hash bytea)  -- append-only, hash-chained
         -- REVOKE UPDATE, DELETE from app role; a trigger rejects UPDATE/DELETE
instance_settings(key primary key, value jsonb, updated_by, updated_at)
jobs(id, kind, payload jsonb, run_at, attempts, max_attempts, locked_by, locked_until, last_error, state,
         dedup_key null unique)  -- kinds: send_email, notify (notification fan-out)
rate_limit_buckets(key primary key, tokens real, updated_at)  -- or in-memory (governor) for single-node
```

## Admin user management
Migration `20261215090000_admin_users.sql`.
```
users + is_ghost bool default false: one system row, the Ghost User (`ghost`, or the first free
        `ghostN`; is_bot, state 'blocked', no password or factors, e-mail <name>@bots.invalid,
        CHECK users_ghost_inert) with a user namespace that reserves the path; trigger ghost_guard
        keeps it from being renamed, re-addressed, activated or deleted and keeps other rows from
        becoming the ghost; members_ghost_guard keeps it out of members.
audit_events: the actor_id foreign key is dropped, so deleting a user never touches the
        append-only, hash-chained log; rows keep the numeric id.
grants: DELETE on users and namespaces, UPDATE (actor_id) on events, to bigit_app.
indexes: users_admin_username/_name/_email (lower(..) text_pattern_ops, every state) for the
        admin search; users_admins (id) WHERE is_admin; an index on every user column the
        deletion moves or checks (see below).
```
**Deleting a user** (`DELETE /admin/users/:id`, one transaction; GitLab's `Users::DestroyService` and `Users::MigrateRecordsToGhostUserService` are the reference). The active administrator rows and the user row are locked first. Refused (409) for yourself, the last active administrator, bots, or when the user is the only active Owner of a group (directly or through an ancestor) or has projects in the personal namespace. Every foreign key to `users(id)`:

| Column | Action |
|---|---|
| issues.author_id, issues.closed_by_id, merge_requests.author_id/closed_by_id/merge_user_id, notes.author_id, discussions.resolved_by_id, snippets.author_id, releases.author_id, events.actor_id, todos.author_id, uploads.uploader_id, reactions.user_id | moved to the ghost (reactions the ghost already has on the same target and emoji are dropped first) |
| ci_pipelines.user_id, ci_jobs.user_id, commit_statuses.user_id, mirrors.created_by, imports.created_by, ai_tasks.requested_by | moved to the ghost; the ghost is blocked and a member of nothing, so nothing runs as it |
| repository_tokens.user_id (CI job tokens) | moved to the ghost and revoked |
| ci_pipeline_requests.user_id, ci_trigger_tokens.owner_id, lfs_locks.user_id, commit_signatures.user_id (cached verifications) | deleted |
| ci_pipeline_schedules.owner_id | NULL; the schedule is deactivated ("The owner was deleted") |
| ci_runners.created_by, ci_runner_registration_tokens.created_by, webhooks.created_by, instance_settings.updated_by, invitations.invited_by | NULL |
| invitations of the account (target_type 'user') | expired |
| sessions.impersonator_id | revoked and NULL |
| ssh_keys.user_id, gpg_keys.user_id, members.user_id, namespaces.owner_user_id (the personal namespace) | deleted |
| sessions.user_id, personal_access_tokens, password_resets, recovery_codes, webauthn_credentials, user_emails, user_avatars, project_avatars.project_id, group_avatars.group_id, email_changes, notification_settings, subscriptions, todos.user_id, issue_assignees, mr_assignees, mr_reviewers, mr_approvals, mr_file_views | ON DELETE CASCADE |
| packages.creator_id, package_files.creator_id, registry_manifests.pushed_by, registry_tags.pushed_by, registry_uploads.created_by, registry_cleanup_policies.updated_by, trusted_signing_keys.created_by | ON DELETE SET NULL |
| ssh_keys.deploy_user_id | bots only; bots are never deleted here |
| audit_events.actor_id | no foreign key any more; rows are never changed |

The search index entry of the user is re-queued (`search_enqueue('user', id)`) and dropped by the indexer.

## AI assist
Migrations `20261214080000_ai.sql`, `20261223120000_ai_chat.sql`,
`20261223150000_ai_chat_options.sql`, `20261226100000_ai_chat_preview.sql`.
```
users: one system row `bigit-bot` (is_bot, no password, e-mail bigit-bot@bots.invalid) with a
       user namespace; trigger ai_bot_guard keeps it from being renamed, deleted, made admin
       or given a password, and reserves the name; members_ai_bot_guard keeps it out of
       members. ai_bot_id() returns its id.
projects + ai_enabled bool default false, ai_kinds text[] (default: all ten kinds),
           ai_daily_limit int null (1..10000), ai_user_daily_limit int null (1..10000)
           (ai_backend and ai_auto_review exist since M1),
           ai_site_url text null (≤ 2048), ai_deploy_jobs text[] (≤ 10; empty: jobs with an
           environment), ai_deploy_default bool default false
instance_settings key 'ai': {enabled, paused, default_backend, backends, runner_tag,
           project_daily_limit, user_daily_limit, instance_daily_limit,
           project_concurrency, timeout_minutes, max_turns, chat_max_turns}
ai_tasks(id, project_id → projects cascade,
         kind ('mr_review'|'mention_answer'|'implement_issue'|'fix_pipeline'|
               'mr_description'|'release_notes'|'triage'|'ci_convert'|'cve_fix'|'chat'),
         backend ('claude'|'codex'), requested_by → users, trigger ('api'|'mention'|'auto'),
         target_type ('merge_request'|'issue'|'ci_job'|'project'|'image_scan'), target_id,
         note_id null, discussion_id null (the triggering comment),
         input jsonb (request parameters, ≤ 256 KiB), prompt_text null (≤ 4 KiB; chat ≤ 16 KiB),
         status ('queued'|'running'|'succeeded'|'failed'|'canceled'), error null (fixed text),
         pipeline_id null, ci_job_id null unique, branch null ('ai/…'),
         result jsonb null (≤ 1 MiB), links jsonb, merge_request_id null,
         cost_usd numeric(12,6) null, tokens_in bigint null, tokens_out bigint null,
         duration_ms bigint null, retried_from_id null,
         chat_id → ai_chats null (set iff kind 'chat'), pushed_sha null (the commit on the
         default branch), fix_of_id → ai_tasks null (the turn this repair follows),
         fix_attempt smallint 0..3 (0: a person's message),
         model null, effort null (what the member chose), model_used null,
         deploy bool default false (start the commit's deploy jobs),
         context_tokens null, context_window null,
         created_at, updated_at, started_at null, finished_at null  -- set iff finished)
ai_chats(id, project_id → projects cascade, created_by → users, title, created_at,
         updated_at, deleted_at null)  -- a conversation; its turns are the ai_tasks with
         its chat_id. Deleting one empties its tasks (prompt_text, result, input) and drops
         their attachments; the rows stay for quotas and usage
ai_preview_sessions(id, project_id → projects cascade, user_id → users cascade,
         ticket_hash unique null | token_hash unique null (exactly one), expires_at,
         created_at)  -- access to a preview host: a ticket (1 min), then a session (12 h)
ai_task_attachments(task_id → ai_tasks, upload_id → uploads, position; both cascade;
         PK task_id, upload_id)
ai_runner_limits(runner_id → ci_runners PK, status, five_hour_used, five_hour_resets_at,
         seven_day_used, seven_day_resets_at, updated_at)  -- last limits of the Claude plan
repository_tokens.kind + 'ai_job': owned by bigit-bot, job_id required, scopes only
         read_repository / write_repository. Accepted only by repository_tokens::resolve
         (while its agent job runs) and the runner trace/state/ai_result endpoints.
ci_pipelines.source 'ai' / ci_jobs.executor_kind 'agent': AI pipelines write no commit
         statuses, merge request widgets, webhooks or job-list rows.
```
Indexes: `ai_tasks(project_id, id desc)` (lists), `(project_id, created_at)`,
`(requested_by, created_at)`, `(created_at)` (daily quotas), partial
`(project_id) where status in ('queued','running')` (concurrency), unique `(ci_job_id)`,
`(target_type, target_id, id desc)`, partial `(chat_id, id desc)`, `(project_id, pushed_sha)`,
unique `(chat_id) where status in ('queued','running')` (one turn at a time) and unique
`(fix_of_id)` (one repair per turn); `ai_chats(project_id, id desc)`, `(created_by)`. Quotas are counted from `ai_tasks`, not stored.

## Indexes (non-exhaustive)
Query rules (see `ARCHITECTURE.md` §12): every hot query has a supporting index verified with `EXPLAIN`, lists use keyset pagination on an indexed `(sort_key, id)` pair, and per-project counters are stored, not counted on read.

- `issues(project_id, state, updated_at desc)`, `merge_requests(project_id, state, updated_at desc)`, and `merge_requests(source_project_id, source_branch)`.
- Merge requests: `(project_id, state, iid)` and `(project_id, state, updated_at, id)` / `(project_id, updated_at, id)` for keyset lists, open-only partial indexes on `(source_project_id, source_branch)` and `(project_id, target_branch)` for push refresh, trigram GIN on `title`, `mr_versions(mr_id, id)`, `mr_assignees(user_id, mr_id)`, `mr_reviewers(user_id, mr_id)`, `mr_closing_issues(issue_id)` and `uploads(project_id, id)`.
- CI: the runner pick scans `ci_jobs_queue (id) INCLUDE (project_id, protected, executor_kind) WHERE status='pending'` in id order; partial indexes for running jobs (`runner_id`, `last_seen_at`), delayed jobs (`run_at`) and stale pending jobs (`queued_at`); `ci_pipelines(project_id, id desc)` plus `(project_id, ref|sha|status, id desc)` for keyset lists; `ci_pipeline_schedules(next_run_at) where active`; `ci_job_artifacts(expire_at) where not locked`.
- `notes(discussion_id)` and `discussions(noteable_type, noteable_id)`.
- `audit_events(occurred_at desc)` and `audit_events(actor_id)`.
- `jobs(state, run_at) where state='queued'` and `jobs(dedup_key) unique where dedup_key is not null`.
- Notifications: `subscriptions` primary key `(target_type, target_id, user_id)` plus `(user_id)` and `(project_id)`, `notification_settings(source_type, source_id, level) where source_type is not null` (watchers of a source), and `todos(target_type, target_id, user_id) where action in ('mentioned','directly_addressed')` (participants).
- GIN trigram indexes on `projects.full_path`, `users.username`, and `issues.title` for quick autocomplete.
