-- M7: issue boards and relative positioning, snippets, releases (REPO-10).
-- Wiki pages live in the project's wiki repository (`<shard>/<id>.wiki.git`); they need no
-- table. Snippet files live in one small bare repository per snippet.

-- ---------------------------------------------------------------------------------------
-- Relative positions. Issues of every project under one root namespace share one order
-- (GitLab's RelativePositioning scope), so group boards order issues from different
-- projects consistently. Positions are sparse integers; NULL sorts last (then newest
-- first). Moves are serialized per root namespace with a transaction advisory lock.

CREATE FUNCTION root_namespace_id(ns bigint) RETURNS bigint
LANGUAGE sql STABLE AS $$
    WITH RECURSIVE a(id, parent_id) AS (
        SELECT id, parent_id FROM namespaces WHERE id = ns
        UNION ALL
        SELECT n.id, n.parent_id FROM a JOIN namespaces n ON n.id = a.parent_id
    )
    SELECT id FROM a WHERE parent_id IS NULL
$$;

-- Every project (including deleted ones) below a root namespace.
CREATE FUNCTION namespace_tree_project_ids(root bigint) RETURNS bigint[]
LANGUAGE sql STABLE AS $$
    WITH RECURSIVE t(id) AS (
        SELECT root
        UNION ALL
        SELECT n.id FROM t JOIN namespaces n ON n.parent_id = t.id
    )
    SELECT coalesce(array_agg(p.id), '{}') FROM t JOIN projects p ON p.namespace_id = t.id
$$;

-- Board lists read one project's open or closed issues in board order.
CREATE INDEX issue_board_order ON issues(project_id, state, relative_position ASC NULLS LAST, id DESC);
-- Neighbour lookups and rebalancing within a scope.
CREATE INDEX issue_positions ON issues(project_id, relative_position) WHERE relative_position IS NOT NULL;

-- ---------------------------------------------------------------------------------------
-- Boards (ISS-5): project boards and group boards, each with an optional backlog ("Open")
-- list, ordered label lists and an optional closed list.

CREATE TABLE boards (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint REFERENCES projects(id) ON DELETE CASCADE,
    group_id bigint REFERENCES groups(id) ON DELETE CASCADE,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 255),
    hide_backlog_list boolean NOT NULL DEFAULT false,
    hide_closed_list boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((project_id IS NULL) <> (group_id IS NULL))
);
CREATE INDEX board_pages_project ON boards(project_id, id) WHERE project_id IS NOT NULL;
CREATE INDEX board_pages_group ON boards(group_id, id) WHERE group_id IS NOT NULL;

CREATE TABLE board_lists (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    board_id bigint NOT NULL REFERENCES boards(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('backlog', 'label', 'closed')),
    label_id bigint REFERENCES labels(id) ON DELETE CASCADE,
    -- Label lists only: 0-based, contiguous per board.
    position integer CHECK (position >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((kind = 'label') = (label_id IS NOT NULL)),
    CHECK ((kind = 'label') = (position IS NOT NULL)),
    UNIQUE (board_id, label_id)
);
CREATE UNIQUE INDEX board_list_singletons ON board_lists(board_id, kind) WHERE kind <> 'label';
CREATE INDEX board_list_labels ON board_lists(label_id) WHERE label_id IS NOT NULL;

-- Can `viewer` read board `board`? Project boards follow the issue tracker (Guest, or any
-- signed-in user on an internal project); group boards need Guest in the group.
CREATE FUNCTION board_visible(viewer bigint, board bigint) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT coalesce((
        SELECT CASE WHEN b.project_id IS NOT NULL THEN (
                   SELECT (effective_level(viewer, p.namespace_id, p.id) >= 10 OR p.visibility = 'internal')
                   FROM projects p WHERE p.id = b.project_id AND p.deleted_at IS NULL AND p.issues_enabled)
               ELSE (
                   SELECT effective_level(viewer, g.namespace_id, NULL) >= 10
                   FROM groups g WHERE g.id = b.group_id AND g.deleted_at IS NULL)
               END
        FROM boards b WHERE b.id = board
    ), false)
$$;

-- Realtime: `board:<id>:updated` when a board, its lists or an issue that may appear on it
-- changes (state, position, labels). Clients refetch the board's lists and issues.
CREATE FUNCTION realtime_boards_of_project(project bigint) RETURNS void
LANGUAGE sql VOLATILE AS $$
    SELECT realtime_event('board:' || b.id, 'updated') FROM boards b
    WHERE b.project_id = project
       OR b.group_id = ANY((SELECT ancestor_group_ids(p.namespace_id) FROM projects p WHERE p.id = project)::bigint[])
$$;

CREATE FUNCTION realtime_board_issue() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM realtime_boards_of_project(NEW.project_id);
    RETURN NULL;
END $$;
CREATE TRIGGER issue_board_realtime AFTER UPDATE OF state, relative_position, confidential, title ON issues
    FOR EACH ROW WHEN (OLD.state IS DISTINCT FROM NEW.state
                       OR OLD.relative_position IS DISTINCT FROM NEW.relative_position
                       OR OLD.confidential IS DISTINCT FROM NEW.confidential
                       OR OLD.title IS DISTINCT FROM NEW.title)
    EXECUTE FUNCTION realtime_board_issue();

CREATE FUNCTION realtime_board_issue_insert() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM realtime_boards_of_project(NEW.project_id);
    RETURN NULL;
END $$;
CREATE TRIGGER issue_board_realtime_insert AFTER INSERT ON issues
    FOR EACH ROW EXECUTE FUNCTION realtime_board_issue_insert();

CREATE FUNCTION realtime_board_label() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE l labels_links;
BEGIN
    IF TG_OP = 'DELETE' THEN l := OLD; ELSE l := NEW; END IF;
    IF l.target_type = 'issue' THEN
        PERFORM realtime_boards_of_project((SELECT project_id FROM issues WHERE id = l.target_id));
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER label_link_board_realtime AFTER INSERT OR DELETE ON labels_links
    FOR EACH ROW EXECUTE FUNCTION realtime_board_label();

CREATE FUNCTION realtime_board_list() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE board bigint;
BEGIN
    IF TG_OP = 'DELETE' THEN board := OLD.board_id; ELSE board := NEW.board_id; END IF;
    PERFORM realtime_event('board:' || board, 'updated');
    RETURN NULL;
END $$;
CREATE TRIGGER board_list_realtime AFTER INSERT OR UPDATE OR DELETE ON board_lists
    FOR EACH ROW EXECUTE FUNCTION realtime_board_list();

CREATE FUNCTION realtime_board() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM realtime_event('board:' || NEW.id, 'updated');
    RETURN NULL;
END $$;
CREATE TRIGGER board_realtime AFTER UPDATE ON boards
    FOR EACH ROW WHEN (OLD.* IS DISTINCT FROM NEW.*) EXECUTE FUNCTION realtime_board();

-- ---------------------------------------------------------------------------------------
-- Snippets (SNIP-1): personal (project_id NULL) or project snippets. Files live in
-- `snippets/<shard>/<id>.git`; `file_paths` mirrors the head tree for list pages.

CREATE TABLE snippets (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint REFERENCES projects(id) ON DELETE CASCADE,
    author_id bigint NOT NULL REFERENCES users(id),
    title text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 255),
    description text NOT NULL DEFAULT '' CHECK (octet_length(description) <= 102400),
    -- No public visibility in v1 (GRP-3). `internal`: every signed-in user (personal) or
    -- every reader of the project; `private`: the author (personal) or project members.
    visibility text NOT NULL DEFAULT 'private' CHECK (visibility IN ('private', 'internal')),
    file_paths text[] NOT NULL DEFAULT '{}' CHECK (cardinality(file_paths) <= 10),
    head_sha text CHECK (head_sha ~ '^[0-9a-f]{40}$'),
    repo_storage_path text GENERATED ALWAYS AS
        ('snippets/' || lpad((id % 256)::text, 3, '0') || '/' || id::text || '.git') STORED,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX snippet_pages_project ON snippets(project_id, id) WHERE project_id IS NOT NULL;
CREATE INDEX snippet_pages_personal ON snippets(author_id, id) WHERE project_id IS NULL;
CREATE INDEX snippet_pages_explore ON snippets(id) WHERE project_id IS NULL AND visibility = 'internal';

-- Can `viewer` read snippet `snippet`?
CREATE FUNCTION snippet_visible(viewer bigint, snippet bigint) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT coalesce((
        SELECT CASE WHEN s.project_id IS NULL THEN
                   s.author_id = viewer OR s.visibility = 'internal'
               ELSE (
                   SELECT p.snippets_enabled
                      AND (l.level >= 10 OR (p.visibility = 'internal' AND s.visibility = 'internal'))
                   FROM projects p CROSS JOIN LATERAL (SELECT effective_level(viewer, p.namespace_id, p.id) AS level) l
                   WHERE p.id = s.project_id AND p.deleted_at IS NULL)
               END
        FROM snippets s JOIN users u ON u.id = viewer AND u.state = 'active'
        WHERE s.id = snippet
    ), false)
$$;

-- Snippet discussions use the existing `discussions.noteable_type = 'snippet'` value.
CREATE OR REPLACE FUNCTION noteable_visible(viewer bigint, kind text, target bigint) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT CASE kind WHEN 'issue' THEN issue_visible(viewer, target)
                     WHEN 'mr' THEN mr_visible(viewer, target)
                     WHEN 'snippet' THEN snippet_visible(viewer, target)
                     ELSE false END
$$;

-- ---------------------------------------------------------------------------------------
-- Releases (REPO-10): one per tag, with asset links and optional milestones.

CREATE TABLE releases (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    tag text NOT NULL CHECK (char_length(tag) BETWEEN 1 AND 255),
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 255),
    description_md text NOT NULL DEFAULT '' CHECK (octet_length(description_md) <= 1048576),
    author_id bigint REFERENCES users(id) ON DELETE SET NULL,
    -- The tag's commit when the release was created.
    commit_sha text NOT NULL CHECK (commit_sha ~ '^[0-9a-f]{40}$'),
    released_at timestamptz NOT NULL DEFAULT now(),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, tag)
);
-- The list (GitLab: newest `released_at` first) and the latest-release permalink.
CREATE INDEX release_pages ON releases(project_id, released_at DESC, id DESC);

CREATE TABLE release_links (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    release_id bigint NOT NULL REFERENCES releases(id) ON DELETE CASCADE,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 255),
    url text NOT NULL CHECK (char_length(url) BETWEEN 1 AND 2048),
    link_type text NOT NULL DEFAULT 'other' CHECK (link_type IN ('other', 'runbook', 'image', 'package')),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (release_id, name),
    UNIQUE (release_id, url)
);

CREATE TABLE release_milestones (
    release_id bigint NOT NULL REFERENCES releases(id) ON DELETE CASCADE,
    milestone_id bigint NOT NULL REFERENCES milestones(id) ON DELETE CASCADE,
    PRIMARY KEY (release_id, milestone_id)
);
CREATE INDEX release_milestone_targets ON release_milestones(milestone_id);

GRANT SELECT, INSERT, UPDATE, DELETE ON boards, board_lists, snippets, releases, release_links,
    release_milestones TO bigit_app;
