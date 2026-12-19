-- Project and group avatars (ROADMAP S20, docs/SECURITY.md "Uploads"): the server's own
-- re-encoded PNG still and, for an animated avatar, its re-encoded GIF, like `user_avatars`.
-- `avatar_path` is `/-/avatars/project/<id>?v=<version>` (or `/group/`), NULL without one.
ALTER TABLE projects ADD COLUMN avatar_path text;
CREATE TABLE project_avatars (
    project_id bigint PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    png bytea NOT NULL CHECK (octet_length(png) BETWEEN 1 AND 524288),
    gif bytea CHECK (gif IS NULL OR octet_length(gif) BETWEEN 1 AND 2097152)
);
CREATE TABLE group_avatars (
    group_id bigint PRIMARY KEY REFERENCES groups(id) ON DELETE CASCADE,
    png bytea NOT NULL CHECK (octet_length(png) BETWEEN 1 AND 524288),
    gif bytea CHECK (gif IS NULL OR octet_length(gif) BETWEEN 1 AND 2097152)
);
GRANT SELECT, INSERT, UPDATE, DELETE ON project_avatars, group_avatars TO bigit_app;
