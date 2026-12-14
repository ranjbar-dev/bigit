-- M8 AI assist (docs/AI_AGENTS.md): the `bigit-bot` system user, AI tasks, per-project AI
-- settings, the restricted AI job token (`repository_tokens.kind = 'ai_job'`), and the CI
-- changes that keep AI pipelines out of commit statuses, merge checks and webhooks.

-- The bot is a real, non-login user: no password, no e-mail that can receive mail, never
-- an administrator. The username is taken here so nobody can register or rename onto it.
INSERT INTO users(username, email, name, is_bot, state, email_verified_at)
VALUES ('bigit-bot', 'bigit-bot@bots.invalid', 'BiGit Bot', true, 'active', NULL);
-- Its user namespace keeps the path from being taken by a group.
INSERT INTO namespaces(kind, path, full_path, owner_user_id, depth)
SELECT 'user', 'bigit-bot', 'bigit-bot', id, 1 FROM users WHERE username = 'bigit-bot';

-- The bot row cannot be renamed, given a password or administrator rights, or turned into
-- a normal account; no other user can take its name.
CREATE FUNCTION ai_bot_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF OLD.username = 'bigit-bot' AND OLD.is_bot THEN
            RAISE EXCEPTION 'the bigit-bot user cannot be deleted';
        END IF;
        RETURN OLD;
    END IF;
    IF OLD.username = 'bigit-bot' AND OLD.is_bot THEN
        IF NEW.username IS DISTINCT FROM OLD.username OR NOT NEW.is_bot OR NEW.is_admin
           OR NEW.password_hash IS NOT NULL OR NEW.totp_secret_enc IS NOT NULL THEN
            RAISE EXCEPTION 'the bigit-bot user is immutable';
        END IF;
    ELSIF lower(NEW.username::text) = 'bigit-bot' THEN
        RAISE EXCEPTION 'the username bigit-bot is reserved';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER users_ai_bot_guard BEFORE UPDATE OR DELETE ON users
    FOR EACH ROW EXECUTE FUNCTION ai_bot_guard();

-- The bot's id (stable for the life of the instance).
CREATE FUNCTION ai_bot_id() RETURNS bigint LANGUAGE sql STABLE AS $$
    SELECT id FROM users WHERE username = 'bigit-bot' AND is_bot
$$;

-- The bot is never a member of anything: its only access is the live AI job token of a
-- task (repository_tokens.kind = 'ai_job'), for that task's project.
CREATE FUNCTION ai_bot_member_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.user_id = ai_bot_id() THEN
        RAISE EXCEPTION 'the bigit-bot user cannot be a member';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER members_ai_bot_guard BEFORE INSERT OR UPDATE ON members
    FOR EACH ROW EXECUTE FUNCTION ai_bot_member_guard();

-- Project AI settings (Project settings -> AI). `ai_backend` and `ai_auto_review` exist since M1.
ALTER TABLE projects
    ADD COLUMN ai_enabled boolean NOT NULL DEFAULT false,
    ADD COLUMN ai_kinds text[] NOT NULL DEFAULT ARRAY['mr_review','mention_answer','implement_issue',
        'fix_pipeline','mr_description','release_notes','triage','ci_convert','cve_fix']
        CHECK (ai_kinds <@ ARRAY['mr_review','mention_answer','implement_issue','fix_pipeline',
        'mr_description','release_notes','triage','ci_convert','cve_fix']),
    ADD COLUMN ai_daily_limit integer CHECK (ai_daily_limit BETWEEN 1 AND 10000),
    ADD COLUMN ai_user_daily_limit integer CHECK (ai_user_daily_limit BETWEEN 1 AND 10000);

CREATE TABLE ai_tasks (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('mr_review','mention_answer','implement_issue','fix_pipeline',
        'mr_description','release_notes','triage','ci_convert','cve_fix')),
    backend text NOT NULL CHECK (backend IN ('claude','codex')),
    requested_by bigint NOT NULL REFERENCES users(id),
    -- `api` (a button), `mention` (`@bigit-bot` in a comment) or `auto` (auto review).
    trigger text NOT NULL CHECK (trigger IN ('api','mention','auto')),
    target_type text NOT NULL CHECK (target_type IN ('merge_request','issue','ci_job','project','image_scan')),
    target_id bigint NOT NULL,
    -- The comment that mentioned the bot, and the discussion the answer goes to.
    note_id bigint REFERENCES notes(id) ON DELETE SET NULL,
    discussion_id bigint REFERENCES discussions(id) ON DELETE SET NULL,
    -- Request parameters (tags, source text, finding); never secrets.
    input jsonb NOT NULL DEFAULT '{}' CHECK (octet_length(input::text) <= 262144),
    -- The user's own request text (question or instructions), when there is one.
    prompt_text text CHECK (octet_length(prompt_text) <= 4096),
    status text NOT NULL DEFAULT 'queued' CHECK (status IN ('queued','running','succeeded','failed','canceled')),
    -- A fixed message (never agent output).
    error text CHECK (octet_length(error) <= 1024),
    pipeline_id bigint REFERENCES ci_pipelines(id) ON DELETE SET NULL,
    ci_job_id bigint REFERENCES ci_jobs(id) ON DELETE SET NULL,
    -- `ai/...` branch for the kinds that push.
    branch text CHECK (branch ~ '^ai/[a-z0-9][a-z0-9._/-]{0,120}$'),
    result jsonb CHECK (octet_length(result::text) <= 1048576),
    -- What the task produced: [{"type":"note"|"discussion"|"merge_request","id":..}].
    links jsonb NOT NULL DEFAULT '[]',
    merge_request_id bigint REFERENCES merge_requests(id) ON DELETE SET NULL,
    cost_usd numeric(12,6) CHECK (cost_usd >= 0),
    tokens_in bigint CHECK (tokens_in >= 0),
    tokens_out bigint CHECK (tokens_out >= 0),
    duration_ms bigint CHECK (duration_ms >= 0),
    retried_from_id bigint REFERENCES ai_tasks(id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    started_at timestamptz,
    finished_at timestamptz,
    CHECK ((status IN ('succeeded','failed','canceled')) = (finished_at IS NOT NULL))
);
-- Task list pages, per-project and per-user daily quotas, the per-project concurrency cap
-- and the runner-job link.
CREATE INDEX ai_tasks_pages ON ai_tasks(project_id, id DESC);
CREATE INDEX ai_tasks_project_day ON ai_tasks(project_id, created_at);
CREATE INDEX ai_tasks_user_day ON ai_tasks(requested_by, created_at);
CREATE INDEX ai_tasks_day ON ai_tasks(created_at);
CREATE INDEX ai_tasks_active ON ai_tasks(project_id) WHERE status IN ('queued','running');
CREATE UNIQUE INDEX ai_tasks_job ON ai_tasks(ci_job_id) WHERE ci_job_id IS NOT NULL;
CREATE INDEX ai_tasks_target ON ai_tasks(target_type, target_id, id DESC);

-- The AI job token: a distinct credential class. Every existing consumer of job tokens
-- (registry, packages, cache, artifacts) matches kind = 'job' only, so this kind is refused
-- there by construction. It belongs to bigit-bot and may carry write_repository, which the
-- Git hooks narrow to the task's own `ai/` branch.
ALTER TABLE repository_tokens DROP CONSTRAINT repository_tokens_kind_check;
ALTER TABLE repository_tokens ADD CONSTRAINT repository_tokens_kind_check
    CHECK (kind IN ('project','deploy','job','ai_job'));
ALTER TABLE repository_tokens DROP CONSTRAINT repository_tokens_check1;
ALTER TABLE repository_tokens ADD CONSTRAINT repository_tokens_job_link
    CHECK ((kind IN ('job','ai_job')) = (job_id IS NOT NULL));
ALTER TABLE repository_tokens ADD CONSTRAINT repository_tokens_ai_scopes
    CHECK (kind <> 'ai_job' OR scopes <@ ARRAY['read_repository','write_repository']);

-- AI pipelines (source 'ai') never write commit statuses or merge request widgets, and send
-- no pipeline or job webhooks.
CREATE OR REPLACE FUNCTION realtime_pipeline() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM realtime_event('pipeline:' || NEW.id, 'updated');
    IF NEW.source <> 'ai' AND (TG_OP = 'INSERT' OR OLD.status IS DISTINCT FROM NEW.status) THEN
        PERFORM realtime_event('mr:' || m.id, 'pipelines') FROM merge_requests m
        WHERE m.source_project_id = NEW.project_id AND m.source_branch = NEW.ref
          AND m.state IN ('opened','locked') AND m.head_sha = NEW.sha;
        IF NEW.mr_id IS NOT NULL THEN
            PERFORM realtime_event('mr:' || NEW.mr_id, 'pipelines');
        END IF;
    END IF;
    RETURN NULL;
END $$;

CREATE OR REPLACE FUNCTION webhook_pipeline() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.source <> 'ai' AND (TG_OP = 'INSERT' OR OLD.status IS DISTINCT FROM NEW.status) THEN
        PERFORM webhook_enqueue(NEW.project_id, 'pipeline_events', jsonb_build_object(
            'object_kind', 'pipeline', 'object_id', NEW.id, 'status', NEW.status,
            'actor_id', NEW.user_id));
    END IF;
    RETURN NULL;
END $$;

CREATE OR REPLACE FUNCTION webhook_job() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.executor_kind <> 'agent' AND NEW.status <> 'created'
       AND (TG_OP = 'INSERT' OR OLD.status IS DISTINCT FROM NEW.status) THEN
        PERFORM webhook_enqueue(NEW.project_id, 'job_events', jsonb_build_object(
            'object_kind', 'build', 'object_id', NEW.id, 'status', NEW.status,
            'actor_id', NEW.user_id));
    END IF;
    RETURN NULL;
END $$;

-- Who may see an AI task, its log and its result: Reporter+ members of the project (never
-- signed-in non-members of an internal project), and for a confidential issue whoever may
-- read the issue.
CREATE FUNCTION ai_task_visible(viewer bigint, task bigint) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT coalesce((
        SELECT effective_level(viewer, p.namespace_id, p.id) >= 20
           AND (t.target_type <> 'issue' OR issue_visible(viewer, t.target_id))
        FROM ai_tasks t
        JOIN projects p ON p.id = t.project_id AND p.deleted_at IS NULL
        JOIN users u ON u.id = viewer AND u.state = 'active'
        WHERE t.id = task
    ), false)
$$;

-- CI reads of an agent job or AI pipeline (live log events): only who may see the task.
CREATE FUNCTION ci_target_visible(viewer bigint, kind text, target bigint) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT CASE WHEN kind = 'job' THEN coalesce((
        SELECT CASE WHEN j.executor_kind = 'agent'
            THEN EXISTS(SELECT 1 FROM ai_tasks a WHERE a.ci_job_id = j.id AND ai_task_visible(viewer, a.id))
            ELSE ci_project_visible(viewer, j.project_id) END
        FROM ci_jobs j WHERE j.id = target), false)
    ELSE coalesce((
        SELECT CASE WHEN p.source = 'ai'
            THEN EXISTS(SELECT 1 FROM ai_tasks a WHERE a.pipeline_id = p.id AND ai_task_visible(viewer, a.id))
            ELSE ci_project_visible(viewer, p.project_id) END
        FROM ci_pipelines p WHERE p.id = target), false)
    END
$$;

GRANT SELECT, INSERT, UPDATE ON ai_tasks TO bigit_app;
