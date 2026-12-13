CREATE INDEX session_pages ON sessions(user_id,id) WHERE revoked_at IS NULL;
DROP INDEX active_sessions;
CREATE INDEX ssh_user_keys ON ssh_keys(user_id,id);
CREATE INDEX gpg_user_keys ON gpg_keys(user_id,id);
CREATE INDEX user_tokens ON personal_access_tokens(user_id,id) WHERE revoked_at IS NULL;
CREATE INDEX user_passkeys ON webauthn_credentials(user_id,id);
