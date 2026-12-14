-- Package registries (M6, docs/REGISTRY.md §2): npm, cargo and generic packages of a
-- project. One `packages` row per name and version; its files are stored
-- content-addressed per project at packages/<type>/<project_id>/sha256/<aa>/<hex> and
-- never under a client-supplied name.

CREATE TABLE packages (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    package_type text NOT NULL CHECK (package_type IN ('npm','cargo','generic')),
    name text NOT NULL CHECK (octet_length(name) BETWEEN 1 AND 255),
    -- What names collide on: cargo names lowercased with '-' folded to '_' (crates.io),
    -- npm and generic names as they are.
    normalized_name text NOT NULL CHECK (octet_length(normalized_name) BETWEEN 1 AND 255),
    version text NOT NULL CHECK (octet_length(version) BETWEEN 1 AND 255),
    status text NOT NULL DEFAULT 'default' CHECK (status IN ('default','hidden','yanked')),
    -- npm: the version manifest (plus `deprecated`); cargo: {index, info}; generic: {}.
    metadata jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (octet_length(metadata::text) <= 1048576),
    readme text CHECK (octet_length(readme) <= 524288),
    creator_id bigint REFERENCES users(id) ON DELETE SET NULL,
    pipeline_id bigint REFERENCES ci_pipelines(id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, package_type, name, version)
);
-- The project's package list (keyset on id, newest first).
CREATE INDEX packages_by_project ON packages(project_id, id DESC);
-- Versions of one package of a project (packuments, index files, `latest`).
CREATE INDEX packages_by_name ON packages(project_id, package_type, normalized_name, id);
-- Group-wide lookups: npm scope resolution and the cargo index of a group.
CREATE INDEX packages_by_type_name ON packages(package_type, normalized_name) INCLUDE (project_id);

CREATE TABLE package_files (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    package_id bigint NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
    -- Copied from the package: the storage key is (type, project, sha256).
    project_id bigint NOT NULL,
    package_type text NOT NULL CHECK (package_type IN ('npm','cargo','generic')),
    file_name text NOT NULL CHECK (octet_length(file_name) BETWEEN 1 AND 255),
    size bigint NOT NULL CHECK (size >= 0),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    sha1 text CHECK (sha1 ~ '^[0-9a-f]{40}$'),
    sha512 text CHECK (sha512 ~ '^[0-9a-f]{128}$'),
    creator_id bigint REFERENCES users(id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (package_id, file_name)
);
-- Whether stored content is still referenced (cleanup, uploads).
CREATE INDEX package_files_by_content ON package_files(project_id, package_type, sha256);

-- npm dist-tags: one version per tag and package name.
CREATE TABLE package_tags (
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    package_type text NOT NULL CHECK (package_type IN ('npm')),
    normalized_name text NOT NULL,
    tag text NOT NULL CHECK (tag ~ '^[A-Za-z0-9._-]{1,64}$'),
    package_id bigint NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id, package_type, normalized_name, tag)
);
CREATE INDEX package_tags_by_package ON package_tags(package_id);

-- Stored bytes per project (logical: every file counted), maintained by triggers and
-- checked against the quota when a file is recorded.
CREATE TABLE package_usage (
    project_id bigint PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    bytes bigint NOT NULL DEFAULT 0,
    files bigint NOT NULL DEFAULT 0
);

-- Stored objects that may have lost their last reference: queued when a file row is
-- deleted (also by cascades) and before a publish moves a file into place. The server's
-- cleanup task deletes the object if nothing references it, under the content lock.
CREATE TABLE package_file_orphans (
    project_id bigint NOT NULL,
    package_type text NOT NULL CHECK (package_type IN ('npm','cargo','generic')),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    queued_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id, package_type, sha256)
);
CREATE INDEX package_file_orphans_by_age ON package_file_orphans(queued_at);

CREATE FUNCTION package_file_added() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO package_usage(project_id, bytes, files) VALUES (NEW.project_id, NEW.size, 1)
    ON CONFLICT (project_id) DO UPDATE
        SET bytes = package_usage.bytes + EXCLUDED.bytes, files = package_usage.files + 1;
    RETURN NULL;
END $$;

CREATE FUNCTION package_file_removed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE package_usage SET bytes = greatest(bytes - OLD.size, 0), files = greatest(files - 1, 0)
        WHERE project_id = OLD.project_id;
    INSERT INTO package_file_orphans(project_id, package_type, sha256)
        VALUES (OLD.project_id, OLD.package_type, OLD.sha256)
    ON CONFLICT (project_id, package_type, sha256) DO UPDATE SET queued_at = now();
    RETURN NULL;
END $$;

CREATE TRIGGER package_file_added AFTER INSERT ON package_files
    FOR EACH ROW EXECUTE FUNCTION package_file_added();
CREATE TRIGGER package_file_removed AFTER DELETE ON package_files
    FOR EACH ROW EXECUTE FUNCTION package_file_removed();

GRANT SELECT, INSERT, UPDATE, DELETE ON packages, package_files, package_tags, package_usage,
    package_file_orphans TO bigit_app;
