-- Project-scoped credentials cannot authenticate a browser session.
CREATE TABLE repository_tokens (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    user_id bigint NOT NULL REFERENCES users(id),
    kind text NOT NULL CHECK(kind IN ('project','deploy','job')),
    name text NOT NULL CHECK(length(name) BETWEEN 1 AND 100),
    token_hash bytea NOT NULL UNIQUE CHECK(octet_length(token_hash)=32),
    token_prefix text NOT NULL CHECK(length(token_prefix)=8),
    scopes text[] NOT NULL CHECK(cardinality(scopes)>0 AND scopes <@ ARRAY['read_repository','write_repository','read_registry','write_registry','read_package','write_package']),
    job_id bigint,
    expires_at timestamptz NOT NULL,
    last_used_at timestamptz, revoked_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK(expires_at>created_at AND expires_at<=created_at+interval '365 days'),
    CHECK((kind='job')=(job_id IS NOT NULL)),
    CHECK(kind<>'job' OR NOT ('write_repository'=ANY(scopes)))
);
CREATE INDEX repository_credential_pages ON repository_tokens(project_id,kind,id) WHERE revoked_at IS NULL;
CREATE UNIQUE INDEX active_job_credentials ON repository_tokens(job_id) WHERE job_id IS NOT NULL AND revoked_at IS NULL;
GRANT SELECT,INSERT,UPDATE ON repository_tokens TO bigit_app;
