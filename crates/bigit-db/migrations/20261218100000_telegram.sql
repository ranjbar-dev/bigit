-- Telegram notifications (NOT-3): one bot per instance, one connected private chat per
-- user, and the events each user chose. The bot token is sealed (AD
-- telegram_bot:token_enc:1). Changes write a `telegram_event` job in their own transaction
-- (outbox) when a connected account may want them; the worker turns it into one
-- `telegram_send` job per recipient and checks access again when it sends.

CREATE TABLE telegram_bot (
    id bigint PRIMARY KEY CHECK (id = 1),
    token_enc bytea NOT NULL,
    -- Telegram's numeric id of the bot: a chat is reachable only by the bot it started.
    bot_id bigint NOT NULL,
    username text NOT NULL CHECK (username ~ '^[A-Za-z0-9_]{3,64}$'),
    -- The last update processed by the worker.
    last_update_id bigint NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE telegram_accounts (
    user_id bigint PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    bot_id bigint NOT NULL,
    chat_id bigint NOT NULL,
    telegram_username text CHECK (char_length(telegram_username) <= 64),
    telegram_name text NOT NULL DEFAULT '' CHECK (char_length(telegram_name) <= 128),
    -- Keys of bigit_core::telegram::EVENTS.
    events text[] NOT NULL DEFAULT '{}' CHECK (cardinality(events) <= 100),
    -- Pushes, pipelines and jobs: the user's own, or all in projects they are a member of.
    scope text NOT NULL DEFAULT 'own' CHECK (scope IN ('own','projects')),
    -- Set when Telegram refuses the chat (the bot was blocked); cleared by reconnecting.
    unreachable_at timestamptz,
    connected_at timestamptz NOT NULL DEFAULT now(),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (bot_id, chat_id)
);
CREATE INDEX telegram_wanted_events ON telegram_accounts USING gin (events);

-- The pending one-time link of a user: a new one replaces it.
CREATE TABLE telegram_links (
    user_id bigint PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- Queue the fan-out of one event inside the caller's transaction, when some connected
-- account could want it (membership and access are checked by the worker).
CREATE FUNCTION telegram_enqueue(project bigint, event text, actor bigint, data jsonb) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM telegram_accounts a
        WHERE a.events @> ARRAY[event] AND a.unreachable_at IS NULL
          AND (a.scope = 'projects' OR a.user_id = actor)
    ) THEN
        INSERT INTO jobs(kind, payload) VALUES ('telegram_event', data || jsonb_build_object(
            'project_id', project, 'event', event, 'actor_id', actor));
    END IF;
END $$;

-- AI pipelines and agent jobs send nothing, as for webhooks. A pipeline starts once, also
-- when its jobs are retried later.
CREATE FUNCTION telegram_pipeline() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE event text;
BEGIN
    IF NEW.source = 'ai' THEN RETURN NULL; END IF;
    IF NEW.started_at IS NOT NULL AND (TG_OP = 'INSERT' OR OLD.started_at IS NULL) THEN
        PERFORM telegram_enqueue(NEW.project_id, 'pipeline_started', NEW.user_id,
            jsonb_build_object('type', 'pipeline', 'object_id', NEW.id));
    END IF;
    IF TG_OP = 'INSERT' OR OLD.status IS DISTINCT FROM NEW.status THEN
        event := CASE NEW.status WHEN 'success' THEN 'pipeline_succeeded'
            WHEN 'failed' THEN 'pipeline_failed' WHEN 'canceled' THEN 'pipeline_canceled' END;
        IF event IS NOT NULL THEN
            PERFORM telegram_enqueue(NEW.project_id, event, NEW.user_id,
                jsonb_build_object('type', 'pipeline', 'object_id', NEW.id));
        END IF;
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER ci_pipeline_telegram AFTER INSERT OR UPDATE OF status, started_at ON ci_pipelines
    FOR EACH ROW EXECUTE FUNCTION telegram_pipeline();

CREATE FUNCTION telegram_job() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE event text;
BEGIN
    IF NEW.executor_kind <> 'agent' AND (TG_OP = 'INSERT' OR OLD.status IS DISTINCT FROM NEW.status) THEN
        event := CASE NEW.status WHEN 'running' THEN 'job_started' WHEN 'success' THEN 'job_succeeded'
            WHEN 'failed' THEN 'job_failed' WHEN 'canceled' THEN 'job_canceled' END;
        IF event IS NOT NULL THEN
            PERFORM telegram_enqueue(NEW.project_id, event, NEW.user_id,
                jsonb_build_object('type', 'job', 'object_id', NEW.id));
        END IF;
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER ci_job_telegram AFTER INSERT OR UPDATE OF status ON ci_jobs
    FOR EACH ROW EXECUTE FUNCTION telegram_job();

-- Every push (HTTP, SSH, web editor, merge, API, mirror) is one `events` row whose
-- data.updates lists the changed refs.
CREATE FUNCTION telegram_push() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.data->'updates' @? '$[*].ref_name ? (@ starts with "refs/heads/")' THEN
        PERFORM telegram_enqueue(NEW.project_id, 'push', NEW.actor_id,
            jsonb_build_object('type', 'push', 'object_id', NEW.id));
    END IF;
    IF NEW.data->'updates' @? '$[*].ref_name ? (@ starts with "refs/tags/")' THEN
        PERFORM telegram_enqueue(NEW.project_id, 'tag_push', NEW.actor_id,
            jsonb_build_object('type', 'push', 'object_id', NEW.id));
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER push_telegram AFTER INSERT ON events
    FOR EACH ROW WHEN (NEW.action = 'push' AND NEW.project_id IS NOT NULL)
    EXECUTE FUNCTION telegram_push();

-- The settings page shows a new connection at once.
CREATE TRIGGER telegram_account_live AFTER INSERT OR UPDATE OR DELETE ON telegram_accounts
    FOR EACH ROW EXECUTE FUNCTION live_user_owned();

-- Finished Telegram jobs are deleted after a week (bigit_db::telegram::prune).
CREATE INDEX jobs_telegram_age ON jobs(updated_at)
    WHERE kind IN ('telegram_event','telegram_send') AND state IN ('completed','dead');
GRANT DELETE ON jobs TO bigit_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON telegram_bot, telegram_accounts, telegram_links TO bigit_app;
