-- M4 CI/CD: pipelines, stages and jobs, job traces, artifacts, caches, variables,
-- schedules, trigger tokens, runners, registration tokens, commit statuses and
-- resource-group locks. Job tokens are `repository_tokens` rows of kind 'job' (M2).

ALTER TABLE projects
    ADD COLUMN ci_default_timeout_s integer NOT NULL DEFAULT 3600
        CHECK (ci_default_timeout_s BETWEEN 600 AND 2592000),
    ADD COLUMN ci_auto_cancel_pending boolean NOT NULL DEFAULT true;

CREATE TABLE ci_pipelines (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    iid bigint NOT NULL CHECK (iid > 0),
    ref text NOT NULL CHECK (octet_length(ref) BETWEEN 1 AND 255),
    tag boolean NOT NULL DEFAULT false,
    sha text NOT NULL CHECK (sha ~ '^[0-9a-f]{40}$'),
    before_sha text CHECK (before_sha ~ '^[0-9a-f]{40}$'),
    source text NOT NULL CHECK (source IN ('push','merge_request_event','web','schedule','api','trigger','ai')),
    mr_id bigint REFERENCES merge_requests(id) ON DELETE SET NULL,
    schedule_id bigint,
    status text NOT NULL CHECK (status IN ('created','pending','running','success','failed','canceled','skipped','manual','scheduled')),
    warnings boolean NOT NULL DEFAULT false,
    protected boolean NOT NULL DEFAULT false,
    name text CHECK (octet_length(name) <= 255),
    -- Predefined-variable facts (bigit_ci::PipelineInfo); nothing secret.
    info jsonb NOT NULL,
    yaml_errors text CHECK (octet_length(yaml_errors) <= 65536),
    -- Schedule, trigger or manual-run variables: sealed JSON (AD ci_pipelines:variables_enc:<id>).
    variables_enc bytea,
    user_id bigint REFERENCES users(id),
    started_at timestamptz,
    finished_at timestamptz,
    duration_s integer,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, iid)
);
CREATE INDEX ci_pipelines_pages ON ci_pipelines(project_id, id DESC);
CREATE INDEX ci_pipelines_by_ref ON ci_pipelines(project_id, ref, id DESC);
CREATE INDEX ci_pipelines_by_sha ON ci_pipelines(project_id, sha, id DESC);
CREATE INDEX ci_pipelines_by_status ON ci_pipelines(project_id, status, id DESC);
CREATE INDEX ci_pipelines_by_mr ON ci_pipelines(mr_id, id DESC) WHERE mr_id IS NOT NULL;
CREATE INDEX ci_pipelines_active ON ci_pipelines(project_id, ref, id)
    WHERE status IN ('created','pending','running','manual','scheduled');

-- Push and merge request pipeline creation requests (outbox), written by post-receive
-- and processed off the push path. At most one per (project, sha, ref, source, mr).
CREATE TABLE ci_pipeline_requests (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    ref text NOT NULL CHECK (octet_length(ref) BETWEEN 1 AND 255),
    tag boolean NOT NULL,
    sha text NOT NULL CHECK (sha ~ '^[0-9a-f]{40}$'),
    before_sha text CHECK (before_sha ~ '^[0-9a-f]{40}$'),
    source text NOT NULL CHECK (source IN ('push','merge_request_event')),
    mr_id bigint NOT NULL DEFAULT 0,
    user_id bigint NOT NULL REFERENCES users(id),
    state text NOT NULL DEFAULT 'queued' CHECK (state IN ('queued','done')),
    attempts smallint NOT NULL DEFAULT 0,
    locked_until timestamptz,
    pipeline_id bigint REFERENCES ci_pipelines(id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, sha, ref, source, mr_id)
);
CREATE INDEX ci_pipeline_requests_due ON ci_pipeline_requests(id) WHERE state = 'queued';

CREATE TABLE ci_stages (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    pipeline_id bigint NOT NULL REFERENCES ci_pipelines(id) ON DELETE CASCADE,
    name text NOT NULL CHECK (octet_length(name) BETWEEN 1 AND 255),
    position integer NOT NULL CHECK (position >= 0),
    status text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (pipeline_id, position)
);

CREATE TABLE ci_runners (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    runner_type text NOT NULL CHECK (runner_type IN ('instance','group','project')),
    description text NOT NULL DEFAULT '' CHECK (char_length(description) <= 255),
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    token_prefix text NOT NULL CHECK (length(token_prefix) = 8),
    tags text[] NOT NULL DEFAULT '{}' CHECK (cardinality(tags) <= 50),
    run_untagged boolean NOT NULL DEFAULT true,
    locked boolean NOT NULL DEFAULT false,
    paused boolean NOT NULL DEFAULT false,
    -- GitLab's access_level=ref_protected: only jobs of protected refs.
    protected_only boolean NOT NULL DEFAULT false,
    executors text[] NOT NULL DEFAULT '{}' CHECK (executors <@ ARRAY['docker','shell','agent']),
    max_concurrent integer NOT NULL DEFAULT 1 CHECK (max_concurrent BETWEEN 1 AND 1000),
    maximum_timeout_s integer CHECK (maximum_timeout_s BETWEEN 600 AND 2592000),
    version text CHECK (char_length(version) <= 64),
    platform text CHECK (char_length(platform) <= 64),
    architecture text CHECK (char_length(architecture) <= 64),
    ip_address text CHECK (char_length(ip_address) <= 64),
    contacted_at timestamptz,
    created_by bigint REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ci_runners_by_type ON ci_runners(runner_type, id);

CREATE TABLE ci_runner_scopes (
    runner_id bigint NOT NULL REFERENCES ci_runners(id) ON DELETE CASCADE,
    group_id bigint REFERENCES groups(id) ON DELETE CASCADE,
    project_id bigint REFERENCES projects(id) ON DELETE CASCADE,
    CHECK ((group_id IS NULL) <> (project_id IS NULL))
);
CREATE UNIQUE INDEX ci_runner_scope_groups ON ci_runner_scopes(runner_id, group_id) WHERE group_id IS NOT NULL;
CREATE UNIQUE INDEX ci_runner_scope_projects ON ci_runner_scopes(runner_id, project_id) WHERE project_id IS NOT NULL;
CREATE INDEX ci_runner_scopes_group ON ci_runner_scopes(group_id, runner_id) WHERE group_id IS NOT NULL;
CREATE INDEX ci_runner_scopes_project ON ci_runner_scopes(project_id, runner_id) WHERE project_id IS NOT NULL;

CREATE TABLE ci_runner_registration_tokens (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    scope_type text NOT NULL CHECK (scope_type IN ('instance','group','project')),
    scope_id bigint,
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    token_prefix text NOT NULL CHECK (length(token_prefix) = 8),
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz,
    created_by bigint REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((scope_type = 'instance') = (scope_id IS NULL))
);
-- One live token per scope; rotation revokes the previous one.
CREATE UNIQUE INDEX ci_registration_live ON ci_runner_registration_tokens(scope_type, coalesce(scope_id, 0))
    WHERE revoked_at IS NULL;

CREATE TABLE ci_jobs (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    pipeline_id bigint NOT NULL REFERENCES ci_pipelines(id) ON DELETE CASCADE,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    stage_id bigint NOT NULL REFERENCES ci_stages(id) ON DELETE CASCADE,
    stage_position integer NOT NULL,
    name text NOT NULL CHECK (octet_length(name) BETWEEN 1 AND 255),
    status text NOT NULL CHECK (status IN ('created','pending','running','success','failed','canceled','skipped','manual','scheduled')),
    when_ text NOT NULL CHECK (when_ IN ('on_success','on_failure','always','manual','delayed')),
    start_in_s integer CHECK (start_in_s >= 0),
    allow_failure boolean NOT NULL DEFAULT false,
    -- A retried job is replaced by its clone (retried_from_id points back).
    retried boolean NOT NULL DEFAULT false,
    retried_from_id bigint REFERENCES ci_jobs(id) ON DELETE SET NULL,
    auto_retries smallint NOT NULL DEFAULT 0,
    needs text[],
    tags text[] NOT NULL DEFAULT '{}',
    resource_group text CHECK (octet_length(resource_group) <= 255),
    interruptible boolean NOT NULL DEFAULT false,
    executor_kind text NOT NULL DEFAULT 'default' CHECK (executor_kind IN ('default','agent')),
    spec jsonb NOT NULL,
    protected boolean NOT NULL DEFAULT false,
    runner_id bigint REFERENCES ci_runners(id) ON DELETE SET NULL,
    user_id bigint REFERENCES users(id),
    timeout_s integer,
    queued_at timestamptz,
    run_at timestamptz,
    started_at timestamptz,
    finished_at timestamptz,
    last_seen_at timestamptz,
    -- A running job asked to stop (user cancel or timeout). It stays `running` while the
    -- runner runs after_script (≤300 s), then reports its final state.
    cancel_requested_at timestamptz,
    cancel_reason text CHECK (cancel_reason IN ('canceled','timeout')),
    failure_reason text,
    exit_code integer,
    coverage numeric(6,2),
    trace_size bigint NOT NULL DEFAULT 0,
    trace_checksum text,
    erased_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ci_jobs_by_pipeline ON ci_jobs(pipeline_id, stage_position, id);
CREATE INDEX ci_jobs_by_project ON ci_jobs(project_id, id DESC);
-- The runner queue: pending jobs, oldest first.
CREATE INDEX ci_jobs_queue ON ci_jobs(id) INCLUDE (project_id, protected, executor_kind)
    WHERE status = 'pending';
CREATE INDEX ci_jobs_running ON ci_jobs(runner_id) WHERE status = 'running';
CREATE INDEX ci_jobs_heartbeat ON ci_jobs(last_seen_at) WHERE status = 'running';
CREATE INDEX ci_jobs_delayed ON ci_jobs(run_at) WHERE status = 'scheduled';
CREATE INDEX ci_jobs_stale_pending ON ci_jobs(queued_at) WHERE status = 'pending';
CREATE INDEX ci_jobs_retried_from ON ci_jobs(retried_from_id) WHERE retried_from_id IS NOT NULL;

-- Live trace: contiguous appends (offset, bytes). The total is ci_jobs.trace_size.
CREATE TABLE ci_job_trace_chunks (
    job_id bigint NOT NULL REFERENCES ci_jobs(id) ON DELETE CASCADE,
    "offset" bigint NOT NULL CHECK ("offset" >= 0),
    data bytea NOT NULL CHECK (octet_length(data) BETWEEN 1 AND 1048576),
    PRIMARY KEY (job_id, "offset")
);

CREATE TABLE ci_job_artifacts (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    job_id bigint NOT NULL REFERENCES ci_jobs(id) ON DELETE CASCADE,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('archive','junit')),
    file_format text NOT NULL CHECK (file_format IN ('zip','gzip')),
    size bigint NOT NULL CHECK (size >= 0),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    -- junit: the parsed summary (the raw report is not kept).
    report jsonb,
    expire_at timestamptz,
    locked boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (job_id, kind)
);
CREATE INDEX ci_job_artifacts_expiry ON ci_job_artifacts(expire_at) WHERE expire_at IS NOT NULL AND NOT locked;

-- Caches are separated by `protected` (GitLab: protected refs never read caches that
-- unprotected refs wrote). Objects live in storage under a random secret.
CREATE TABLE ci_cache_entries (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    protected boolean NOT NULL,
    key text NOT NULL CHECK (octet_length(key) BETWEEN 1 AND 255),
    secret text NOT NULL UNIQUE CHECK (secret ~ '^[0-9a-f]{32}$'),
    size bigint NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, protected, key)
);
CREATE INDEX ci_cache_age ON ci_cache_entries(updated_at);

CREATE TABLE ci_variables (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    scope_type text NOT NULL CHECK (scope_type IN ('instance','group','project')),
    scope_id bigint NOT NULL DEFAULT 0,
    key text NOT NULL CHECK (key ~ '^[A-Za-z0-9_]{1,255}$'),
    -- Sealed value (AD ci_variables:value_enc:<id>).
    value_enc bytea NOT NULL,
    description text CHECK (char_length(description) <= 255),
    masked boolean NOT NULL DEFAULT false,
    protected boolean NOT NULL DEFAULT false,
    raw boolean NOT NULL DEFAULT false,
    var_type text NOT NULL DEFAULT 'env_var' CHECK (var_type IN ('env_var','file')),
    environment_scope text NOT NULL DEFAULT '*' CHECK (octet_length(environment_scope) BETWEEN 1 AND 255),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((scope_type = 'instance') = (scope_id = 0)),
    UNIQUE (scope_type, scope_id, key, environment_scope)
);

CREATE TABLE ci_pipeline_schedules (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    description text NOT NULL CHECK (char_length(description) BETWEEN 1 AND 255),
    ref text NOT NULL CHECK (octet_length(ref) BETWEEN 1 AND 255),
    cron text NOT NULL CHECK (octet_length(cron) BETWEEN 1 AND 255),
    cron_timezone text NOT NULL DEFAULT 'UTC' CHECK (octet_length(cron_timezone) BETWEEN 1 AND 64),
    active boolean NOT NULL DEFAULT true,
    next_run_at timestamptz,
    owner_id bigint REFERENCES users(id),
    last_pipeline_id bigint REFERENCES ci_pipelines(id) ON DELETE SET NULL,
    deactivated_reason text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ci_schedules_due ON ci_pipeline_schedules(next_run_at) WHERE active;
CREATE INDEX ci_schedules_pages ON ci_pipeline_schedules(project_id, id);

CREATE TABLE ci_schedule_variables (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    schedule_id bigint NOT NULL REFERENCES ci_pipeline_schedules(id) ON DELETE CASCADE,
    key text NOT NULL CHECK (key ~ '^[A-Za-z0-9_]{1,255}$'),
    -- Sealed value (AD ci_schedule_variables:value_enc:<id>).
    value_enc bytea NOT NULL,
    var_type text NOT NULL DEFAULT 'env_var' CHECK (var_type IN ('env_var','file')),
    UNIQUE (schedule_id, key)
);

CREATE TABLE ci_trigger_tokens (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    description text NOT NULL CHECK (char_length(description) BETWEEN 1 AND 255),
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    token_prefix text NOT NULL CHECK (length(token_prefix) = 8),
    owner_id bigint NOT NULL REFERENCES users(id),
    last_used_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ci_trigger_pages ON ci_trigger_tokens(project_id, id);

CREATE TABLE commit_statuses (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    sha text NOT NULL CHECK (sha ~ '^[0-9a-f]{40}$'),
    ref text NOT NULL DEFAULT '' CHECK (octet_length(ref) <= 255),
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 255),
    status text NOT NULL CHECK (status IN ('pending','running','success','failed','canceled','skipped')),
    description text CHECK (char_length(description) <= 255),
    target_url text CHECK (char_length(target_url) <= 2048),
    pipeline_id bigint REFERENCES ci_pipelines(id) ON DELETE SET NULL,
    user_id bigint REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, sha, ref, name)
);

-- resource_group mutex: one running job per (project, group).
CREATE TABLE ci_resource_locks (
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name text NOT NULL,
    job_id bigint NOT NULL UNIQUE REFERENCES ci_jobs(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id, name)
);

-- Readers of a project's pipelines (GitLab: Reporter+, or any signed-in user of an
-- internal project). Instance admins get no implicit access.
CREATE FUNCTION ci_project_visible(viewer bigint, project bigint) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT 1 FROM projects p JOIN users u ON u.id = viewer AND u.state = 'active'
        WHERE p.id = project AND p.deleted_at IS NULL AND p.ci_enabled
          AND (effective_level(viewer, p.namespace_id, p.id) >= 20 OR p.visibility = 'internal')
    )
$$;

ALTER TABLE ci_pipelines ADD CONSTRAINT ci_pipelines_schedule_fk
    FOREIGN KEY (schedule_id) REFERENCES ci_pipeline_schedules(id) ON DELETE SET NULL;
-- Job tokens (M2 table) die with their job.
ALTER TABLE repository_tokens ADD CONSTRAINT repository_tokens_job_fk
    FOREIGN KEY (job_id) REFERENCES ci_jobs(id) ON DELETE CASCADE NOT VALID;
CREATE INDEX ci_pipelines_by_schedule ON ci_pipelines(schedule_id) WHERE schedule_id IS NOT NULL;

-- Realtime: `pipeline:<id>:updated`, `pipeline:<id>:jobs`, `job:<id>:updated`,
-- `job:<id>:trace` (ids only, delivered on commit).
CREATE FUNCTION realtime_pipeline() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM realtime_event('pipeline:' || NEW.id, 'updated');
    RETURN NULL;
END $$;
CREATE TRIGGER ci_pipeline_realtime AFTER INSERT OR UPDATE ON ci_pipelines
    FOR EACH ROW EXECUTE FUNCTION realtime_pipeline();

CREATE FUNCTION realtime_job() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' OR OLD.status IS DISTINCT FROM NEW.status
       OR OLD.erased_at IS DISTINCT FROM NEW.erased_at OR OLD.retried IS DISTINCT FROM NEW.retried THEN
        PERFORM realtime_event('job:' || NEW.id, 'updated');
        PERFORM realtime_event('pipeline:' || NEW.pipeline_id, 'jobs');
    END IF;
    IF TG_OP = 'UPDATE' AND OLD.trace_size IS DISTINCT FROM NEW.trace_size THEN
        PERFORM realtime_event('job:' || NEW.id, 'trace');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER ci_job_realtime AFTER INSERT OR UPDATE ON ci_jobs
    FOR EACH ROW EXECUTE FUNCTION realtime_job();

GRANT SELECT, INSERT, UPDATE, DELETE ON ci_pipelines, ci_pipeline_requests, ci_stages, ci_jobs,
    ci_job_trace_chunks, ci_job_artifacts, ci_cache_entries, ci_variables, ci_pipeline_schedules,
    ci_schedule_variables, ci_trigger_tokens, ci_runners, ci_runner_scopes,
    ci_runner_registration_tokens, commit_statuses, ci_resource_locks TO bigit_app;
