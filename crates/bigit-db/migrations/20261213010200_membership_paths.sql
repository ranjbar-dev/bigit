CREATE INDEX namespace_children ON namespaces(parent_id,id);
CREATE INDEX group_namespace ON groups(namespace_id,id) WHERE deleted_at IS NULL;
CREATE INDEX projects_by_namespace ON projects(namespace_id,id) WHERE deleted_at IS NULL;
CREATE INDEX projects_internal ON projects(id) WHERE visibility='internal' AND deleted_at IS NULL;
CREATE INDEX member_lookup ON members(user_id,source_type,source_id) INCLUDE(access_level,expires_at);

-- Expand the actor's direct grants downwards once per list, independent of page size.
CREATE FUNCTION group_grants(viewer bigint)
RETURNS TABLE(group_id bigint,namespace_id bigint,level smallint)
LANGUAGE sql STABLE AS $$
 WITH RECURSIVE inherited(gid,nid,role) AS (
   SELECT g.id,g.namespace_id,m.access_level FROM members m
   JOIN groups g ON g.id=m.source_id AND g.deleted_at IS NULL
   WHERE m.source_type='group' AND m.user_id=viewer AND (m.expires_at IS NULL OR m.expires_at>now())
   UNION ALL
   SELECT g.id,n.id,i.role FROM inherited i
   JOIN namespaces n ON n.parent_id=i.nid
   JOIN groups g ON g.namespace_id=n.id AND g.deleted_at IS NULL
 )
 SELECT gid,nid,max(role) FROM inherited GROUP BY gid,nid
$$;

-- Single-resource policy checks visit at most ten ancestors.
CREATE FUNCTION effective_level(viewer bigint,ns bigint,project bigint)
RETURNS smallint LANGUAGE sql STABLE AS $$
 WITH RECURSIVE ancestors(id,parent_id) AS (
    SELECT id,parent_id FROM namespaces WHERE id=ns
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
 WHERE m.user_id=viewer AND (m.expires_at IS NULL OR m.expires_at>now())
$$;

CREATE FUNCTION unique_route() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended(lower(NEW.full_path::text),0));
    IF (TG_TABLE_NAME='namespaces' AND EXISTS (SELECT FROM projects WHERE full_path=NEW.full_path))
       OR (TG_TABLE_NAME='projects' AND EXISTS (SELECT FROM namespaces WHERE full_path=NEW.full_path))
       OR EXISTS (SELECT FROM redirect_routes WHERE source_path=NEW.full_path) THEN
        RAISE unique_violation USING MESSAGE='route taken';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER unique_project_path BEFORE INSERT OR UPDATE OF full_path ON projects
    FOR EACH ROW EXECUTE FUNCTION unique_route();
CREATE TRIGGER unique_namespace_path BEFORE INSERT OR UPDATE OF full_path ON namespaces
    FOR EACH ROW EXECUTE FUNCTION unique_route();
