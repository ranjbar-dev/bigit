-- M3 notifications: explicit issue and merge request subscriptions, de-duplicated job fan-out
-- for notification email, and change events for the SSE stream (LISTEN/NOTIFY).

-- GitLab's subscriptions: subscribed = true opts in to every notification about the target,
-- false opts out of everything except direct mentions, assignments and review requests.
CREATE TABLE subscriptions (
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    target_type text NOT NULL CHECK (target_type IN ('issue','mr')),
    target_id bigint NOT NULL CHECK (target_id > 0),
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    subscribed boolean NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (target_type, target_id, user_id)
);
CREATE INDEX subscription_users ON subscriptions(user_id);
CREATE INDEX subscription_projects ON subscriptions(project_id);

-- Explicit watchers of a project (or group): looked up per source, not per user.
CREATE INDEX notification_sources ON notification_settings(source_type, source_id, level)
    WHERE source_type IS NOT NULL;

-- A fan-out job and its retries create each per-recipient job at most once.
ALTER TABLE jobs ADD COLUMN dedup_key text
    CHECK (dedup_key IS NULL OR octet_length(dedup_key) BETWEEN 1 AND 200);
CREATE UNIQUE INDEX jobs_dedup ON jobs(dedup_key) WHERE dedup_key IS NOT NULL;

-- Mention to-dos of a target, pending or done (participants below).
CREATE INDEX mention_todos ON todos(target_type, target_id, user_id)
    WHERE action IN ('mentioned', 'directly_addressed');

-- Participants of an issue or merge request (GitLab's Participable): the author, assignees,
-- reviewers, authors of user notes and users mentioned in the description or a note (every
-- mention of a user who could read the target left a to-do).
CREATE FUNCTION noteable_participants(kind text, target bigint) RETURNS TABLE(user_id bigint)
LANGUAGE sql STABLE AS $$
    SELECT author_id FROM issues WHERE kind = 'issue' AND id = target
    UNION SELECT a.user_id FROM issue_assignees a WHERE kind = 'issue' AND a.issue_id = target
    UNION SELECT author_id FROM merge_requests WHERE kind = 'mr' AND id = target
    UNION SELECT a.user_id FROM mr_assignees a WHERE kind = 'mr' AND a.mr_id = target
    UNION SELECT r.user_id FROM mr_reviewers r WHERE kind = 'mr' AND r.mr_id = target
    UNION SELECT n.author_id FROM discussions d
        JOIN notes n ON n.discussion_id = d.id AND NOT n.system
        WHERE d.noteable_type = kind AND d.noteable_id = target
    UNION SELECT t.user_id FROM todos t
        WHERE t.target_type = kind AND t.target_id = target
        AND t.action IN ('mentioned','directly_addressed')
$$;

-- The notification level that applies to a user in a project: the project setting, else the
-- nearest ancestor group setting, else the account default (participating when unset).
CREATE FUNCTION notification_level(viewer bigint, project bigint) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT coalesce(
        (SELECT s.level FROM notification_settings s
         WHERE s.user_id = viewer AND s.source_type = 'project' AND s.source_id = project
           AND s.level <> 'global'),
        (SELECT s.level FROM projects p
         CROSS JOIN LATERAL unnest(ancestor_group_ids(p.namespace_id)) AS a(group_id)
         JOIN groups g ON g.id = a.group_id
         JOIN namespaces n ON n.id = g.namespace_id
         JOIN notification_settings s ON s.user_id = viewer AND s.source_type = 'group'
              AND s.source_id = g.id AND s.level <> 'global'
         WHERE p.id = project
         ORDER BY n.depth DESC LIMIT 1),
        (SELECT s.level FROM notification_settings s
         WHERE s.user_id = viewer AND s.source_type IS NULL),
        'participating')
$$;

-- Change events for the realtime stream. Payloads carry ids only (`issue:<id>:<change>`,
-- `mr:<id>:<change>`, `todos:<user id>:count`); clients refetch through the API, which
-- applies the normal permission checks. pg_notify inside the writing transaction is
-- delivered on commit, and identical payloads within one transaction are sent once.
CREATE FUNCTION realtime_event(topic text, change text) RETURNS void
LANGUAGE sql VOLATILE AS $$
    SELECT pg_notify('bigit_events', topic || ':' || change)
$$;

CREATE FUNCTION realtime_issue() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM realtime_event('issue:' || NEW.id, 'updated');
    RETURN NULL;
END $$;
CREATE TRIGGER issue_realtime AFTER UPDATE ON issues
    FOR EACH ROW WHEN (OLD.* IS DISTINCT FROM NEW.*) EXECUTE FUNCTION realtime_issue();

CREATE FUNCTION realtime_mr() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM realtime_event('mr:' || NEW.id, 'updated');
    RETURN NULL;
END $$;
CREATE TRIGGER mr_realtime AFTER UPDATE ON merge_requests
    FOR EACH ROW WHEN (OLD.* IS DISTINCT FROM NEW.*) EXECUTE FUNCTION realtime_mr();

CREATE FUNCTION realtime_discussion() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE d discussions;
BEGIN
    IF TG_OP = 'DELETE' THEN d := OLD; ELSE d := NEW; END IF;
    IF d.noteable_type IN ('issue','mr') THEN
        PERFORM realtime_event(d.noteable_type || ':' || d.noteable_id, 'notes');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER discussion_realtime AFTER INSERT OR UPDATE OR DELETE ON discussions
    FOR EACH ROW EXECUTE FUNCTION realtime_discussion();

CREATE FUNCTION realtime_note() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE parent bigint; kind text; target bigint;
BEGIN
    IF TG_OP = 'DELETE' THEN parent := OLD.discussion_id; ELSE parent := NEW.discussion_id; END IF;
    SELECT noteable_type, noteable_id INTO kind, target FROM discussions WHERE id = parent;
    IF kind IN ('issue','mr') THEN
        PERFORM realtime_event(kind || ':' || target, 'notes');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER note_realtime AFTER INSERT OR UPDATE OR DELETE ON notes
    FOR EACH ROW EXECUTE FUNCTION realtime_note();

CREATE FUNCTION realtime_reaction() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE r reactions; kind text; target bigint;
BEGIN
    IF TG_OP = 'DELETE' THEN r := OLD; ELSE r := NEW; END IF;
    IF r.target_type IN ('issue','mr') THEN
        kind := r.target_type; target := r.target_id;
    ELSE
        SELECT d.noteable_type, d.noteable_id INTO kind, target
        FROM notes n JOIN discussions d ON d.id = n.discussion_id WHERE n.id = r.target_id;
    END IF;
    IF kind IN ('issue','mr') THEN
        PERFORM realtime_event(kind || ':' || target, 'reactions');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER reaction_realtime AFTER INSERT OR DELETE ON reactions
    FOR EACH ROW EXECUTE FUNCTION realtime_reaction();

CREATE FUNCTION realtime_approval() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM realtime_event('mr:' || OLD.mr_id, 'approvals');
    ELSE
        PERFORM realtime_event('mr:' || NEW.mr_id, 'approvals');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER approval_realtime AFTER INSERT OR UPDATE OR DELETE ON mr_approvals
    FOR EACH ROW EXECUTE FUNCTION realtime_approval();

CREATE FUNCTION realtime_version() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM realtime_event('mr:' || NEW.mr_id, 'versions');
    RETURN NULL;
END $$;
CREATE TRIGGER version_realtime AFTER INSERT ON mr_versions
    FOR EACH ROW EXECUTE FUNCTION realtime_version();

CREATE FUNCTION realtime_todo() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM realtime_event('todos:' || OLD.user_id, 'count');
    ELSE
        PERFORM realtime_event('todos:' || NEW.user_id, 'count');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER todo_realtime AFTER INSERT OR DELETE ON todos
    FOR EACH ROW EXECUTE FUNCTION realtime_todo();
CREATE TRIGGER todo_state_realtime AFTER UPDATE OF state ON todos
    FOR EACH ROW WHEN (OLD.state IS DISTINCT FROM NEW.state) EXECUTE FUNCTION realtime_todo();

GRANT SELECT, INSERT, UPDATE, DELETE ON subscriptions TO bigit_app;
