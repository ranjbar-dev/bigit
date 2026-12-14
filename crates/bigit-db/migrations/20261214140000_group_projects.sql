-- A group's projects by name (GET /groups/:id/projects?order_by=name): an ordered range
-- scan per namespace instead of reading and sorting every project of the namespace.
-- Creation order is already served by projects_by_namespace(namespace_id,id).
CREATE INDEX projects_by_namespace_name ON projects(namespace_id,name,id) WHERE deleted_at IS NULL;
