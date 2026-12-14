-- Gaps between the PRD/docs and the implementation (DECISIONS.md, "Closing documented gaps").

-- Code owners are not part of the PRD: the protected-branch flag can only be false.
UPDATE protected_refs SET code_owner_approval = false WHERE code_owner_approval;
ALTER TABLE protected_refs ADD CONSTRAINT protected_refs_no_code_owner CHECK (NOT code_owner_approval);

-- Deploy keys (AUTH-8): project-owned rows of ssh_keys, acting through a bot user that is a
-- project member (Reporter, or Developer with can_push). The fingerprint stays globally
-- unique, so a key is either one user's key or one project's deploy key.
ALTER TABLE ssh_keys ADD COLUMN deploy_user_id bigint REFERENCES users(id);
ALTER TABLE ssh_keys ADD CONSTRAINT ssh_keys_deploy_user CHECK ((project_id IS NULL) = (deploy_user_id IS NULL));
CREATE INDEX ssh_keys_deploy_pages ON ssh_keys(project_id, id) WHERE project_id IS NOT NULL;
CREATE UNIQUE INDEX ssh_keys_deploy_users ON ssh_keys(deploy_user_id) WHERE deploy_user_id IS NOT NULL;

-- Whether the instance or a group above one of the user's memberships enforces 2FA
-- (AUTH-4), regardless of the grace period. Users under enforcement cannot remove their
-- last second factor.
CREATE FUNCTION two_factor_required(viewer bigint) RETURNS boolean LANGUAGE sql STABLE AS $$
SELECT EXISTS(
        SELECT FROM instance_settings WHERE key='security' AND (value->>'require_2fa')::boolean
    ) OR (EXISTS (SELECT FROM groups WHERE require_2fa AND deleted_at IS NULL) AND EXISTS(
        WITH RECURSIVE memberships AS (
            SELECT source_id,source_type FROM members WHERE user_id=viewer AND (expires_at IS NULL OR expires_at>now())
        ), roots AS (
            SELECT g.namespace_id FROM memberships m JOIN groups g ON m.source_type='group' AND m.source_id=g.id WHERE g.deleted_at IS NULL
            UNION
            SELECT p.namespace_id FROM memberships m JOIN projects p ON m.source_type='project' AND m.source_id=p.id WHERE p.deleted_at IS NULL
        ), ancestors(id) AS (
            SELECT namespace_id FROM roots
            UNION
            SELECT parent_id FROM ancestors JOIN namespaces n USING(id) WHERE parent_id IS NOT NULL
        )
        SELECT FROM ancestors a JOIN groups g ON g.namespace_id=a.id
        WHERE g.deleted_at IS NULL AND g.require_2fa
    ))
$$;

-- User lookup for pickers (GET /users?search=): prefix search on username or name over
-- active humans.
CREATE INDEX users_lookup_username ON users (lower(username::text) text_pattern_ops)
    WHERE state='active' AND NOT is_bot;
CREATE INDEX users_lookup_name ON users (lower(name) text_pattern_ops)
    WHERE state='active' AND NOT is_bot;

-- Live topic `project:<id>:pipelines` (pipeline list pages): a non-AI pipeline was created
-- or changed status. The per-pipeline topic is unchanged.
CREATE OR REPLACE FUNCTION realtime_pipeline() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM realtime_event('pipeline:' || NEW.id, 'updated');
    IF NEW.source <> 'ai' AND (TG_OP = 'INSERT' OR OLD.status IS DISTINCT FROM NEW.status) THEN
        PERFORM realtime_event('project:' || NEW.project_id, 'pipelines');
    END IF;
    RETURN NULL;
END $$;
