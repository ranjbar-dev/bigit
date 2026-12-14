-- Container registry (M5, docs/REGISTRY.md): repositories, manifests and their references,
-- tags, content-addressed blobs with per-repository links, resumable upload sessions,
-- cleanup policies, vulnerability scans, cosign signatures and trusted signing keys.
-- Digests are `sha256:<64 lowercase hex>`; blob bytes live on disk under
-- registry/blobs/sha256/<aa>/<hex>, never in the database.

CREATE TABLE registry_repositories (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    -- '' for the project's own repository, else up to three OCI path components.
    name text NOT NULL CHECK (name = '' OR (octet_length(name) <= 255 AND name ~
        '^[a-z0-9]+(([._]|__|-+)[a-z0-9]+)*(/[a-z0-9]+(([._]|__|-+)[a-z0-9]+)*){0,2}$')),
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, name)
);

CREATE TABLE registry_blobs (
    digest text PRIMARY KEY CHECK (digest ~ '^sha256:[0-9a-f]{64}$'),
    size bigint NOT NULL CHECK (size >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    -- Fence for garbage collection: every upload, mount and manifest push that references
    -- the blob moves this forward, and GC only deletes blobs untouched for the grace period.
    last_referenced_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX registry_blobs_by_age ON registry_blobs(last_referenced_at);

-- Which repositories may read a blob (SECURITY.md §8): a digest alone grants nothing.
CREATE TABLE registry_blob_links (
    repository_id bigint NOT NULL REFERENCES registry_repositories(id) ON DELETE CASCADE,
    digest text NOT NULL REFERENCES registry_blobs(digest),
    -- GC fence like registry_blobs.last_referenced_at: manifest pushes touch the links
    -- they rely on, and GC only removes links untouched for the grace period.
    referenced_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (repository_id, digest)
);
CREATE INDEX registry_blob_links_by_digest ON registry_blob_links(digest);

CREATE TABLE registry_manifests (
    repository_id bigint NOT NULL REFERENCES registry_repositories(id) ON DELETE CASCADE,
    digest text NOT NULL CHECK (digest ~ '^sha256:[0-9a-f]{64}$'),
    media_type text NOT NULL CHECK (octet_length(media_type) BETWEEN 1 AND 255),
    -- The manifest's own size (its bytes are stored as a blob with this digest).
    size bigint NOT NULL CHECK (size BETWEEN 0 AND 4194304),
    -- Config plus layers (images); 0 for indexes.
    content_size bigint NOT NULL DEFAULT 0 CHECK (content_size >= 0),
    config_digest text CHECK (config_digest ~ '^sha256:[0-9a-f]{64}$'),
    config_media_type text CHECK (octet_length(config_media_type) <= 255),
    subject_digest text CHECK (subject_digest ~ '^sha256:[0-9a-f]{64}$'),
    artifact_type text CHECK (octet_length(artifact_type) <= 255),
    annotations jsonb CHECK (octet_length(annotations::text) <= 16384),
    -- Image config summary {architecture, os, variant, created, labels} (images only).
    config jsonb CHECK (octet_length(config::text) <= 262144),
    -- Cosign signatures, attestations and SBOMs (never blocked by require_signed_images).
    supply_chain boolean NOT NULL DEFAULT false,
    -- NULL until the signatures of this manifest were verified against the trusted keys.
    signatures_checked_at timestamptz,
    pushed_by bigint REFERENCES users(id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    -- GC fence: pushes of the manifest, of a tag for it and of an index listing it.
    referenced_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (repository_id, digest)
);
CREATE INDEX registry_referrers ON registry_manifests(repository_id, subject_digest)
    WHERE subject_digest IS NOT NULL;
CREATE INDEX registry_signature_checks ON registry_manifests(created_at)
    WHERE signatures_checked_at IS NULL;

-- What each manifest references, in order: the config and layer blobs of an image, the
-- manifests of an index.
CREATE TABLE registry_manifest_references (
    repository_id bigint NOT NULL,
    manifest_digest text NOT NULL,
    position integer NOT NULL CHECK (position BETWEEN 0 AND 1000),
    kind text NOT NULL CHECK (kind IN ('config','layer','manifest')),
    digest text NOT NULL CHECK (digest ~ '^sha256:[0-9a-f]{64}$'),
    media_type text NOT NULL CHECK (octet_length(media_type) <= 255),
    size bigint NOT NULL CHECK (size >= 0),
    -- {os, architecture, variant} of an index entry.
    platform jsonb CHECK (octet_length(platform::text) <= 1024),
    PRIMARY KEY (repository_id, manifest_digest, position),
    FOREIGN KEY (repository_id, manifest_digest)
        REFERENCES registry_manifests(repository_id, digest) ON DELETE CASCADE
);
CREATE INDEX registry_references_by_digest ON registry_manifest_references(repository_id, digest);
CREATE INDEX registry_references_global ON registry_manifest_references(digest);

CREATE TABLE registry_tags (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    repository_id bigint NOT NULL REFERENCES registry_repositories(id) ON DELETE CASCADE,
    -- Byte-wise order for the lexical tag listing of the distribution API.
    name text COLLATE "C" NOT NULL CHECK (name ~ '^[A-Za-z0-9_][A-Za-z0-9._-]{0,127}$'),
    manifest_digest text NOT NULL,
    pushed_by bigint REFERENCES users(id) ON DELETE SET NULL,
    pushed_at timestamptz NOT NULL DEFAULT now(),
    last_pulled_at timestamptz,
    UNIQUE (repository_id, name),
    FOREIGN KEY (repository_id, manifest_digest)
        REFERENCES registry_manifests(repository_id, digest) ON DELETE CASCADE
);
CREATE INDEX registry_tags_by_manifest ON registry_tags(repository_id, manifest_digest);
CREATE INDEX registry_tags_recent ON registry_tags(pushed_at);

-- Resumable upload sessions; the data is at registry/uploads/<id>.
CREATE TABLE registry_uploads (
    id text PRIMARY KEY CHECK (id ~ '^[0-9a-f]{32}$'),
    repository_id bigint NOT NULL REFERENCES registry_repositories(id) ON DELETE CASCADE,
    size bigint NOT NULL DEFAULT 0 CHECK (size >= 0),
    -- SHA-256 of the data when it arrived in one piece (saves re-reading it on completion).
    single_chunk_digest text CHECK (single_chunk_digest ~ '^sha256:[0-9a-f]{64}$'),
    -- Set while a request appends, so concurrent appends cannot interleave.
    busy_until timestamptz,
    created_by bigint REFERENCES users(id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX registry_uploads_by_age ON registry_uploads(updated_at);

CREATE TABLE registry_cleanup_policies (
    project_id bigint PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    enabled boolean NOT NULL DEFAULT false,
    cadence text NOT NULL DEFAULT '1d' CHECK (cadence IN ('1d','7d','14d','1month','3month')),
    keep_n integer CHECK (keep_n IN (1,5,10,25,50,100)),
    older_than_days integer CHECK (older_than_days IN (7,14,30,60,90)),
    name_regex_delete text CHECK (octet_length(name_regex_delete) <= 255),
    name_regex_keep text CHECK (octet_length(name_regex_keep) <= 255),
    next_run_at timestamptz,
    last_run_at timestamptz,
    last_run_deleted integer,
    updated_by bigint REFERENCES users(id) ON DELETE SET NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX registry_cleanup_due ON registry_cleanup_policies(next_run_at) WHERE enabled;

CREATE TABLE image_scans (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    repository_id bigint NOT NULL,
    manifest_digest text NOT NULL,
    status text NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending','scanning','done','failed','unsupported')),
    scanner_version text CHECK (octet_length(scanner_version) <= 64),
    error text CHECK (octet_length(error) <= 512),
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 10),
    requested_at timestamptz NOT NULL DEFAULT now(),
    locked_until timestamptz,
    scanned_at timestamptz,
    critical integer NOT NULL DEFAULT 0, high integer NOT NULL DEFAULT 0,
    medium integer NOT NULL DEFAULT 0, low integer NOT NULL DEFAULT 0,
    unknown integer NOT NULL DEFAULT 0,
    UNIQUE (repository_id, manifest_digest),
    FOREIGN KEY (repository_id, manifest_digest)
        REFERENCES registry_manifests(repository_id, digest) ON DELETE CASCADE
);
CREATE INDEX image_scans_due ON image_scans(requested_at) WHERE status IN ('pending','scanning');
CREATE INDEX image_scans_by_age ON image_scans(scanned_at) WHERE status = 'done';

CREATE TABLE image_vulnerabilities (
    scan_id bigint NOT NULL REFERENCES image_scans(id) ON DELETE CASCADE,
    position integer NOT NULL,
    severity text NOT NULL CHECK (severity IN ('CRITICAL','HIGH','MEDIUM','LOW','UNKNOWN')),
    severity_rank smallint NOT NULL CHECK (severity_rank BETWEEN 0 AND 4),
    vulnerability_id text NOT NULL CHECK (octet_length(vulnerability_id) BETWEEN 1 AND 128),
    package_name text NOT NULL CHECK (octet_length(package_name) BETWEEN 1 AND 4096),
    installed_version text CHECK (octet_length(installed_version) <= 1024),
    fixed_version text CHECK (octet_length(fixed_version) <= 1024),
    title text CHECK (octet_length(title) <= 2048),
    primary_url text CHECK (primary_url ~ '^https://' AND octet_length(primary_url) <= 1024),
    target text CHECK (octet_length(target) <= 4096),
    PRIMARY KEY (scan_id, position)
);
CREATE INDEX image_vulnerabilities_by_severity ON image_vulnerabilities(scan_id, severity_rank, position);

-- Trusted cosign public keys: project keys, group keys (inherited by descendant projects)
-- or instance keys (both NULL).
CREATE TABLE trusted_signing_keys (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id bigint REFERENCES projects(id) ON DELETE CASCADE,
    group_id bigint REFERENCES groups(id) ON DELETE CASCADE,
    name text NOT NULL CHECK (length(name) BETWEEN 1 AND 100),
    algorithm text NOT NULL CHECK (algorithm IN ('ecdsa-p256','ed25519')),
    public_key_pem text NOT NULL CHECK (octet_length(public_key_pem) <= 4096),
    fingerprint text NOT NULL CHECK (fingerprint ~ '^[0-9a-f]{64}$'),
    created_by bigint REFERENCES users(id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (project_id IS NULL OR group_id IS NULL)
);
CREATE UNIQUE INDEX trusted_signing_keys_unique
    ON trusted_signing_keys(coalesce(project_id, 0), coalesce(group_id, 0), fingerprint);
CREATE INDEX trusted_signing_keys_by_project ON trusted_signing_keys(project_id, id)
    WHERE project_id IS NOT NULL;
CREATE INDEX trusted_signing_keys_by_group ON trusted_signing_keys(group_id, id)
    WHERE group_id IS NOT NULL;

-- Verification result per signature manifest of a signed manifest.
CREATE TABLE image_signatures (
    repository_id bigint NOT NULL,
    manifest_digest text NOT NULL,
    sig_digest text NOT NULL CHECK (sig_digest ~ '^sha256:[0-9a-f]{64}$'),
    verified boolean NOT NULL,
    -- A verification stops counting the moment its key is removed.
    key_id bigint REFERENCES trusted_signing_keys(id) ON DELETE CASCADE,
    checked_at timestamptz NOT NULL DEFAULT now(),
    CHECK (NOT verified OR key_id IS NOT NULL),
    PRIMARY KEY (repository_id, manifest_digest, sig_digest),
    FOREIGN KEY (repository_id, manifest_digest)
        REFERENCES registry_manifests(repository_id, digest) ON DELETE CASCADE
);

-- RFC 3339 UTC text for API responses.
CREATE FUNCTION registry_time(t timestamptz) RETURNS text LANGUAGE sql IMMUTABLE AS
$$ SELECT to_char(t AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') $$;

GRANT SELECT, INSERT, UPDATE, DELETE ON registry_repositories, registry_blobs,
    registry_blob_links, registry_manifests, registry_manifest_references, registry_tags,
    registry_uploads, registry_cleanup_policies, image_scans, image_vulnerabilities,
    trusted_signing_keys, image_signatures TO bigit_app;
