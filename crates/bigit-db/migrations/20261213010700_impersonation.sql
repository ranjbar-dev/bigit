ALTER TABLE sessions ADD COLUMN impersonator_id bigint REFERENCES users(id),
    ADD CONSTRAINT impersonation_limits CHECK (
        impersonator_id IS NULL OR (impersonator_id <> user_id AND sudo_until IS NULL
        AND expires_at <= created_at + interval '15 minutes')
    );
CREATE INDEX active_impersonations ON sessions(impersonator_id) WHERE impersonator_id IS NOT NULL AND revoked_at IS NULL;

-- The existing two-column indexes also support reverse scans.
DROP INDEX audit_by_action;
DROP INDEX audit_by_actor;
