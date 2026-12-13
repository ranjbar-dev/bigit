CREATE TABLE protected_refs (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK(kind IN ('branch','tag')),
    pattern text NOT NULL CHECK(octet_length(pattern) BETWEEN 1 AND 255),
    push_access_level smallint NOT NULL DEFAULT 40 CHECK(push_access_level IN (0,30,40,50)),
    merge_access_level smallint NOT NULL DEFAULT 40 CHECK(merge_access_level IN (0,30,40,50)),
    allow_force_push boolean NOT NULL DEFAULT false,
    allow_delete boolean NOT NULL DEFAULT false,
    require_signed_commits boolean NOT NULL DEFAULT false,
    required_approvals smallint NOT NULL DEFAULT 0 CHECK(required_approvals BETWEEN 0 AND 100),
    code_owner_approval boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE(project_id,kind,pattern)
);
CREATE INDEX protected_ref_pages ON protected_refs(project_id,id);
CREATE TABLE commit_signatures (
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    sha text NOT NULL CHECK(sha ~ '^[0-9a-f]{40}$'),
    status text NOT NULL CHECK(status IN ('verified','unverified','unknown_key','bad')),
    key_id text, user_id bigint REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(project_id,sha)
);
CREATE TABLE events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    actor_id bigint REFERENCES users(id), project_id bigint REFERENCES projects(id),
    action text NOT NULL, target_type text NOT NULL, target_id bigint,
    data jsonb NOT NULL DEFAULT '{}', created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX project_activity ON events(project_id,id DESC);
CREATE INDEX actor_activity ON events(actor_id,id DESC);
GRANT SELECT,INSERT,UPDATE,DELETE ON protected_refs,commit_signatures TO bigit_app;
GRANT SELECT,INSERT ON events TO bigit_app;
