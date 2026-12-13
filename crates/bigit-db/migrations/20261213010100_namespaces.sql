CREATE TABLE namespaces (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    kind text NOT NULL CHECK(kind IN ('user','group')),
    path citext NOT NULL CHECK(path::text ~ '^[a-z0-9][a-z0-9_-]{0,62}$'),
    full_path citext UNIQUE NOT NULL,
    parent_id bigint REFERENCES namespaces(id),
    owner_user_id bigint REFERENCES users(id),
    depth smallint NOT NULL CHECK(depth BETWEEN 1 AND 10),
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((parent_id IS NULL) = (depth=1)),
    CHECK (kind <> 'user' OR (owner_user_id IS NOT NULL AND parent_id IS NULL))
);
CREATE TABLE groups (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    namespace_id bigint UNIQUE NOT NULL REFERENCES namespaces(id),
    name text NOT NULL CHECK(length(name) BETWEEN 1 AND 128), description text NOT NULL DEFAULT '',
    visibility text NOT NULL DEFAULT 'private' CHECK(visibility IN ('private','internal')),
    require_2fa boolean NOT NULL DEFAULT false, avatar_path text, deleted_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE projects (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    namespace_id bigint NOT NULL REFERENCES namespaces(id),
    name text NOT NULL CHECK(length(name) BETWEEN 1 AND 128),
    path citext NOT NULL CHECK(path::text ~ '^[a-z0-9][a-z0-9_-]{0,62}$'),
    full_path citext UNIQUE NOT NULL,
    description text NOT NULL DEFAULT '',
    visibility text NOT NULL DEFAULT 'private' CHECK(visibility IN ('private','internal')),
    default_branch text NOT NULL DEFAULT 'main',
    repo_storage_path text GENERATED ALWAYS AS (lpad((id%256)::text,3,'0') || '/' || id::text || '.git') STORED,
    wiki_enabled boolean NOT NULL DEFAULT true, issues_enabled boolean NOT NULL DEFAULT true,
    mrs_enabled boolean NOT NULL DEFAULT true, ci_enabled boolean NOT NULL DEFAULT true,
    registry_enabled boolean NOT NULL DEFAULT true, packages_enabled boolean NOT NULL DEFAULT true,
    snippets_enabled boolean NOT NULL DEFAULT true, lfs_enabled boolean NOT NULL DEFAULT true,
    merge_method text NOT NULL DEFAULT 'merge' CHECK(merge_method IN ('merge','squash','ff')),
    squash_option text NOT NULL DEFAULT 'default_off', reset_approvals_on_push boolean NOT NULL DEFAULT true,
    only_merge_if_pipeline_succeeds boolean NOT NULL DEFAULT false,
    only_merge_if_threads_resolved boolean NOT NULL DEFAULT true,
    remove_source_branch_default boolean NOT NULL DEFAULT false,
    ci_config_path text NOT NULL DEFAULT '.bigit-ci.yml',
    ai_backend text CHECK(ai_backend IN ('claude','codex')), ai_auto_review boolean NOT NULL DEFAULT false,
    require_signed_images boolean NOT NULL DEFAULT false,
    archived_at timestamptz, deleted_at timestamptz, forked_from_id bigint REFERENCES projects(id),
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE redirect_routes (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, source_path citext UNIQUE NOT NULL,
    target_type text NOT NULL CHECK(target_type IN ('group','project')), target_id bigint NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE members (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, user_id bigint NOT NULL REFERENCES users(id),
    source_type text NOT NULL CHECK(source_type IN ('group','project')), source_id bigint NOT NULL,
    access_level smallint NOT NULL CHECK(access_level IN (10,20,30,40,50)), expires_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (source_type, source_id, user_id)
);
CREATE INDEX user_memberships ON members(user_id);
CREATE TABLE ssh_keys (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, user_id bigint REFERENCES users(id),
    project_id bigint REFERENCES projects(id), title text NOT NULL, key_type text NOT NULL, public_key text NOT NULL,
    fingerprint_sha256 text UNIQUE NOT NULL, can_push boolean NOT NULL DEFAULT false,
    expires_at timestamptz, last_used_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((user_id IS NULL) <> (project_id IS NULL))
);
CREATE TABLE gpg_keys (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, user_id bigint NOT NULL REFERENCES users(id),
    key_id text NOT NULL, fingerprint text UNIQUE NOT NULL, public_key text NOT NULL, emails text[] NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now()
);
GRANT SELECT, INSERT, UPDATE ON namespaces, groups, projects, redirect_routes TO bigit_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON members, ssh_keys, gpg_keys TO bigit_app;
