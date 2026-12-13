-- M3 merge requests: merge requests with versions, assignees, reviewers, approvals, viewed
-- files and closing issues; diff-note positions on discussions; uploads. Labels, notes,
-- reactions and to-dos are shared with issues through their (target_type, target_id) pairs.

CREATE TABLE merge_requests (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    iid bigint NOT NULL CHECK (iid > 0),
    title text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 255),
    description_md text NOT NULL DEFAULT '' CHECK (octet_length(description_md) <= 102400),
    author_id bigint NOT NULL REFERENCES users(id),
    source_project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    source_branch text NOT NULL CHECK (octet_length(source_branch) BETWEEN 1 AND 255),
    target_branch text NOT NULL CHECK (octet_length(target_branch) BETWEEN 1 AND 255),
    -- 'locked' is held by exactly one merge in progress (GitLab's locked state).
    state text NOT NULL DEFAULT 'opened' CHECK (state IN ('opened','closed','merged','locked')),
    locked_at timestamptz,
    draft boolean NOT NULL DEFAULT false,
    -- Cached conflict check, valid for (merge_status_target_sha, merge_status_head_sha).
    merge_status text NOT NULL DEFAULT 'unchecked'
        CHECK (merge_status IN ('unchecked','checking','can_be_merged','cannot_be_merged')),
    merge_status_target_sha text CHECK (merge_status_target_sha ~ '^[0-9a-f]{40}$'),
    merge_status_head_sha text CHECK (merge_status_head_sha ~ '^[0-9a-f]{40}$'),
    conflict_paths text[] NOT NULL DEFAULT '{}',
    fast_forward boolean NOT NULL DEFAULT false,
    head_sha text NOT NULL CHECK (head_sha ~ '^[0-9a-f]{40}$'),
    base_sha text NOT NULL CHECK (base_sha ~ '^[0-9a-f]{40}$'),
    merge_commit_sha text CHECK (merge_commit_sha ~ '^[0-9a-f]{40}$'),
    squash boolean NOT NULL DEFAULT false,
    remove_source_branch boolean NOT NULL DEFAULT false,
    merge_when_pipeline_succeeds boolean NOT NULL DEFAULT false,
    merge_user_id bigint REFERENCES users(id),
    merged_at timestamptz,
    closed_at timestamptz,
    closed_by_id bigint REFERENCES users(id),
    milestone_id bigint REFERENCES milestones(id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, iid),
    CHECK ((state = 'merged') = (merged_at IS NOT NULL)),
    CHECK ((state = 'closed') = (closed_at IS NOT NULL)),
    CHECK ((state = 'locked') = (locked_at IS NOT NULL)),
    CHECK (source_project_id <> project_id OR source_branch <> target_branch)
);
-- List pages: by creation (iid) or by last update, each filtered by state.
CREATE INDEX mr_pages ON merge_requests(project_id, state, iid);
CREATE INDEX mr_pages_updated ON merge_requests(project_id, state, updated_at, id);
CREATE INDEX mr_all_updated ON merge_requests(project_id, updated_at, id);
-- At most one open merge request per source and target branch.
CREATE UNIQUE INDEX mr_open_pairs ON merge_requests(project_id, source_project_id, source_branch, target_branch)
    WHERE state IN ('opened','locked');
-- Push bookkeeping: open merge requests by source branch and by target branch.
CREATE INDEX mr_sources ON merge_requests(source_project_id, source_branch) WHERE state IN ('opened','locked');
CREATE INDEX mr_targets ON merge_requests(project_id, target_branch) WHERE state IN ('opened','locked');
CREATE INDEX mr_authors ON merge_requests(author_id, project_id);
CREATE INDEX mr_milestones ON merge_requests(milestone_id) WHERE milestone_id IS NOT NULL;
CREATE INDEX mr_titles_trgm ON merge_requests USING gin (title gin_trgm_ops);

CREATE TABLE mr_assignees (
    mr_id bigint NOT NULL REFERENCES merge_requests(id) ON DELETE CASCADE,
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (mr_id, user_id)
);
CREATE INDEX assigned_mrs ON mr_assignees(user_id, mr_id);

CREATE TABLE mr_reviewers (
    mr_id bigint NOT NULL REFERENCES merge_requests(id) ON DELETE CASCADE,
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','reviewed','requested_changes')),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (mr_id, user_id)
);
CREATE INDEX reviewing_mrs ON mr_reviewers(user_id, mr_id);

-- One row per push to the source branch (and at creation): the diff base..head with the
-- target head the version was compared against.
CREATE TABLE mr_versions (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    mr_id bigint NOT NULL REFERENCES merge_requests(id) ON DELETE CASCADE,
    head_sha text NOT NULL CHECK (head_sha ~ '^[0-9a-f]{40}$'),
    base_sha text NOT NULL CHECK (base_sha ~ '^[0-9a-f]{40}$'),
    start_sha text NOT NULL CHECK (start_sha ~ '^[0-9a-f]{40}$'),
    commits_count integer NOT NULL CHECK (commits_count >= 0),
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX mr_version_pages ON mr_versions(mr_id, id);

CREATE TABLE mr_approvals (
    mr_id bigint NOT NULL REFERENCES merge_requests(id) ON DELETE CASCADE,
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    head_sha text NOT NULL CHECK (head_sha ~ '^[0-9a-f]{40}$'),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (mr_id, user_id)
);

-- "Viewed" checkboxes. A mark stays valid while the file's new blob is unchanged.
CREATE TABLE mr_file_views (
    mr_id bigint NOT NULL REFERENCES merge_requests(id) ON DELETE CASCADE,
    user_id bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    path text NOT NULL CHECK (octet_length(path) BETWEEN 1 AND 4096),
    head_sha text NOT NULL CHECK (head_sha ~ '^[0-9a-f]{40}$'),
    blob_sha text NOT NULL CHECK (blob_sha ~ '^[0-9a-f]{40}$'),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (mr_id, user_id, path)
);

-- Issues named by closing patterns in the description or the commit messages; closed when
-- the merge request is merged into the default branch (GitLab's MergeRequestsClosingIssues).
CREATE TABLE mr_closing_issues (
    mr_id bigint NOT NULL REFERENCES merge_requests(id) ON DELETE CASCADE,
    issue_id bigint NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (mr_id, issue_id)
);
CREATE INDEX closing_mrs ON mr_closing_issues(issue_id);

-- Merge-request-sourced mentions; de-duplicates cross-reference system notes.
CREATE TABLE mr_links (
    source_mr_id bigint NOT NULL REFERENCES merge_requests(id) ON DELETE CASCADE,
    target_type text NOT NULL CHECK (target_type IN ('issue','mr')),
    target_id bigint NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (source_mr_id, target_type, target_id)
);

-- Diff discussions: the first note carries the position; original_position keeps the
-- position it was written on, and the discussion becomes outdated when a push removes
-- the line from the diff.
ALTER TABLE notes ADD COLUMN original_position jsonb;
ALTER TABLE discussions ADD COLUMN outdated boolean NOT NULL DEFAULT false;

-- Markdown attachments, stored at uploads/<project_id>/<secret>. The name is metadata only.
CREATE TABLE uploads (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    uploader_id bigint NOT NULL REFERENCES users(id),
    secret text NOT NULL UNIQUE CHECK (secret ~ '^[0-9a-f]{32}$'),
    file_name text NOT NULL CHECK (octet_length(file_name) BETWEEN 1 AND 255),
    size bigint NOT NULL CHECK (size >= 0),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    kind text NOT NULL CHECK (kind IN ('png','jpeg','gif','webp','pdf','zip','gzip','markup','other')),
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX project_uploads ON uploads(project_id, id);

-- Merge requests expose code: readable by Reporter+ members, or by any signed-in user on an
-- internal project, while the project's merge requests are enabled.
CREATE FUNCTION mr_visible(viewer bigint, mr bigint) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT coalesce((
        SELECT effective_level(viewer, p.namespace_id, p.id) >= 20 OR p.visibility = 'internal'
        FROM merge_requests m
        JOIN projects p ON p.id = m.project_id AND p.deleted_at IS NULL AND p.mrs_enabled
        WHERE m.id = mr
    ), false)
$$;
CREATE OR REPLACE FUNCTION noteable_visible(viewer bigint, kind text, target bigint) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT CASE kind WHEN 'issue' THEN issue_visible(viewer, target)
                     WHEN 'mr' THEN mr_visible(viewer, target)
                     ELSE false END
$$;

GRANT SELECT, INSERT, UPDATE, DELETE ON merge_requests, mr_assignees, mr_reviewers, mr_versions,
    mr_approvals, mr_file_views, mr_closing_issues, mr_links, uploads TO bigit_app;
