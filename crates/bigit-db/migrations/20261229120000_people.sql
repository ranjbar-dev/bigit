-- Personal projects and user profiles (docs/DECISIONS.md "Personal projects and user
-- profiles").
--
-- Every project a person can read, with the level that decides what they see in it: their
-- role, and at least Reporter on internal projects, whose code and merge requests every
-- signed-in user reads. `member` tells a role from that. One row per project.
CREATE FUNCTION readable_projects(viewer bigint)
RETURNS TABLE(project_id bigint, level smallint, member boolean)
LANGUAGE sql STABLE AS $$
    SELECT x.id, max(x.level)::smallint, bool_or(x.member) FROM (
        SELECT p.id, g.level, true AS member FROM group_grants(viewer) g
        JOIN projects p ON p.namespace_id = g.namespace_id AND p.deleted_at IS NULL
        UNION ALL
        SELECT p.id, m.access_level, true FROM members m
        JOIN projects p ON p.id = m.source_id AND p.deleted_at IS NULL
        WHERE m.user_id = viewer AND m.source_type = 'project'
          AND (m.expires_at IS NULL OR m.expires_at > now())
        UNION ALL
        SELECT p.id, 20, false FROM projects p
        WHERE p.visibility = 'internal' AND p.deleted_at IS NULL
    ) x GROUP BY x.id
$$;

-- The contribution calendar reads one person's year; the feed already has actor_activity.
CREATE INDEX actor_calendar ON events(actor_id, created_at);
