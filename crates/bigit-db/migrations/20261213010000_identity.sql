CREATE EXTENSION IF NOT EXISTS citext;
CREATE EXTENSION IF NOT EXISTS pgcrypto;
REVOKE CREATE ON SCHEMA public FROM PUBLIC;

CREATE TABLE users (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    username citext UNIQUE NOT NULL CHECK (username::text ~ '^[a-zA-Z0-9][a-zA-Z0-9_-]{0,62}$'),
    email citext UNIQUE NOT NULL CHECK (length(email::text) BETWEEN 3 AND 254),
    name text NOT NULL CHECK (length(name) BETWEEN 1 AND 128),
    avatar_path text,
    password_hash text,
    is_admin boolean NOT NULL DEFAULT false,
    state text NOT NULL DEFAULT 'pending' CHECK (state IN ('active','blocked','pending')),
    is_bot boolean NOT NULL DEFAULT false,
    email_verified_at timestamptz,
    totp_secret_enc bytea,
    totp_enabled_at timestamptz,
    totp_last_step bigint,
    two_factor_required_since timestamptz,
    last_login_at timestamptz,
    failed_attempts integer NOT NULL DEFAULT 0,
    locked_until timestamptz,
    locale text NOT NULL DEFAULT 'en',
    theme text NOT NULL DEFAULT 'system' CHECK (theme IN ('system','light','dark')),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE user_emails (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    email citext UNIQUE NOT NULL, verified_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE recovery_codes (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    code_hash bytea NOT NULL, used_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (user_id, code_hash)
);
CREATE TABLE webauthn_credentials (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name text NOT NULL, credential_id bytea UNIQUE NOT NULL, passkey jsonb NOT NULL,
    last_used_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE sessions (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash)=32),
    csrf_hash bytea NOT NULL CHECK (octet_length(csrf_hash)=32),
    ip inet, user_agent text,
    mfa_verified boolean NOT NULL DEFAULT false,
    sudo_until timestamptz, last_seen_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL, revoked_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (expires_at <= created_at + interval '30 days')
);
CREATE INDEX active_sessions ON sessions(user_id) WHERE revoked_at IS NULL;
CREATE TABLE personal_access_tokens (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name text NOT NULL, token_hash bytea UNIQUE NOT NULL CHECK (octet_length(token_hash)=32),
    token_prefix text NOT NULL CHECK (length(token_prefix)=8), scopes text[] NOT NULL,
    expires_at timestamptz NOT NULL, last_used_at timestamptz, revoked_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (expires_at > created_at AND expires_at <= created_at + interval '365 days'),
    CHECK (cardinality(scopes)>0 AND scopes <@ ARRAY['read_api','api','read_repository','write_repository',
        'read_registry','write_registry','read_package','write_package'])
);
CREATE TABLE invitations (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    email citext NOT NULL, invited_by bigint REFERENCES users(id),
    target_type text NOT NULL, target_id bigint NOT NULL, access_level smallint,
    token_hash bytea UNIQUE NOT NULL CHECK (octet_length(token_hash)=32),
    expires_at timestamptz NOT NULL, accepted_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE password_resets (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_hash bytea UNIQUE NOT NULL CHECK (octet_length(token_hash)=32),
    expires_at timestamptz NOT NULL, used_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE instance_settings (
    key text PRIMARY KEY, value jsonb NOT NULL, updated_by bigint REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE rate_limit_buckets (
    key text PRIMARY KEY, tokens real NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE audit_events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    occurred_at timestamptz NOT NULL DEFAULT now(),
    actor_id bigint REFERENCES users(id), actor_ip inet, actor_ua text,
    action text NOT NULL, entity_type text NOT NULL, entity_id bigint,
    details jsonb NOT NULL DEFAULT '{}',
    prev_hash bytea NOT NULL, row_hash bytea UNIQUE NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX audit_time ON audit_events(occurred_at DESC);
CREATE INDEX audit_actor ON audit_events(actor_id);
-- Serialize before identity allocation, including concurrent inserts from multiple processes.
CREATE FUNCTION audit_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'audit events are immutable';
    END IF;
    PERFORM pg_advisory_xact_lock(221917082);
    RETURN NULL;
END $$;
CREATE TRIGGER audit_guard BEFORE INSERT OR UPDATE OR DELETE OR TRUNCATE ON audit_events
    FOR EACH STATEMENT EXECUTE FUNCTION audit_guard();
CREATE FUNCTION chain_event() RETURNS trigger LANGUAGE plpgsql SET timezone='UTC' SET search_path=pg_catalog,public AS $$
BEGIN
    SELECT row_hash INTO NEW.prev_hash FROM public.audit_events ORDER BY id DESC LIMIT 1;
    NEW.prev_hash := coalesce(NEW.prev_hash,decode(repeat('00',32),'hex'));
    NEW.row_hash := public.digest(NEW.prev_hash || convert_to(
        (to_jsonb(NEW) - 'prev_hash' - 'row_hash')::text,'UTF8'),'sha256');
    RETURN NEW;
END $$;
CREATE TRIGGER audit_chain BEFORE INSERT ON audit_events FOR EACH ROW EXECUTE FUNCTION chain_event();
GRANT SELECT ON audit_events TO bigit_app;
GRANT INSERT (actor_id,actor_ip,actor_ua,action,entity_type,entity_id,details) ON audit_events TO bigit_app;
GRANT SELECT, INSERT, UPDATE ON users, user_emails, sessions, personal_access_tokens,
    invitations, password_resets, instance_settings TO bigit_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON recovery_codes, webauthn_credentials, rate_limit_buckets TO bigit_app;
