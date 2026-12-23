-- AI chat options (docs/AI_AGENTS.md §6): the model and effort of a turn, attached files, how
-- much of the model's context a turn used, and the usage limits of the runner's Claude plan.

ALTER TABLE ai_tasks
    -- What the member chose (null: the CLI's default), and the model that answered.
    ADD COLUMN model text CHECK (model ~ '^[a-z0-9.-]{1,40}$'),
    ADD COLUMN effort text CHECK (effort IN ('low','medium','high','xhigh','max')),
    ADD COLUMN model_used text CHECK (model_used ~ '^[A-Za-z0-9._:-]{1,80}$'),
    ADD COLUMN context_tokens bigint CHECK (context_tokens >= 0),
    ADD COLUMN context_window bigint CHECK (context_window > 0);

-- Files a member attached to a chat message; the content is an ordinary project upload.
CREATE TABLE ai_task_attachments (
    task_id bigint NOT NULL REFERENCES ai_tasks(id) ON DELETE CASCADE,
    upload_id bigint NOT NULL REFERENCES uploads(id) ON DELETE CASCADE,
    -- The order in which the member added them.
    position smallint NOT NULL,
    PRIMARY KEY (task_id, upload_id)
);
CREATE INDEX ai_task_attachments_upload ON ai_task_attachments(upload_id);

-- The last usage limits the provider reported to each agent runner's credential gateway.
CREATE TABLE ai_runner_limits (
    runner_id bigint PRIMARY KEY REFERENCES ci_runners(id) ON DELETE CASCADE,
    -- 'allowed', 'allowed_warning' or 'rejected'.
    status text NOT NULL CHECK (status IN ('allowed','allowed_warning','rejected')),
    -- Used share of the window (1 = all of it).
    five_hour_used double precision CHECK (five_hour_used >= 0),
    five_hour_resets_at timestamptz,
    seven_day_used double precision CHECK (seven_day_used >= 0),
    seven_day_resets_at timestamptz,
    updated_at timestamptz NOT NULL DEFAULT now()
);

-- Claude Code is the only backend offered (owner decision, DECISIONS.md 2026-12-23).
UPDATE instance_settings SET value = value || '{"backends": ["claude"], "default_backend": "claude"}'::jsonb
    WHERE key = 'ai';
UPDATE projects SET ai_backend = NULL WHERE ai_backend = 'codex';

GRANT SELECT, INSERT ON ai_task_attachments TO bigit_app;
GRANT SELECT, INSERT, UPDATE ON ai_runner_limits TO bigit_app;
