-- M6 webhooks (HOOK-1, HOOK-2) and search indexing (SRCH-1, SRCH-2).
--
-- Webhooks: project and group hooks with a sealed secret (AD webhooks:secret_enc:<id>),
-- GitLab's trigger names, a push branch filter and GitLab's automatic disabling after
-- consecutive failures. Changes write a `webhook_event` job in their own transaction
-- (outbox) when at least one active hook wants the event; the worker fans it out into one
-- delivery (log row plus `deliver_webhook` job) per hook.
--
-- Search: row triggers keep `search_queue` (one pending row per document, coalesced)
-- in step with projects, groups, issues, merge requests and users; pushes to the default
-- branch queue code indexing. The server's single index writer drains the queue.

CREATE TABLE webhooks (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    scope_type text NOT NULL CHECK (scope_type IN ('project','group')),
    scope_id bigint NOT NULL,
    url text NOT NULL CHECK (octet_length(url) BETWEEN 10 AND 2048),
    name text NOT NULL DEFAULT '' CHECK (char_length(name) <= 255),
    description text NOT NULL DEFAULT '' CHECK (char_length(description) <= 2048),
    -- Written in the creating transaction once the row id (part of the AD) is known.
    secret_enc bytea,
    events text[] NOT NULL DEFAULT '{}' CHECK (events <@ ARRAY['push_events','tag_push_events',
        'issues_events','confidential_issues_events','note_events','confidential_note_events',
        'merge_requests_events','pipeline_events','job_events']::text[]),
    branch_filter_strategy text NOT NULL DEFAULT 'wildcard'
        CHECK (branch_filter_strategy IN ('wildcard','regex','all_branches')),
    push_events_branch_filter text NOT NULL DEFAULT ''
        CHECK (char_length(push_events_branch_filter) <= 1000),
    -- Switched off by a maintainer; automatic disabling uses the failure columns.
    active boolean NOT NULL DEFAULT true,
    recent_failures integer NOT NULL DEFAULT 0 CHECK (recent_failures >= 0),
    disabled_until timestamptz,
    last_failure_at timestamptz,
    created_by bigint REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX webhook_scopes ON webhooks(scope_type, scope_id, id);

-- One row per attempt. Retries and redeliveries keep the delivery UUID and the exact body.
CREATE TABLE webhook_deliveries (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    webhook_id bigint NOT NULL REFERENCES webhooks(id) ON DELETE CASCADE,
    delivery_uuid uuid NOT NULL,
    event text NOT NULL,
    trigger text NOT NULL CHECK (trigger IN ('event','retry','redelivery','test')),
    attempt integer NOT NULL CHECK (attempt BETWEEN 1 AND 10),
    -- The fan-out job, so a retried fan-out never delivers twice.
    source_job_id bigint,
    status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','succeeded','failed')),
    request_url text NOT NULL CHECK (octet_length(request_url) <= 2048),
    request_headers jsonb NOT NULL DEFAULT '{}',
    request_body text NOT NULL CHECK (octet_length(request_body) <= 4194304),
    response_status integer,
    response_headers jsonb,
    response_body_excerpt text CHECK (octet_length(response_body_excerpt) <= 16384),
    error_class text CHECK (octet_length(error_class) <= 64),
    duration_ms integer,
    created_at timestamptz NOT NULL DEFAULT now(),
    delivered_at timestamptz
);
CREATE INDEX webhook_delivery_log ON webhook_deliveries(webhook_id, id DESC);
CREATE INDEX webhook_delivery_age ON webhook_deliveries(created_at);
CREATE UNIQUE INDEX webhook_delivery_fanout ON webhook_deliveries(webhook_id, source_job_id)
    WHERE trigger = 'event';

-- RFC 3339 UTC seconds, as webhook payloads and the API print times.
CREATE FUNCTION utc_time(t timestamptz) RETURNS text
LANGUAGE sql IMMUTABLE AS $$
    SELECT to_char(t AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"')
$$;

-- Payload building blocks in GitLab's shapes. `web` is the instance URL without a trailing
-- slash and `ssh` the SSH clone prefix (`git@host:`). E-mail addresses are never sent.
CREATE FUNCTION hook_user(u bigint, web text) RETURNS jsonb
LANGUAGE sql STABLE AS $$
    SELECT jsonb_build_object('id', x.id, 'name', x.name, 'username', x.username::text,
        'avatar_url', CASE WHEN EXISTS (SELECT 1 FROM user_avatars a WHERE a.user_id = x.id)
            THEN web || '/-/avatars/' || x.id END,
        'email', '[REDACTED]')
    FROM users x WHERE x.id = u
$$;

CREATE FUNCTION hook_project(project bigint, web text, ssh text) RETURNS jsonb
LANGUAGE sql STABLE AS $$
    SELECT jsonb_build_object('id', p.id, 'name', p.name, 'description', p.description,
        'web_url', web || '/' || p.full_path, 'avatar_url', NULL,
        'git_ssh_url', ssh || p.full_path || '.git', 'git_http_url', web || '/' || p.full_path || '.git',
        'namespace', coalesce((SELECT g.name FROM groups g WHERE g.namespace_id = p.namespace_id), n.path::text),
        'visibility_level', CASE p.visibility WHEN 'internal' THEN 10 ELSE 0 END,
        'path_with_namespace', p.full_path::text, 'default_branch', p.default_branch,
        'ci_config_path', p.ci_config_path, 'homepage', web || '/' || p.full_path,
        'url', ssh || p.full_path || '.git', 'ssh_url', ssh || p.full_path || '.git',
        'http_url', web || '/' || p.full_path || '.git')
    FROM projects p JOIN namespaces n ON n.id = p.namespace_id WHERE p.id = project
$$;

CREATE FUNCTION hook_repository(project bigint, web text, ssh text) RETURNS jsonb
LANGUAGE sql STABLE AS $$
    SELECT jsonb_build_object('name', p.name, 'url', ssh || p.full_path || '.git',
        'description', p.description, 'homepage', web || '/' || p.full_path,
        'git_http_url', web || '/' || p.full_path || '.git', 'git_ssh_url', ssh || p.full_path || '.git',
        'visibility_level', CASE p.visibility WHEN 'internal' THEN 10 ELSE 0 END)
    FROM projects p WHERE p.id = project
$$;

CREATE FUNCTION hook_labels(target_kind text, target bigint) RETURNS jsonb
LANGUAGE sql STABLE AS $$
    SELECT coalesce(jsonb_agg(jsonb_build_object('id', l.id, 'title', l.title, 'color', l.color,
        'project_id', l.project_id, 'group_id', l.group_id, 'description', l.description,
        'created_at', utc_time(l.created_at), 'updated_at', utc_time(l.updated_at), 'template', false,
        'type', CASE WHEN l.project_id IS NULL THEN 'GroupLabel' ELSE 'ProjectLabel' END)
        ORDER BY l.title), '[]'::jsonb)
    FROM labels_links ll JOIN labels l ON l.id = ll.label_id
    WHERE ll.target_type = target_kind AND ll.target_id = target
$$;

CREATE FUNCTION hook_issue(issue bigint, web text) RETURNS jsonb
LANGUAGE sql STABLE AS $$
    SELECT jsonb_build_object('id', i.id, 'iid', i.iid, 'title', i.title,
        'description', i.description_md, 'state', i.state,
        'state_id', CASE i.state WHEN 'opened' THEN 1 ELSE 2 END,
        'confidential', i.confidential, 'author_id', i.author_id, 'project_id', i.project_id,
        'milestone_id', i.milestone_id, 'due_date', i.due_date,
        'created_at', utc_time(i.created_at), 'updated_at', utc_time(i.updated_at),
        'closed_at', utc_time(i.closed_at), 'relative_position', i.relative_position,
        'assignee_ids', (SELECT coalesce(jsonb_agg(a.user_id ORDER BY a.user_id), '[]'::jsonb)
            FROM issue_assignees a WHERE a.issue_id = i.id),
        'assignee_id', (SELECT min(a.user_id) FROM issue_assignees a WHERE a.issue_id = i.id),
        'labels', hook_labels('issue', i.id),
        'url', web || '/' || p.full_path || '/-/issues/' || i.iid)
    FROM issues i JOIN projects p ON p.id = i.project_id WHERE i.id = issue
$$;

CREATE FUNCTION hook_merge_request(mr bigint, web text, ssh text) RETURNS jsonb
LANGUAGE sql STABLE AS $$
    SELECT jsonb_build_object('id', m.id, 'iid', m.iid, 'title', m.title,
        'description', m.description_md, 'state', m.state,
        'state_id', CASE m.state WHEN 'opened' THEN 1 WHEN 'closed' THEN 2 WHEN 'merged' THEN 3 ELSE 4 END,
        'source_branch', m.source_branch, 'target_branch', m.target_branch,
        'source_project_id', m.source_project_id, 'target_project_id', m.project_id,
        'author_id', m.author_id, 'merge_status', m.merge_status,
        'draft', m.draft, 'work_in_progress', m.draft, 'merge_commit_sha', m.merge_commit_sha,
        'merge_when_pipeline_succeeds', m.merge_when_pipeline_succeeds,
        'merge_user_id', m.merge_user_id, 'milestone_id', m.milestone_id,
        'created_at', utc_time(m.created_at), 'updated_at', utc_time(m.updated_at),
        'merged_at', utc_time(m.merged_at), 'closed_at', utc_time(m.closed_at),
        'head_pipeline_id', (SELECT max(c.id) FROM ci_pipelines c
            WHERE c.project_id = m.project_id AND c.sha = m.head_sha),
        'last_commit', jsonb_build_object('id', m.head_sha,
            'url', web || '/' || p.full_path || '/-/commit/' || m.head_sha),
        'assignee_ids', (SELECT coalesce(jsonb_agg(a.user_id ORDER BY a.user_id), '[]'::jsonb)
            FROM mr_assignees a WHERE a.mr_id = m.id),
        'assignee_id', (SELECT min(a.user_id) FROM mr_assignees a WHERE a.mr_id = m.id),
        'reviewer_ids', (SELECT coalesce(jsonb_agg(r.user_id ORDER BY r.user_id), '[]'::jsonb)
            FROM mr_reviewers r WHERE r.mr_id = m.id),
        'labels', hook_labels('mr', m.id),
        'source', hook_project(m.source_project_id, web, ssh),
        'target', hook_project(m.project_id, web, ssh),
        'url', web || '/' || p.full_path || '/-/merge_requests/' || m.iid)
    FROM merge_requests m JOIN projects p ON p.id = m.project_id WHERE m.id = mr
$$;

-- Whether an active hook of the project or of one of its ancestor groups wants the event.
-- The first test is a cheap instance-wide check that skips the ancestor walk when no hook
-- subscribes to the event at all.
CREATE FUNCTION webhook_wanted(project bigint, hook_event text) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM webhooks WHERE active AND hook_event = ANY(events))
       AND EXISTS (
        SELECT 1 FROM webhooks h
        WHERE h.active AND hook_event = ANY(h.events) AND (
            (h.scope_type = 'project' AND h.scope_id = project)
            OR (h.scope_type = 'group' AND h.scope_id = ANY(ancestor_group_ids(
                (SELECT namespace_id FROM projects WHERE id = project))))))
$$;

-- Queue the fan-out for one event inside the caller's transaction (ids and facts only;
-- the worker builds the payload).
CREATE FUNCTION webhook_enqueue(project bigint, hook_event text, data jsonb) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    IF webhook_wanted(project, hook_event) THEN
        INSERT INTO jobs(kind, payload)
        VALUES ('webhook_event', data || jsonb_build_object('project_id', project, 'event', hook_event));
    END IF;
END $$;

-- Pipeline and job events fire on every status change, whatever code path made it.
CREATE FUNCTION webhook_pipeline() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' OR OLD.status IS DISTINCT FROM NEW.status THEN
        PERFORM webhook_enqueue(NEW.project_id, 'pipeline_events', jsonb_build_object(
            'object_kind', 'pipeline', 'object_id', NEW.id, 'status', NEW.status,
            'actor_id', NEW.user_id));
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER ci_pipeline_webhook AFTER INSERT OR UPDATE OF status ON ci_pipelines
    FOR EACH ROW EXECUTE FUNCTION webhook_pipeline();

CREATE FUNCTION webhook_job() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.status <> 'created' AND (TG_OP = 'INSERT' OR OLD.status IS DISTINCT FROM NEW.status) THEN
        PERFORM webhook_enqueue(NEW.project_id, 'job_events', jsonb_build_object(
            'object_kind', 'build', 'object_id', NEW.id, 'status', NEW.status,
            'actor_id', NEW.user_id));
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER ci_job_webhook AFTER INSERT OR UPDATE OF status ON ci_jobs
    FOR EACH ROW EXECUTE FUNCTION webhook_job();

-- Search indexing queue: one row per document kind and id while it waits. A change to a
-- waiting document bumps `seq`; the indexer deletes a row only if `seq` is unchanged, so
-- a change made while the document was being indexed is never lost.
CREATE TABLE search_queue (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    kind text NOT NULL CHECK (kind IN ('all','project','project_acl','namespace','namespace_acl',
        'issue','mr','user','code','code_full')),
    target_id bigint NOT NULL,
    seq bigint NOT NULL DEFAULT 0,
    queued_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (kind, target_id)
);

CREATE FUNCTION search_enqueue(doc_kind text, target bigint) RETURNS void
LANGUAGE sql AS $$
    INSERT INTO search_queue(kind, target_id) VALUES (doc_kind, target)
    ON CONFLICT (kind, target_id) DO UPDATE SET seq = search_queue.seq + 1
$$;

-- A namespace and its ancestors (at most ten), stored on every search document so that a
-- group membership grants access to everything below the group.
CREATE FUNCTION namespace_ancestors(ns bigint) RETURNS bigint[]
LANGUAGE sql STABLE AS $$
    WITH RECURSIVE a(id, parent_id) AS (
        SELECT id, parent_id FROM namespaces WHERE id = ns
        UNION ALL
        SELECT n.id, n.parent_id FROM a JOIN namespaces n ON n.id = a.parent_id
    )
    SELECT coalesce(array_agg(id), '{}') FROM a
$$;

-- What the code index holds for each project (the default branch commit indexed).
CREATE TABLE search_code_state (
    project_id bigint PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    indexed_sha text CHECK (indexed_sha ~ '^[0-9a-f]{40}$'),
    files integer NOT NULL DEFAULT 0,
    bytes bigint NOT NULL DEFAULT 0,
    indexed_at timestamptz NOT NULL DEFAULT now()
);

CREATE FUNCTION search_issue() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM search_enqueue('issue', OLD.id);
    ELSE
        PERFORM search_enqueue('issue', NEW.id);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER issue_search AFTER INSERT OR DELETE
    OR UPDATE OF title, description_md, state, confidential, project_id, author_id ON issues
    FOR EACH ROW EXECUTE FUNCTION search_issue();

CREATE FUNCTION search_issue_assignee() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM search_enqueue('issue', OLD.issue_id);
    ELSE
        PERFORM search_enqueue('issue', NEW.issue_id);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER issue_assignee_search AFTER INSERT OR DELETE ON issue_assignees
    FOR EACH ROW EXECUTE FUNCTION search_issue_assignee();

CREATE FUNCTION search_mr() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM search_enqueue('mr', OLD.id);
    ELSE
        PERFORM search_enqueue('mr', NEW.id);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER mr_search AFTER INSERT OR DELETE
    OR UPDATE OF title, description_md, state, draft, project_id, source_branch, target_branch
    ON merge_requests FOR EACH ROW EXECUTE FUNCTION search_mr();

CREATE FUNCTION search_user() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM search_enqueue('user', NEW.id);
    RETURN NULL;
END $$;
CREATE TRIGGER user_search AFTER INSERT OR UPDATE OF username, name, state, is_bot ON users
    FOR EACH ROW EXECUTE FUNCTION search_user();

-- Visibility, location, deletion and feature changes rewrite the project's documents
-- (their access fields); other changes only the project's own document.
CREATE FUNCTION search_project() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        PERFORM search_enqueue('project', NEW.id);
        RETURN NULL;
    END IF;
    IF OLD.visibility IS DISTINCT FROM NEW.visibility
       OR OLD.namespace_id IS DISTINCT FROM NEW.namespace_id
       OR OLD.deleted_at IS DISTINCT FROM NEW.deleted_at
       OR OLD.issues_enabled IS DISTINCT FROM NEW.issues_enabled
       OR OLD.mrs_enabled IS DISTINCT FROM NEW.mrs_enabled THEN
        PERFORM search_enqueue('project_acl', NEW.id);
    ELSIF OLD.name IS DISTINCT FROM NEW.name OR OLD.path IS DISTINCT FROM NEW.path
       OR OLD.full_path IS DISTINCT FROM NEW.full_path
       OR OLD.description IS DISTINCT FROM NEW.description
       OR OLD.archived_at IS DISTINCT FROM NEW.archived_at THEN
        PERFORM search_enqueue('project', NEW.id);
    END IF;
    IF OLD.default_branch IS DISTINCT FROM NEW.default_branch THEN
        PERFORM search_enqueue('code_full', NEW.id);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER project_search AFTER INSERT OR UPDATE ON projects
    FOR EACH ROW EXECUTE FUNCTION search_project();

-- A moved group changes the ancestors of every project below it; a renamed one only
-- their paths.
CREATE FUNCTION search_namespace() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.parent_id IS DISTINCT FROM NEW.parent_id THEN
        PERFORM search_enqueue('namespace_acl', NEW.id);
    ELSIF OLD.full_path IS DISTINCT FROM NEW.full_path THEN
        PERFORM search_enqueue('namespace', NEW.id);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER namespace_search AFTER UPDATE OF parent_id, full_path ON namespaces
    FOR EACH ROW EXECUTE FUNCTION search_namespace();

CREATE FUNCTION search_group() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.deleted_at IS DISTINCT FROM NEW.deleted_at THEN
        PERFORM search_enqueue('namespace_acl', NEW.namespace_id);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER group_search AFTER UPDATE OF deleted_at ON groups
    FOR EACH ROW EXECUTE FUNCTION search_group();

-- A fresh installation indexes whatever already exists.
INSERT INTO search_queue(kind, target_id) VALUES ('all', 0);

GRANT SELECT, INSERT, UPDATE, DELETE ON webhooks, webhook_deliveries, search_queue,
    search_code_state TO bigit_app;
