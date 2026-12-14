-- M7: Git LFS (REPO-6), repository import (REPO-7) and pull and push mirroring (REPO-8).

-- LFS objects are stored once, content addressed (storage key lfs/sha256/<aa>/<bb>/<oid>),
-- and readable only through a per-project link: knowing an oid grants nothing.
CREATE TABLE lfs_objects (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    oid text NOT NULL UNIQUE CHECK (oid ~ '^[0-9a-f]{64}$'),
    size bigint NOT NULL CHECK (size >= 0),
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE lfs_objects_projects (
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    lfs_object_id bigint NOT NULL REFERENCES lfs_objects(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id, lfs_object_id)
);
CREATE INDEX lfs_object_links ON lfs_objects_projects(lfs_object_id);

-- Per-project LFS usage, maintained by a trigger (never counted on read).
CREATE TABLE lfs_project_usage (
    project_id bigint PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    objects bigint NOT NULL DEFAULT 0 CHECK (objects >= 0),
    size bigint NOT NULL DEFAULT 0 CHECK (size >= 0)
);
CREATE FUNCTION lfs_usage() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        INSERT INTO lfs_project_usage AS u(project_id, objects, size)
        SELECT NEW.project_id, 1, o.size FROM lfs_objects o WHERE o.id = NEW.lfs_object_id
        ON CONFLICT (project_id) DO UPDATE SET objects = u.objects + 1, size = u.size + excluded.size;
        RETURN NEW;
    END IF;
    UPDATE lfs_project_usage SET objects = greatest(objects - 1, 0),
        size = greatest(size - coalesce((SELECT o.size FROM lfs_objects o WHERE o.id = OLD.lfs_object_id), 0), 0)
    WHERE project_id = OLD.project_id;
    RETURN OLD;
END $$;
CREATE TRIGGER lfs_link_usage AFTER INSERT OR DELETE ON lfs_objects_projects
    FOR EACH ROW EXECUTE FUNCTION lfs_usage();

-- File locks (LFS File Locking API). One lock per path and project.
CREATE TABLE lfs_locks (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    path text NOT NULL CHECK (octet_length(path) BETWEEN 1 AND 4096),
    user_id bigint NOT NULL REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, path)
);
CREATE INDEX lfs_lock_pages ON lfs_locks(project_id, id);

-- Remote mirrors. `url` never contains credentials; they are sealed in credentials_enc
-- (AD mirrors:credentials_enc:<id>) and never returned. One pull mirror per project.
CREATE TABLE mirrors (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    direction text NOT NULL CHECK (direction IN ('pull','push')),
    url text NOT NULL CHECK (octet_length(url) BETWEEN 1 AND 2048),
    auth_method text NOT NULL DEFAULT 'none' CHECK (auth_method IN ('none','password')),
    credentials_enc bytea,
    enabled boolean NOT NULL DEFAULT true,
    only_protected_branches boolean NOT NULL DEFAULT false,
    -- Push: never overwrite or delete refs that diverged on the remote.
    keep_divergent_refs boolean NOT NULL DEFAULT false,
    -- Pull: overwrite local branches and tags that diverged (and drop refs gone upstream).
    overwrite_diverged_branches boolean NOT NULL DEFAULT false,
    -- Pull: run pipelines for mirrored updates (GitLab mirror_trigger_builds).
    trigger_builds boolean NOT NULL DEFAULT false,
    interval_minutes integer NOT NULL CHECK (interval_minutes BETWEEN 5 AND 1440),
    update_status text NOT NULL DEFAULT 'none'
        CHECK (update_status IN ('none','scheduled','started','finished','failed')),
    last_error text CHECK (octet_length(last_error) <= 1024),
    last_update_started_at timestamptz,
    last_update_at timestamptz,
    last_successful_update_at timestamptz,
    failures integer NOT NULL DEFAULT 0 CHECK (failures >= 0),
    next_run_at timestamptz NOT NULL DEFAULT now(),
    locked_until timestamptz,
    -- Incremented by every claim; a run may only finish the claim it holds.
    run bigint NOT NULL DEFAULT 0,
    last_manual_at timestamptz,
    created_by bigint NOT NULL REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX one_pull_mirror ON mirrors(project_id) WHERE direction = 'pull';
CREATE INDEX mirror_pages ON mirrors(project_id, id);
CREATE INDEX due_mirrors ON mirrors(next_run_at, id) WHERE enabled;

-- Project imports (by URL, from GitLab through its API, from GitHub by URL). Credentials
-- are sealed (AD imports:credentials_enc:<id>), used by the importer only and removed when
-- the import ends. `stage` makes the GitLab import resumable.
CREATE TABLE imports (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL UNIQUE REFERENCES projects(id) ON DELETE CASCADE,
    source text NOT NULL CHECK (source IN ('url','gitlab','github')),
    source_url text NOT NULL CHECK (octet_length(source_url) BETWEEN 1 AND 2048),
    source_project text CHECK (octet_length(source_project) BETWEEN 1 AND 1024),
    credentials_enc bytea,
    status text NOT NULL DEFAULT 'scheduled'
        CHECK (status IN ('scheduled','started','finished','failed')),
    stage text NOT NULL DEFAULT 'repository'
        CHECK (stage IN ('repository','labels','milestones','issues','merge_requests','done')),
    stats jsonb NOT NULL DEFAULT '{}',
    error text CHECK (octet_length(error) <= 1024),
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    run_at timestamptz NOT NULL DEFAULT now(),
    locked_until timestamptz,
    run bigint NOT NULL DEFAULT 0,
    created_by bigint NOT NULL REFERENCES users(id),
    started_at timestamptz,
    finished_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((status IN ('finished','failed')) = (finished_at IS NOT NULL))
);
CREATE INDEX due_imports ON imports(run_at, id) WHERE status IN ('scheduled','started');
CREATE INDEX running_imports ON imports(created_by) WHERE status IN ('scheduled','started');

-- What an import already created (source id → BiGit id): a resumed import skips these.
CREATE TABLE import_entities (
    import_id bigint NOT NULL REFERENCES imports(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('label','milestone','issue','merge_request')),
    source_id bigint NOT NULL,
    target_id bigint NOT NULL,
    PRIMARY KEY (import_id, kind, source_id)
);

GRANT SELECT, INSERT, UPDATE, DELETE ON lfs_objects, lfs_objects_projects, lfs_project_usage,
    lfs_locks, mirrors, imports, import_entities TO bigit_app;
