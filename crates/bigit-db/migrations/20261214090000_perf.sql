-- Performance pass (M9). See docs/DECISIONS.md, 2026-12-14 "Performance pass".
--
-- 1. Policy functions in PL/pgSQL. A non-inlinable LANGUAGE sql function is planned again
--    on every call, and the project and group lookups, issue and merge request
--    visibility checks call these once or more per request. PL/pgSQL keeps the plan of
--    its query for the session. The bodies are unchanged; only the language differs.
--    Measured on the seeded load-test database (20000 issue and 3000 merge request
--    checks, same results): issue_visible 0.91 -> 0.37 ms, mr_visible 1.34 -> 0.44 ms
--    per call.

CREATE OR REPLACE FUNCTION effective_level(viewer bigint,ns bigint,project bigint)
RETURNS smallint LANGUAGE plpgsql STABLE AS $$
BEGIN
 RETURN (
 WITH RECURSIVE ancestors(id,parent_id) AS (
    SELECT n.id,n.parent_id FROM namespaces n WHERE n.id=ns
    UNION ALL
    SELECT n.id,n.parent_id FROM ancestors a JOIN namespaces n ON n.id=a.parent_id
 ), grants AS (
    SELECT 'group' AS kind,g.id FROM ancestors a JOIN groups g ON g.namespace_id=a.id
    WHERE g.deleted_at IS NULL
    UNION ALL
    SELECT 'project',project WHERE project IS NOT NULL
 )
 SELECT coalesce(max(m.access_level),0)::smallint FROM grants s
 JOIN members m ON m.source_type=s.kind AND m.source_id=s.id
 WHERE m.user_id=viewer AND (m.expires_at IS NULL OR m.expires_at>now()));
END
$$;

CREATE OR REPLACE FUNCTION issue_visible(viewer bigint, issue bigint) RETURNS boolean
LANGUAGE plpgsql STABLE AS $$
BEGIN
 RETURN coalesce((
    SELECT (l.level >= 10 OR p.visibility = 'internal')
       AND (NOT i.confidential OR l.level >= 20 OR i.author_id = viewer
            OR EXISTS (SELECT 1 FROM issue_assignees a WHERE a.issue_id = i.id AND a.user_id = viewer))
    FROM issues i
    JOIN projects p ON p.id = i.project_id AND p.deleted_at IS NULL AND p.issues_enabled
    CROSS JOIN LATERAL (SELECT effective_level(viewer, p.namespace_id, p.id) AS level) l
    WHERE i.id = issue
 ), false);
END
$$;

CREATE OR REPLACE FUNCTION mr_visible(viewer bigint, mr bigint) RETURNS boolean
LANGUAGE plpgsql STABLE AS $$
BEGIN
 RETURN coalesce((
    SELECT effective_level(viewer, p.namespace_id, p.id) >= 20 OR p.visibility = 'internal'
    FROM merge_requests m
    JOIN projects p ON p.id = m.project_id AND p.deleted_at IS NULL AND p.mrs_enabled
    WHERE m.id = mr
 ), false);
END
$$;

-- enrollment_due runs once per authenticated request (session and token resolution):
-- 0.94 -> 0.22 ms per call on the same data.
CREATE OR REPLACE FUNCTION enrollment_due(viewer bigint) RETURNS boolean
LANGUAGE plpgsql STABLE AS $$
BEGIN
 RETURN (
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
    ) END);
END
$$;

-- 2. Every push used to queue five jobs (create_pipeline, update_merge_requests, webhooks,
--    index_push, push_mirrors) that no worker claims: the server handles a push in
--    process. They stayed queued forever, slowed every worker poll and kept
--    bigit_jobs_oldest_due_seconds above its alert threshold. bigit-db no longer queues
--    them; drop the ones already queued.
DELETE FROM jobs WHERE state = 'queued'
    AND kind IN ('create_pipeline','update_merge_requests','webhooks','index_push','push_mirrors');
