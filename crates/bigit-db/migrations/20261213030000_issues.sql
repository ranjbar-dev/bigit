-- M3 planning: issues, labels, milestones, discussions and notes, reactions, to-dos and
-- cross-references. Notes, labels, milestones, reactions and to-dos are shared with merge
-- requests through polymorphic (target_type, target_id) / (noteable_type, noteable_id) pairs.
CREATE EXTENSION IF NOT EXISTS pg_trgm;

-- Per-project (or per-group) sequential numbers, allocated race-free by an upsert that holds
-- the row lock until the allocating transaction ends.
CREATE TABLE internal_ids (
    usage text NOT NULL CHECK (usage IN ('issues','merge_requests','milestones','ci_pipelines')),
    project_id bigint REFERENCES projects(id) ON DELETE CASCADE,
    group_id bigint REFERENCES groups(id) ON DELETE CASCADE,
    last_value bigint NOT NULL CHECK (last_value > 0),
    CHECK ((project_id IS NULL) <> (group_id IS NULL)),
    UNIQUE NULLS NOT DISTINCT (usage, project_id, group_id)
);
CREATE FUNCTION next_iid(kind text, project bigint, grp bigint) RETURNS bigint
LANGUAGE sql VOLATILE AS $$
    INSERT INTO internal_ids AS i(usage,project_id,group_id,last_value) VALUES (kind,project,grp,1)
    ON CONFLICT (usage,project_id,group_id) DO UPDATE SET last_value=i.last_value+1
    RETURNING last_value
$$;

-- Group ids of a namespace and all of its ancestors (at most ten levels).
CREATE FUNCTION ancestor_group_ids(ns bigint) RETURNS bigint[]
LANGUAGE sql STABLE AS $$
    WITH RECURSIVE a(id,parent_id) AS (
        SELECT id,parent_id FROM namespaces WHERE id=ns
        UNION ALL
        SELECT n.id,n.parent_id FROM a JOIN namespaces n ON n.id=a.parent_id
    )
    SELECT coalesce(array_agg(g.id),'{}') FROM a JOIN groups g ON g.namespace_id=a.id AND g.deleted_at IS NULL
$$;

-- A scoped label has a title of the form key::value; see bigit-core::issues::scope_key.
CREATE TABLE labels (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint REFERENCES projects(id) ON DELETE CASCADE,
    group_id bigint REFERENCES groups(id) ON DELETE CASCADE,
    title text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 255 AND strpos(title, ',') = 0),
    color text NOT NULL CHECK (color ~ '^#[0-9a-f]{6}$'),
    description text NOT NULL DEFAULT '' CHECK (char_length(description) <= 500),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((project_id IS NULL) <> (group_id IS NULL)),
    UNIQUE NULLS NOT DISTINCT (project_id, group_id, title)
);
CREATE INDEX label_pages_project ON labels(project_id, id) WHERE project_id IS NOT NULL;
CREATE INDEX label_pages_group ON labels(group_id, id) WHERE group_id IS NOT NULL;

CREATE TABLE milestones (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint REFERENCES projects(id) ON DELETE CASCADE,
    group_id bigint REFERENCES groups(id) ON DELETE CASCADE,
    iid bigint NOT NULL,
    title text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 255),
    description text NOT NULL DEFAULT '' CHECK (octet_length(description) <= 102400),
    start_date date,
    due_date date,
    state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','closed')),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((project_id IS NULL) <> (group_id IS NULL)),
    CHECK (start_date IS NULL OR due_date IS NULL OR start_date <= due_date),
    UNIQUE NULLS NOT DISTINCT (project_id, group_id, iid),
    UNIQUE NULLS NOT DISTINCT (project_id, group_id, title)
);
CREATE INDEX milestone_pages_project ON milestones(project_id, id) WHERE project_id IS NOT NULL;
CREATE INDEX milestone_pages_group ON milestones(group_id, id) WHERE group_id IS NOT NULL;

CREATE TABLE issues (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    iid bigint NOT NULL CHECK (iid > 0),
    title text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 255),
    description_md text NOT NULL DEFAULT '' CHECK (octet_length(description_md) <= 102400),
    author_id bigint NOT NULL REFERENCES users(id),
    state text NOT NULL DEFAULT 'opened' CHECK (state IN ('opened','closed')),
    confidential boolean NOT NULL DEFAULT false,
    milestone_id bigint REFERENCES milestones(id) ON DELETE SET NULL,
    due_date date,
    closed_at timestamptz,
    closed_by_id bigint REFERENCES users(id),
    relative_position bigint,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, iid),
    CHECK ((state = 'closed') = (closed_at IS NOT NULL))
);
-- List pages: by creation (iid) or by last update, each filtered by state.
CREATE INDEX issue_pages ON issues(project_id, state, iid);
CREATE INDEX issue_pages_updated ON issues(project_id, state, updated_at, id);
CREATE INDEX issue_authors ON issues(author_id, project_id);
CREATE INDEX issue_milestones ON issues(milestone_id) WHERE milestone_id IS NOT NULL;
CREATE INDEX issue_titles_trgm ON issues USING gin (title gin_trgm_ops);

CREATE TABLE issue_assignees (
    issue_id bigint NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (issue_id, user_id)
);
CREATE INDEX assigned_issues ON issue_assignees(user_id, issue_id);

CREATE TABLE labels_links (
    label_id bigint NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    target_type text NOT NULL CHECK (target_type IN ('issue','mr')),
    target_id bigint NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (target_type, target_id, label_id)
);
CREATE INDEX labelled_targets ON labels_links(label_id, target_type, target_id);

-- Every note belongs to a discussion. A plain comment or a system note is a discussion with
-- individual_note = true; replying to an individual comment turns it into a thread.
CREATE TABLE discussions (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    noteable_type text NOT NULL CHECK (noteable_type IN ('issue','mr','commit','snippet')),
    noteable_id bigint NOT NULL,
    individual_note boolean NOT NULL DEFAULT false,
    resolvable boolean NOT NULL DEFAULT false,
    resolved_at timestamptz,
    resolved_by_id bigint REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (resolvable OR resolved_at IS NULL),
    CHECK ((resolved_at IS NULL) = (resolved_by_id IS NULL))
);
CREATE INDEX noteable_discussions ON discussions(noteable_type, noteable_id, id);

CREATE TABLE notes (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    discussion_id bigint NOT NULL REFERENCES discussions(id) ON DELETE CASCADE,
    author_id bigint NOT NULL REFERENCES users(id),
    body_md text NOT NULL CHECK (octet_length(body_md) BETWEEN 1 AND 102400),
    system boolean NOT NULL DEFAULT false,
    -- What a system note records (label, milestone, assignee, title, description, closed,
    -- reopened, confidential, due_date, cross_reference). Null for user notes.
    system_action text,
    -- The resource that mentioned the noteable, for cross_reference notes. The note is shown
    -- only to viewers who can read that source.
    source_type text CHECK (source_type IN ('issue','mr')),
    source_id bigint,
    position jsonb,
    suggestion_applied_at timestamptz,
    edited_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (system = (system_action IS NOT NULL)),
    CHECK ((source_type IS NULL) = (source_id IS NULL)),
    CHECK (source_type IS NULL OR system_action = 'cross_reference')
);
CREATE INDEX discussion_notes ON notes(discussion_id, id);

CREATE TABLE reactions (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    target_type text NOT NULL CHECK (target_type IN ('issue','mr','note')),
    target_id bigint NOT NULL,
    emoji text NOT NULL CHECK (emoji ~ '^[a-z0-9_+-]{1,64}$'),
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (target_type, target_id, emoji, user_id)
);
CREATE INDEX reaction_pages ON reactions(target_type, target_id, id);

-- Issue-sourced relations. 'mentions' de-duplicates cross-reference system notes.
CREATE TABLE issue_links (
    source_issue_id bigint NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    target_type text NOT NULL CHECK (target_type IN ('issue','mr')),
    target_id bigint NOT NULL,
    kind text NOT NULL CHECK (kind IN ('closes','relates','mentions')),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (source_issue_id, target_type, target_id, kind)
);
CREATE INDEX issue_link_targets ON issue_links(target_type, target_id);

CREATE TABLE todos (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    author_id bigint NOT NULL REFERENCES users(id),
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    target_type text NOT NULL CHECK (target_type IN ('issue','mr')),
    target_id bigint NOT NULL,
    note_id bigint REFERENCES notes(id) ON DELETE SET NULL,
    action text NOT NULL CHECK (action IN ('assigned','mentioned','directly_addressed',
        'review_requested','approval_required','build_failed','marked','unmergeable')),
    state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','done')),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX todo_pages ON todos(user_id, state, id);
CREATE INDEX pending_target_todos ON todos(target_type, target_id, user_id) WHERE state = 'pending';

-- Whether a user can see an issue: project readable (member, or any signed-in user on an
-- internal project), issues enabled, and for confidential issues Reporter+, the author or
-- an assignee (SECURITY.md §3). Used for cross-references, to-dos and mentions.
CREATE FUNCTION issue_visible(viewer bigint, issue bigint) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT coalesce((
        SELECT (l.level >= 10 OR p.visibility = 'internal')
           AND (NOT i.confidential OR l.level >= 20 OR i.author_id = viewer
                OR EXISTS (SELECT 1 FROM issue_assignees a WHERE a.issue_id = i.id AND a.user_id = viewer))
        FROM issues i
        JOIN projects p ON p.id = i.project_id AND p.deleted_at IS NULL AND p.issues_enabled
        CROSS JOIN LATERAL (SELECT effective_level(viewer, p.namespace_id, p.id) AS level) l
        WHERE i.id = issue
    ), false)
$$;
-- Merge requests extend this function when they land.
CREATE FUNCTION noteable_visible(viewer bigint, kind text, target bigint) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT CASE kind WHEN 'issue' THEN issue_visible(viewer, target) ELSE false END
$$;

GRANT SELECT, INSERT, UPDATE ON internal_ids TO bigit_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON labels, milestones, issues, issue_assignees, labels_links,
    discussions, notes, reactions, issue_links, todos TO bigit_app;
