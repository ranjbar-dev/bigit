-- AI chat: the live preview of a project's site with notes on its pages, the choice between
-- committing only and deploying, and deleting chats (docs/AI_AGENTS.md §6).

ALTER TABLE projects
    -- The project's site; the chat shows it through the preview proxy (null: no preview).
    ADD COLUMN ai_site_url text CHECK (octet_length(ai_site_url) BETWEEN 1 AND 2048),
    -- Names of the jobs that deploy (empty: jobs with an environment).
    ADD COLUMN ai_deploy_jobs text[] NOT NULL DEFAULT '{}'
        CHECK (cardinality(ai_deploy_jobs) <= 10),
    -- What the chat's deploy switch starts with.
    ADD COLUMN ai_deploy_default boolean NOT NULL DEFAULT false;

-- Start the deploy jobs of this turn's commit as the member; false: they wait for a person.
ALTER TABLE ai_tasks ADD COLUMN deploy boolean NOT NULL DEFAULT false;

-- A deleted chat keeps its row and its emptied tasks, from which quotas and usage are counted.
ALTER TABLE ai_chats ADD COLUMN deleted_at timestamptz;

-- The commit's deploy jobs become manual (an AI chat commit without `deploy`).
ALTER TABLE ci_pipeline_requests ADD COLUMN hold_deploy boolean NOT NULL DEFAULT false;

-- Access to a project's preview host: first a single-use ticket (one minute), then the
-- session it was exchanged for (a cookie of that host). Only hashes are stored.
CREATE TABLE ai_preview_sessions (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    ticket_hash bytea UNIQUE CHECK (octet_length(ticket_hash) = 32),
    token_hash bytea UNIQUE CHECK (octet_length(token_hash) = 32),
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (num_nonnulls(ticket_hash, token_hash) = 1)
);
CREATE INDEX ai_preview_sessions_project ON ai_preview_sessions(project_id);
CREATE INDEX ai_preview_sessions_user ON ai_preview_sessions(user_id);
CREATE INDEX ai_preview_sessions_expiry ON ai_preview_sessions(expires_at);

GRANT SELECT, INSERT, UPDATE, DELETE ON ai_preview_sessions TO bigit_app;
-- Deleting a chat drops its attachments (the uploads themselves stay project files).
GRANT DELETE ON ai_task_attachments TO bigit_app;
