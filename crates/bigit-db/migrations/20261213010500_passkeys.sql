ALTER TABLE users ADD COLUMN webauthn_handle uuid NOT NULL UNIQUE DEFAULT gen_random_uuid();
CREATE TABLE webauthn_challenges (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    token_hash bytea UNIQUE NOT NULL CHECK(octet_length(token_hash)=32),
    session_id bigint REFERENCES sessions(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK(kind IN ('register','login','mfa')),
    state jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL DEFAULT now()+interval '5 minutes'
);
CREATE INDEX webauthn_expiry ON webauthn_challenges(expires_at);
GRANT SELECT, INSERT, DELETE ON webauthn_challenges TO bigit_app;
ALTER TABLE groups ADD COLUMN two_factor_grace_days integer NOT NULL DEFAULT 7 CHECK(two_factor_grace_days BETWEEN 0 AND 30);
ALTER TABLE groups ADD COLUMN enforcement_started_at timestamptz;
CREATE INDEX audit_action_page ON audit_events(action,id);
CREATE INDEX audit_actor_page ON audit_events(actor_id,id);
