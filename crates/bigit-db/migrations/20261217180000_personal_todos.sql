-- Personal to-dos and To-Do List management.
--
-- A personal to-do (target_type 'personal', action 'personal') is one the user writes
-- for themselves on the To-Do List: a title, optional notes and due date, and an
-- optional linked project. It has no issue or merge request target, so project_id and
-- target_id stay NULL; the link lives in linked_project_id, which a deleted project
-- clears instead of deleting the user's own note.
--
-- Any to-do can be snoozed (GitLab's Snoozed tab): a pending to-do with snoozed_until in
-- the future is hidden from the pending list and count until then.

ALTER TABLE todos
    ALTER COLUMN project_id DROP NOT NULL,
    ALTER COLUMN target_id DROP NOT NULL,
    DROP CONSTRAINT todos_target_type_check,
    ADD CONSTRAINT todos_target_type_check CHECK (target_type IN ('issue','mr','personal')),
    DROP CONSTRAINT todos_action_check,
    ADD CONSTRAINT todos_action_check CHECK (action IN ('assigned','mentioned','directly_addressed',
        'review_requested','approval_required','build_failed','marked','unmergeable','personal')),
    ADD COLUMN title text CHECK (char_length(title) BETWEEN 1 AND 255),
    ADD COLUMN description text CHECK (octet_length(description) <= 10000),
    ADD COLUMN due_date date,
    ADD COLUMN linked_project_id bigint REFERENCES projects(id) ON DELETE SET NULL,
    ADD COLUMN snoozed_until timestamptz,
    ADD CONSTRAINT todos_shape CHECK (
        CASE WHEN target_type = 'personal'
            THEN action = 'personal' AND title IS NOT NULL AND project_id IS NULL
                 AND target_id IS NULL AND note_id IS NULL
            ELSE action <> 'personal' AND project_id IS NOT NULL AND target_id IS NOT NULL
                 AND title IS NULL AND description IS NULL AND due_date IS NULL
                 AND linked_project_id IS NULL
        END);

CREATE INDEX todos_linked_project ON todos(linked_project_id) WHERE linked_project_id IS NOT NULL;

-- Snoozing and waking change the pending count too.
CREATE TRIGGER todo_snooze_realtime AFTER UPDATE OF snoozed_until ON todos
    FOR EACH ROW WHEN (OLD.snoozed_until IS DISTINCT FROM NEW.snoozed_until)
    EXECUTE FUNCTION realtime_todo();
