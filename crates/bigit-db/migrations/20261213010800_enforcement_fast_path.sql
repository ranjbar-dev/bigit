-- The earliest applicable deadline wins, including inherited group policies.
CREATE OR REPLACE FUNCTION enrollment_due(viewer bigint) RETURNS boolean LANGUAGE sql STABLE AS $$
SELECT CASE WHEN EXISTS(SELECT 1 FROM users WHERE id=viewer AND totp_enabled_at IS NOT NULL)
              OR EXISTS(SELECT 1 FROM webauthn_credentials WHERE user_id=viewer)
    THEN false
    WHEN EXISTS(
        SELECT FROM instance_settings WHERE key='security' AND (value->>'require_2fa')::boolean
        AND now() >= (value->>'started_at')::timestamptz + make_interval(days => (value->>'grace_days')::int)
    ) THEN true
    WHEN NOT EXISTS (SELECT FROM groups WHERE require_2fa AND deleted_at IS NULL) THEN false
    ELSE EXISTS(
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
        AND now()>=g.enforcement_started_at + make_interval(days => g.two_factor_grace_days)
    ) END
$$;
