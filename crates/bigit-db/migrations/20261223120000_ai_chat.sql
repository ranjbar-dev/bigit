-- AI chat (docs/AI_AGENTS.md §6): conversations in a project whose turns are AI tasks of
-- kind 'chat'. A turn's change is committed to the default branch as the requester, and a
-- failed pipeline of that commit starts up to three automatic repair turns.

CREATE TABLE ai_chats (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    created_by bigint NOT NULL REFERENCES users(id),
    -- The start of the first message.
    title text NOT NULL CHECK (octet_length(title) BETWEEN 1 AND 400),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ai_chats_pages ON ai_chats(project_id, id DESC);
CREATE INDEX ai_chats_by_user ON ai_chats(created_by);

ALTER TABLE ai_tasks DROP CONSTRAINT ai_tasks_kind_check;
ALTER TABLE ai_tasks ADD CONSTRAINT ai_tasks_kind_check
    CHECK (kind IN ('mr_review','mention_answer','implement_issue','fix_pipeline',
        'mr_description','release_notes','triage','ci_convert','cve_fix','chat'));
-- Chat messages are longer than the instructions of other kinds.
ALTER TABLE ai_tasks DROP CONSTRAINT ai_tasks_prompt_text_check;
ALTER TABLE ai_tasks ADD CONSTRAINT ai_tasks_prompt_text_check
    CHECK (octet_length(prompt_text) <= CASE WHEN kind = 'chat' THEN 16384 ELSE 4096 END);

ALTER TABLE ai_tasks
    ADD COLUMN chat_id bigint REFERENCES ai_chats(id) ON DELETE CASCADE,
    -- The commit this turn put on the default branch.
    ADD COLUMN pushed_sha text CHECK (pushed_sha ~ '^[0-9a-f]{40}$'),
    -- The turn whose pipeline failed, and which attempt in a row this repair is (0: a person
    -- wrote the message).
    ADD COLUMN fix_of_id bigint REFERENCES ai_tasks(id) ON DELETE SET NULL,
    ADD COLUMN fix_attempt smallint NOT NULL DEFAULT 0 CHECK (fix_attempt BETWEEN 0 AND 3),
    ADD CONSTRAINT ai_tasks_chat_kind CHECK ((kind = 'chat') = (chat_id IS NOT NULL));

CREATE INDEX ai_tasks_chat ON ai_tasks(chat_id, id DESC) WHERE chat_id IS NOT NULL;
-- One turn at a time per chat; one automatic repair per turn.
CREATE UNIQUE INDEX ai_tasks_chat_active ON ai_tasks(chat_id)
    WHERE chat_id IS NOT NULL AND status IN ('queued','running');
CREATE UNIQUE INDEX ai_tasks_fix_of ON ai_tasks(fix_of_id) WHERE fix_of_id IS NOT NULL;
-- From a finished pipeline's commit to the turn that pushed it.
CREATE INDEX ai_tasks_pushed ON ai_tasks(project_id, pushed_sha) WHERE pushed_sha IS NOT NULL;

ALTER TABLE projects DROP CONSTRAINT projects_ai_kinds_check;
ALTER TABLE projects ADD CONSTRAINT projects_ai_kinds_check
    CHECK (ai_kinds <@ ARRAY['mr_review','mention_answer','implement_issue','fix_pipeline',
        'mr_description','release_notes','triage','ci_convert','cve_fix','chat']);
ALTER TABLE projects ALTER COLUMN ai_kinds SET DEFAULT ARRAY['mr_review','mention_answer',
    'implement_issue','fix_pipeline','mr_description','release_notes','triage','ci_convert',
    'cve_fix','chat'];
-- Projects that already use AI keep the kinds their maintainers chose: chat writes to the
-- default branch, so there someone has to allow it.
UPDATE projects SET ai_kinds = array_append(ai_kinds, 'chat')
    WHERE NOT ai_enabled AND NOT 'chat' = ANY(ai_kinds);

GRANT SELECT, INSERT, UPDATE ON ai_chats TO bigit_app;
