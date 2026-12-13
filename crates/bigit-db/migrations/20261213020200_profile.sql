CREATE TABLE user_avatars (
 user_id bigint PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
 png bytea NOT NULL CHECK (octet_length(png) BETWEEN 1 AND 524288)
);
CREATE TABLE notification_settings (
 user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 source_type text, source_id bigint,
 level text NOT NULL CHECK (level IN ('global','watch','participating','mention','disabled')),
 CHECK ((source_type IS NULL AND source_id IS NULL AND level <> 'global') OR
 (source_type IS NOT NULL AND source_type IN ('group','project') AND source_id IS NOT NULL AND source_id>0)),
 UNIQUE NULLS NOT DISTINCT(user_id,source_type,source_id)
);
CREATE TABLE email_changes (
 user_id bigint PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
 email citext NOT NULL, token_hash bytea UNIQUE NOT NULL, expires_at timestamptz NOT NULL
);
GRANT SELECT, INSERT, UPDATE, DELETE ON user_avatars,notification_settings,email_changes TO bigit_app;
