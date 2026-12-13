CREATE TABLE jobs (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    kind text NOT NULL CHECK (kind ~ '^[a-z][a-z_]{0,63}$'),
    payload jsonb NOT NULL,
    run_at timestamptz NOT NULL DEFAULT now(),
    attempts integer NOT NULL DEFAULT 0,
    max_attempts integer NOT NULL DEFAULT 5 CHECK (max_attempts BETWEEN 1 AND 20),
    locked_by text,
    locked_until timestamptz,
    last_error text,
    state text NOT NULL DEFAULT 'queued' CHECK (state IN ('queued','running','completed','dead')),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (attempts BETWEEN 0 AND max_attempts),
    CHECK ((locked_by IS NOT NULL) = (state = 'running')),
    CHECK ((locked_until IS NOT NULL) = (state = 'running'))
);
CREATE INDEX jobs_due ON jobs (state, run_at, id) WHERE state = 'queued';
CREATE INDEX jobs_expired ON jobs (locked_until) WHERE state = 'running';

DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'bigit_app') THEN
        CREATE ROLE bigit_app NOLOGIN;
    END IF;
END $$;
GRANT SELECT, INSERT, UPDATE ON jobs TO bigit_app;
