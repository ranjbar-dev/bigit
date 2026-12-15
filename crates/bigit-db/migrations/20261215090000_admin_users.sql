-- Admin user management (PRD ADM-1): the Ghost User that keeps a deleted user's
-- contributions, the privileges and indexes that deleting a user needs, and admin search.

-- The Ghost User (GitLab's `ghost`): a system account that issues, merge requests,
-- comments and other contributions of deleted users are attributed to. It is a bot, never
-- an administrator, never active, has no password and no factors, so it can never sign in.
ALTER TABLE users ADD COLUMN is_ghost boolean NOT NULL DEFAULT false;
ALTER TABLE users ADD CONSTRAINT users_ghost_inert CHECK (
    NOT is_ghost OR (is_bot AND NOT is_admin AND state = 'blocked' AND password_hash IS NULL
        AND totp_secret_enc IS NULL AND totp_enabled_at IS NULL));
CREATE UNIQUE INDEX users_one_ghost ON users ((true)) WHERE is_ghost;

-- Take `ghost`, or the first free `ghostN` when an existing install already uses the name
-- for a user, group, project or redirect. Its user namespace keeps the path reserved.
DO $$
DECLARE
    candidate text;
    n integer := 0;
    ghost bigint;
BEGIN
    LOOP
        candidate := 'ghost' || CASE WHEN n = 0 THEN '' ELSE n::text END;
        EXIT WHEN NOT EXISTS (SELECT 1 FROM users WHERE username = candidate::citext
                                  OR email = (candidate || '@bots.invalid')::citext)
              AND NOT EXISTS (SELECT 1 FROM namespaces WHERE full_path = candidate::citext)
              AND NOT EXISTS (SELECT 1 FROM projects WHERE full_path = candidate::citext)
              AND NOT EXISTS (SELECT 1 FROM redirect_routes WHERE source_path = candidate::citext);
        n := n + 1;
    END LOOP;
    INSERT INTO users(username, email, name, is_bot, is_ghost, state)
    VALUES (candidate, candidate || '@bots.invalid', 'Ghost User', true, true, 'blocked')
    RETURNING id INTO ghost;
    INSERT INTO namespaces(kind, path, full_path, owner_user_id, depth)
    VALUES ('user', candidate, candidate, ghost, 1);
END $$;

-- The ghost row cannot be renamed, activated, given a password, factors or administrator
-- rights, turned into a normal account or deleted; no other row can become the ghost.
CREATE FUNCTION ghost_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF OLD.is_ghost THEN
            RAISE EXCEPTION 'the ghost user cannot be deleted';
        END IF;
        RETURN OLD;
    END IF;
    IF NEW.is_ghost IS DISTINCT FROM OLD.is_ghost
       OR (OLD.is_ghost AND (NEW.username IS DISTINCT FROM OLD.username
           OR NEW.email IS DISTINCT FROM OLD.email OR NEW.state IS DISTINCT FROM OLD.state)) THEN
        RAISE EXCEPTION 'the ghost user is immutable';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER users_ghost_guard BEFORE UPDATE OR DELETE ON users
    FOR EACH ROW EXECUTE FUNCTION ghost_guard();

-- The ghost is never a member of anything.
CREATE FUNCTION ghost_member_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (SELECT 1 FROM users WHERE id = NEW.user_id AND is_ghost) THEN
        RAISE EXCEPTION 'the ghost user cannot be a member';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER members_ghost_guard BEFORE INSERT OR UPDATE ON members
    FOR EACH ROW EXECUTE FUNCTION ghost_member_guard();

-- The audit log is append-only and hash-chained: deleting a user must neither rewrite nor
-- delete its rows, which keep the numeric actor id. The foreign key would forbid the
-- delete, so it goes; `entity_id` was never a foreign key.
ALTER TABLE audit_events DROP CONSTRAINT audit_events_actor_id_fkey;

-- Deleting a user (DELETE /admin/users/:id) removes the account row and its personal
-- namespace, and moves activity events to the ghost. Referential actions (cascades,
-- SET NULL) run with the table owner's rights and need no further grants.
GRANT DELETE ON users, namespaces TO bigit_app;
GRANT UPDATE (actor_id) ON events TO bigit_app;

-- Every user column the delete moves, clears or checks is indexed, so the delete reads
-- only the deleted user's rows (one transaction, no table scans). Columns that are
-- usually empty get partial indexes.
CREATE INDEX notes_by_author ON notes (author_id);
CREATE INDEX issues_closed_by ON issues (closed_by_id) WHERE closed_by_id IS NOT NULL;
CREATE INDEX merge_requests_closed_by ON merge_requests (closed_by_id) WHERE closed_by_id IS NOT NULL;
CREATE INDEX merge_requests_merge_user ON merge_requests (merge_user_id) WHERE merge_user_id IS NOT NULL;
CREATE INDEX discussions_resolved_by ON discussions (resolved_by_id) WHERE resolved_by_id IS NOT NULL;
CREATE INDEX reactions_by_user ON reactions (user_id);
CREATE INDEX todos_by_author ON todos (author_id);
CREATE INDEX uploads_by_uploader ON uploads (uploader_id);
CREATE INDEX releases_by_author ON releases (author_id) WHERE author_id IS NOT NULL;
CREATE INDEX ci_pipelines_by_user ON ci_pipelines (user_id) WHERE user_id IS NOT NULL;
CREATE INDEX ci_jobs_by_user ON ci_jobs (user_id) WHERE user_id IS NOT NULL;
CREATE INDEX ci_pipeline_requests_by_user ON ci_pipeline_requests (user_id);
CREATE INDEX ci_pipeline_schedules_by_owner ON ci_pipeline_schedules (owner_id) WHERE owner_id IS NOT NULL;
CREATE INDEX ci_trigger_tokens_by_owner ON ci_trigger_tokens (owner_id);
CREATE INDEX ci_runners_by_creator ON ci_runners (created_by) WHERE created_by IS NOT NULL;
CREATE INDEX ci_runner_registration_tokens_by_creator ON ci_runner_registration_tokens (created_by)
    WHERE created_by IS NOT NULL;
CREATE INDEX commit_statuses_by_user ON commit_statuses (user_id) WHERE user_id IS NOT NULL;
CREATE INDEX commit_signatures_by_user ON commit_signatures (user_id) WHERE user_id IS NOT NULL;
CREATE INDEX lfs_locks_by_user ON lfs_locks (user_id);
CREATE INDEX mirrors_by_creator ON mirrors (created_by);
CREATE INDEX imports_by_creator ON imports (created_by);
CREATE INDEX repository_tokens_by_user ON repository_tokens (user_id);
CREATE INDEX mr_approvals_by_user ON mr_approvals (user_id);
CREATE INDEX mr_file_views_by_user ON mr_file_views (user_id);
CREATE INDEX user_emails_by_user ON user_emails (user_id);
CREATE INDEX invitations_by_inviter ON invitations (invited_by) WHERE invited_by IS NOT NULL;
CREATE INDEX invitations_by_user_target ON invitations (target_id) WHERE target_type = 'user';
CREATE INDEX webhooks_by_creator ON webhooks (created_by) WHERE created_by IS NOT NULL;
CREATE INDEX packages_by_creator ON packages (creator_id) WHERE creator_id IS NOT NULL;
CREATE INDEX package_files_by_creator ON package_files (creator_id) WHERE creator_id IS NOT NULL;
CREATE INDEX registry_manifests_by_pusher ON registry_manifests (pushed_by) WHERE pushed_by IS NOT NULL;
CREATE INDEX registry_tags_by_pusher ON registry_tags (pushed_by) WHERE pushed_by IS NOT NULL;
CREATE INDEX registry_uploads_by_creator ON registry_uploads (created_by) WHERE created_by IS NOT NULL;
CREATE INDEX registry_cleanup_policies_by_updater ON registry_cleanup_policies (updated_by)
    WHERE updated_by IS NOT NULL;
CREATE INDEX trusted_signing_keys_by_creator ON trusted_signing_keys (created_by) WHERE created_by IS NOT NULL;
CREATE INDEX instance_settings_by_updater ON instance_settings (updated_by) WHERE updated_by IS NOT NULL;
-- The existing indexes on these columns cover live rows only; cascades reach every row.
CREATE INDEX sessions_by_user ON sessions (user_id);
CREATE INDEX sessions_by_impersonator ON sessions (impersonator_id) WHERE impersonator_id IS NOT NULL;
CREATE INDEX personal_access_tokens_by_user ON personal_access_tokens (user_id);
CREATE INDEX password_resets_by_user ON password_resets (user_id);
CREATE INDEX snippets_by_author ON snippets (author_id);

-- Admin user search (GET /admin/users?search=): prefix of the username, name or e-mail
-- address over every account, whatever its state.
CREATE INDEX users_admin_username ON users (lower(username::text) text_pattern_ops);
CREATE INDEX users_admin_name ON users (lower(name) text_pattern_ops);
CREATE INDEX users_admin_email ON users (lower(email::text) text_pattern_ops);
-- The administrators (last-administrator checks lock exactly these rows).
CREATE INDEX users_admins ON users (id) WHERE is_admin;
