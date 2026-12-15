-- Limited group visibility through access inside the group (docs/SECURITY.md §2,
-- "Limited group visibility"; GitLab CE GroupPolicy `has_projects`).
--
-- The full paths of the projects and groups a person is a direct, unexpired member of.
-- A group whose full path is a strict prefix of one of these paths is visible to the
-- person in a limited way: it never raises their access level and is not inherited by
-- anything else in the group. Deleted projects and groups do not count (deleting a group
-- also deletes its subtree). Bot users (project, deploy and AI tokens) get nothing.
--
-- Cost: one index range scan of `member_lookup` per member kind plus a primary key lookup
-- per membership; the path test is a string comparison. Callers pass a constant viewer,
-- so the function runs once per statement.
CREATE FUNCTION member_paths(viewer bigint) RETURNS TABLE(path text)
LANGUAGE sql STABLE AS $$
    SELECT p.full_path::text FROM members m
    JOIN projects p ON p.id = m.source_id AND p.deleted_at IS NULL
    WHERE m.user_id = viewer AND m.source_type = 'project'
      AND (m.expires_at IS NULL OR m.expires_at > now())
      AND NOT EXISTS (SELECT 1 FROM users u WHERE u.id = viewer AND u.is_bot)
    UNION ALL
    SELECT n.full_path::text FROM members m
    JOIN groups g ON g.id = m.source_id AND g.deleted_at IS NULL
    JOIN namespaces n ON n.id = g.namespace_id
    WHERE m.user_id = viewer AND m.source_type = 'group'
      AND (m.expires_at IS NULL OR m.expires_at > now())
      AND NOT EXISTS (SELECT 1 FROM users u WHERE u.id = viewer AND u.is_bot)
$$;

-- effective_level, same result, probing the viewer's memberships per grant. PL/pgSQL
-- switches to a generic plan after five calls, and the generic plan estimates one
-- membership per viewer: for a person with hundreds of memberships it scanned `groups`
-- once per membership (measured: 321 memberships, 14775 buffers, 86 ms per call on a
-- scratch database with 4012 groups; docs/DECISIONS.md "Limited group visibility").
-- With the grants materialized and joined laterally, the generic plan reads the grants
-- and the viewer's memberships once each (55 buffers, 0.7 ms on the same data).
CREATE OR REPLACE FUNCTION effective_level(viewer bigint,ns bigint,project bigint)
RETURNS smallint LANGUAGE plpgsql STABLE AS $$
BEGIN
 RETURN (
 WITH RECURSIVE ancestors(id,parent_id) AS (
    SELECT n.id,n.parent_id FROM namespaces n WHERE n.id=ns
    UNION ALL
    SELECT n.id,n.parent_id FROM ancestors a JOIN namespaces n ON n.id=a.parent_id
 ), grants AS MATERIALIZED (
    SELECT 'group' AS kind,g.id FROM ancestors a JOIN groups g ON g.namespace_id=a.id
    WHERE g.deleted_at IS NULL
    UNION ALL
    SELECT 'project',project WHERE project IS NOT NULL
 )
 SELECT coalesce(max(m.access_level),0)::smallint FROM grants s
 CROSS JOIN LATERAL (SELECT m.access_level FROM members m
    WHERE m.user_id=viewer AND m.source_type=s.kind AND m.source_id=s.id
    AND (m.expires_at IS NULL OR m.expires_at>now())) m);
END
$$;
