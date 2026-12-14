//! Container registry metadata (docs/REGISTRY.md, DATA_MODEL.md "Registry and packages").
//!
//! * this module: project resolution, credentials, repositories, blobs, uploads,
//!   manifests, tags and referrers (the OCI distribution API);
//! * [`api`]: the registry pages of the UI (lists with batched badges, settings, keys);
//! * [`maintenance`]: garbage collection, cleanup policies, scans and signatures.
//!
//! Garbage collection is fenced by timestamps: every push that relies on a blob, link or
//! manifest moves its `last_referenced_at`/`referenced_at` forward in the same
//! transaction, and GC deletes a row only when that timestamp is older than the grace
//! period in the very statement that deletes it. Blob files are created and removed under
//! a per-digest advisory lock ([`lock_digest`]).
use serde_json::Value;
use sqlx::{PgConnection, PgPool, Result};

pub mod api;
pub mod maintenance;

/// The project a repository name resolved to, with the caller's access level.
#[derive(Debug, Clone)]
pub struct Target {
    pub id: i64,
    pub full_path: String,
    pub visibility: String,
    pub archived: bool,
    pub registry_enabled: bool,
    pub require_signed_images: bool,
    /// The user's effective level (0 without a user).
    pub level: i16,
}

/// The longest of `paths` that names a live project, with `user`'s access level.
pub async fn resolve(pool: &PgPool, paths: &[String], user: i64) -> Result<Option<Target>> {
    sqlx::query_as!(
        Target,
        r#"SELECT p.id,p.full_path::text AS "full_path!",p.visibility,(p.archived_at IS NOT NULL) AS "archived!",
 p.registry_enabled,p.require_signed_images,effective_level($2,p.namespace_id,p.id) AS "level!"
 FROM projects p WHERE p.full_path=ANY($1::text[]::citext[]) AND p.deleted_at IS NULL
 ORDER BY length(p.full_path::text) DESC LIMIT 1"#,
        paths,
        user
    )
    .fetch_optional(pool)
    .await
}

/// A live project by id (for the API and background work).
pub async fn project(pool: &PgPool, id: i64) -> Result<Option<Target>> {
    sqlx::query_as!(
        Target,
        r#"SELECT p.id,p.full_path::text AS "full_path!",p.visibility,(p.archived_at IS NOT NULL) AS "archived!",
 p.registry_enabled,p.require_signed_images,0::smallint AS "level!"
 FROM projects p WHERE p.id=$1 AND p.deleted_at IS NULL"#,
        id
    )
    .fetch_optional(pool)
    .await
}

/// Whether `user` may sign in to the registry at all (active, not a bot, enrolled).
pub async fn active_user(pool: &PgPool, user: i64) -> Result<Option<String>> {
    Ok(sqlx::query!(
        "SELECT username::text AS name FROM users WHERE id=$1 AND state='active'",
        user
    )
    .fetch_optional(pool)
    .await?
    .and_then(|r| r.name))
}

/// A deploy, project or job token.
#[derive(Debug, Clone)]
pub struct ProjectCredential {
    pub project_id: i64,
    pub user_id: i64,
    pub kind: String,
    pub scopes: Vec<String>,
    pub job_id: Option<i64>,
}

/// Resolve a project-scoped token by hash (deploy and project tokens belong to bot users;
/// job tokens to the job's user and stay valid only while not revoked).
pub async fn project_credential(pool: &PgPool, hash: &[u8]) -> Result<Option<ProjectCredential>> {
    sqlx::query_as!(
        ProjectCredential,
        "UPDATE repository_tokens t SET last_used_at=now() FROM users u,projects p
 WHERE t.token_hash=$1 AND p.id=t.project_id AND p.deleted_at IS NULL AND t.user_id=u.id
 AND u.state='active' AND t.revoked_at IS NULL AND t.expires_at>now()
 AND ((t.kind IN ('deploy','project') AND u.is_bot AND NOT u.is_admin) OR
      (t.kind='job' AND NOT u.is_bot AND NOT enrollment_due(u.id)))
 RETURNING t.project_id,t.user_id,t.kind,t.scopes,t.job_id",
        hash
    )
    .fetch_optional(pool)
    .await
}

/// Whether a CI job is still running (its pipeline is in progress).
pub async fn job_running(pool: &PgPool, job: i64) -> Result<bool> {
    Ok(sqlx::query!(
        r#"SELECT EXISTS(SELECT 1 FROM ci_jobs WHERE id=$1 AND status='running') AS "running!""#,
        job
    )
    .fetch_one(pool)
    .await?
    .running)
}

// ---------------------------------------------------------------------------------------
// Repositories.

pub async fn repository_id(pool: &PgPool, project: i64, name: &str) -> Result<Option<i64>> {
    Ok(sqlx::query!(
        "SELECT id FROM registry_repositories WHERE project_id=$1 AND name=$2",
        project,
        name
    )
    .fetch_optional(pool)
    .await?
    .map(|r| r.id))
}

/// The repository, created on first push.
pub async fn ensure_repository(pool: &PgPool, project: i64, name: &str) -> Result<i64> {
    if let Some(id) = repository_id(pool, project, name).await? {
        return Ok(id);
    }
    sqlx::query!(
        "INSERT INTO registry_repositories(project_id,name) VALUES($1,$2)
 ON CONFLICT (project_id,name) DO UPDATE SET name=EXCLUDED.name RETURNING id",
        project,
        name
    )
    .fetch_one(pool)
    .await
    .map(|r| r.id)
}

// ---------------------------------------------------------------------------------------
// Blobs and links.

/// Serialize creating and deleting the blob file of `digest` (until the transaction ends).
pub async fn lock_digest(conn: &mut PgConnection, digest: &str) -> Result<()> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('registry-blob:' || $1::text, 0))",
        digest
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// The size of a blob linked to the repository.
pub async fn linked_blob(pool: &PgPool, repository: i64, digest: &str) -> Result<Option<i64>> {
    Ok(sqlx::query!(
        "SELECT b.size FROM registry_blob_links l JOIN registry_blobs b ON b.digest=l.digest
 WHERE l.repository_id=$1 AND l.digest=$2",
        repository,
        digest
    )
    .fetch_optional(pool)
    .await?
    .map(|r| r.size))
}

/// Record a stored blob and link it to the repository (call with [`lock_digest`] held,
/// after the file is in place).
pub async fn store_blob(
    conn: &mut PgConnection,
    repository: i64,
    digest: &str,
    size: i64,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO registry_blobs(digest,size) VALUES($1,$2)
 ON CONFLICT (digest) DO UPDATE SET last_referenced_at=now()",
        digest,
        size
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "INSERT INTO registry_blob_links(repository_id,digest) VALUES($1,$2)
 ON CONFLICT (repository_id,digest) DO UPDATE SET referenced_at=now()",
        repository,
        digest
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// The outcome of a cross-repository mount.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mount {
    /// The source repository has no such blob.
    Missing,
    /// Linking the blob would exceed the target project's registry quota.
    OverQuota,
    Mounted,
}

/// Link a blob of `source` into `target`, a repository of `project` whose registry quota
/// is `quota` bytes (0 = unlimited).
pub async fn mount(
    pool: &PgPool,
    source: i64,
    target: i64,
    project: i64,
    digest: &str,
    quota: i64,
) -> Result<Mount> {
    let mut tx = pool.begin().await?;
    let Some(size) = sqlx::query!(
        "UPDATE registry_blobs b SET last_referenced_at=now() FROM registry_blob_links l
 WHERE l.repository_id=$1 AND l.digest=$2 AND b.digest=l.digest RETURNING b.size",
        source,
        digest
    )
    .fetch_optional(&mut *tx)
    .await?
    .map(|r| r.size) else {
        return Ok(Mount::Missing);
    };
    if !within_quota(&mut tx, project, digest, size, quota).await? {
        return Ok(Mount::OverQuota);
    }
    sqlx::query!(
        "INSERT INTO registry_blob_links(repository_id,digest) VALUES($1,$2)
 ON CONFLICT (repository_id,digest) DO UPDATE SET referenced_at=now()",
        target,
        digest
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Mount::Mounted)
}

/// The outcome of a blob delete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unlink {
    Unknown,
    /// A manifest of the repository still uses the blob.
    InUse,
    Deleted,
}

/// Remove a blob from a repository (the bytes go when GC finds them unreferenced).
pub async fn unlink(pool: &PgPool, repository: i64, digest: &str) -> Result<Unlink> {
    let row = sqlx::query!(
        r#"WITH d AS (DELETE FROM registry_blob_links l WHERE l.repository_id=$1 AND l.digest=$2
   AND NOT EXISTS (SELECT 1 FROM registry_manifest_references r WHERE r.repository_id=$1 AND r.digest=$2)
   AND NOT EXISTS (SELECT 1 FROM registry_manifests m WHERE m.repository_id=$1 AND m.digest=$2)
   RETURNING 1)
 SELECT EXISTS(SELECT 1 FROM d) AS "deleted!",
   EXISTS(SELECT 1 FROM registry_blob_links WHERE repository_id=$1 AND digest=$2) AS "linked!""#,
        repository,
        digest
    )
    .fetch_one(pool)
    .await?;
    Ok(if row.deleted {
        Unlink::Deleted
    } else if row.linked {
        Unlink::InUse
    } else {
        Unlink::Unknown
    })
}

// ---------------------------------------------------------------------------------------
// Upload sessions.

pub async fn create_upload(
    pool: &PgPool,
    id: &str,
    repository: i64,
    user: Option<i64>,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO registry_uploads(id,repository_id,created_by) VALUES($1,$2,$3)",
        id,
        repository,
        user
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Current upload state.
#[derive(Debug, Clone)]
pub struct Upload {
    pub size: i64,
    pub single_chunk_digest: Option<String>,
}

/// An upload session of `repository` started by `user` (sessions are bound to their
/// creator: another user, even one allowed to push to the repository, never sees it).
pub async fn upload(pool: &PgPool, id: &str, repository: i64, user: i64) -> Result<Option<Upload>> {
    sqlx::query_as!(
        Upload,
        "SELECT size,single_chunk_digest FROM registry_uploads WHERE id=$1 AND repository_id=$2 AND created_by=$3",
        id,
        repository,
        user
    )
    .fetch_optional(pool)
    .await
}

/// How long a lease lasts without a heartbeat (seconds). A holder extends it while it
/// works and stops writing well before it would run out.
pub const UPLOAD_LEASE_SECS: i64 = 600;

/// Take the upload for one request, identified by `lease` (only that holder can extend,
/// release or finish it). `None`: unknown, not `user`'s, or another request holds it.
pub async fn lease_upload(
    pool: &PgPool,
    id: &str,
    repository: i64,
    user: i64,
    lease: &str,
) -> Result<Option<Upload>> {
    sqlx::query_as!(
        Upload,
        "UPDATE registry_uploads SET busy_until=now()+make_interval(secs=>$5::bigint),lease_id=$4,updated_at=now()
 WHERE id=$1 AND repository_id=$2 AND created_by=$3 AND (busy_until IS NULL OR busy_until<now())
 RETURNING size,single_chunk_digest",
        id,
        repository,
        user,
        lease,
        UPLOAD_LEASE_SECS
    )
    .fetch_optional(pool)
    .await
}

/// Extend a lease that is still held. False when it ran out or was taken over.
pub async fn extend_lease(pool: &PgPool, id: &str, lease: &str) -> Result<bool> {
    Ok(sqlx::query!(
        "UPDATE registry_uploads SET busy_until=now()+make_interval(secs=>$3::bigint),updated_at=now()
 WHERE id=$1 AND lease_id=$2 AND busy_until>now()",
        id,
        lease,
        UPLOAD_LEASE_SECS
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// Record the new size and release the lease. False (nothing recorded) when the lease is
/// no longer this holder's.
pub async fn release_upload(
    pool: &PgPool,
    id: &str,
    lease: &str,
    size: i64,
    single_chunk_digest: Option<&str>,
) -> Result<bool> {
    Ok(sqlx::query!(
        "UPDATE registry_uploads SET size=$3,single_chunk_digest=$4,busy_until=NULL,lease_id=NULL,updated_at=now()
 WHERE id=$1 AND lease_id=$2",
        id,
        lease,
        size,
        single_chunk_digest
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub async fn delete_upload(pool: &PgPool, id: &str, repository: i64, user: i64) -> Result<bool> {
    Ok(sqlx::query!(
        "DELETE FROM registry_uploads WHERE id=$1 AND repository_id=$2 AND created_by=$3",
        id,
        repository,
        user
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// Finish an upload inside the transaction that stores the blob. False when the lease is
/// no longer this holder's (nothing may be stored then).
pub async fn finish_upload(conn: &mut PgConnection, id: &str, lease: &str) -> Result<bool> {
    Ok(sqlx::query!(
        "DELETE FROM registry_uploads WHERE id=$1 AND lease_id=$2",
        id,
        lease
    )
    .execute(conn)
    .await?
    .rows_affected()
        == 1)
}

/// Serialize quota checks of one project (until the transaction ends) and tell whether
/// linking `digest` (`size` bytes) to a repository of the project stays within `quota`
/// bytes (0 = unlimited). Usage is what the registry settings report: the distinct blobs
/// linked to the project's repositories. A blob the project already links costs nothing.
pub async fn within_quota(
    conn: &mut PgConnection,
    project: i64,
    digest: &str,
    size: i64,
    quota: i64,
) -> Result<bool> {
    if quota <= 0 {
        return Ok(true);
    }
    // Locked in its own statement: the usage below is read with a snapshot taken after
    // every earlier holder committed (READ COMMITTED takes one per statement).
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('registry-quota:' || $1::bigint::text, 0))",
        project
    )
    .execute(&mut *conn)
    .await?;
    let row = sqlx::query!(
        r#"SELECT EXISTS(SELECT 1 FROM registry_blob_links l JOIN registry_repositories r ON r.id=l.repository_id
   WHERE r.project_id=$1 AND l.digest=$2) AS "linked!",
 (SELECT coalesce(sum(b.size),0)::bigint FROM registry_blobs b WHERE b.digest IN
   (SELECT l.digest FROM registry_blob_links l JOIN registry_repositories r ON r.id=l.repository_id
    WHERE r.project_id=$1)) AS "used!""#,
        project,
        digest
    )
    .fetch_one(conn)
    .await?;
    Ok(row.linked || row.used.saturating_add(size) <= quota)
}

// ---------------------------------------------------------------------------------------
// Manifests and tags.

/// What a manifest references.
#[derive(Debug, Clone)]
pub struct Reference {
    /// `config`, `layer` or `manifest`
    pub kind: &'static str,
    pub digest: String,
    pub media_type: String,
    pub size: i64,
    pub platform: Option<Value>,
}

/// A manifest to record.
#[derive(Debug, Clone)]
pub struct NewManifest {
    pub repository_id: i64,
    pub project_id: i64,
    pub digest: String,
    pub media_type: String,
    pub size: i64,
    pub content_size: i64,
    pub config_digest: Option<String>,
    pub config_media_type: Option<String>,
    pub subject_digest: Option<String>,
    pub artifact_type: Option<String>,
    pub annotations: Option<Value>,
    pub config: Option<Value>,
    pub supply_chain: bool,
    pub pushed_by: Option<i64>,
    pub references: Vec<Reference>,
    pub tag: Option<String>,
    /// Manifests whose signatures must be verified again (a signature was pushed).
    pub resign: Option<String>,
    /// `pending` (image), `unsupported` (other artifacts) or none (indexes, signatures).
    pub scan: Option<&'static str>,
}

/// Why a manifest cannot be recorded.
#[derive(Debug)]
pub enum PushError {
    /// A config or layer blob is not linked to the repository.
    MissingBlob,
    /// An index lists a manifest that is not in the repository.
    MissingManifest,
    /// A descriptor's size differs from the stored content it names (or one digest is
    /// listed with two sizes). Clients trust descriptor sizes when they pull.
    SizeMismatch,
    Db(sqlx::Error),
}

/// The declared size of each distinct digest, refusing one digest with two sizes.
fn declared_sizes<'a>(
    refs: impl Iterator<Item = &'a Reference>,
) -> std::result::Result<std::collections::BTreeMap<String, i64>, PushError> {
    let mut out = std::collections::BTreeMap::new();
    for r in refs {
        if *out.entry(r.digest.clone()).or_insert(r.size) != r.size {
            return Err(PushError::SizeMismatch);
        }
    }
    Ok(out)
}

impl From<sqlx::Error> for PushError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

/// Record a manifest (its bytes are already stored as a blob under [`lock_digest`]) in
/// the caller's transaction: fences referenced blobs, links and manifests, inserts the
/// manifest and its references, moves the tag, queues scans and signature checks.
pub async fn record_manifest(
    conn: &mut PgConnection,
    m: &NewManifest,
) -> std::result::Result<bool, PushError> {
    let blobs = declared_sizes(m.references.iter().filter(|r| r.kind != "manifest"))?;
    if !blobs.is_empty() {
        let digests: Vec<String> = blobs.keys().cloned().collect();
        let touched = sqlx::query!(
            "WITH l AS (UPDATE registry_blob_links SET referenced_at=now()
   WHERE repository_id=$1 AND digest=ANY($2) RETURNING digest)
 UPDATE registry_blobs b SET last_referenced_at=now() FROM l WHERE b.digest=l.digest
 RETURNING b.digest,b.size",
            m.repository_id,
            &digests
        )
        .fetch_all(&mut *conn)
        .await?;
        if touched.len() != blobs.len() {
            return Err(PushError::MissingBlob);
        }
        if touched
            .iter()
            .any(|t| blobs.get(&t.digest) != Some(&t.size))
        {
            return Err(PushError::SizeMismatch);
        }
    }
    let children = declared_sizes(m.references.iter().filter(|r| r.kind == "manifest"))?;
    if !children.is_empty() {
        let digests: Vec<String> = children.keys().cloned().collect();
        let touched = sqlx::query!(
            "UPDATE registry_manifests SET referenced_at=now() WHERE repository_id=$1 AND digest=ANY($2)
 RETURNING digest,size",
            m.repository_id,
            &digests
        )
        .fetch_all(&mut *conn)
        .await?;
        if touched.len() != children.len() {
            return Err(PushError::MissingManifest);
        }
        if touched
            .iter()
            .any(|t| children.get(&t.digest) != Some(&t.size))
        {
            return Err(PushError::SizeMismatch);
        }
    }
    let inserted = sqlx::query!(
        r#"INSERT INTO registry_manifests(repository_id,digest,media_type,size,content_size,config_digest,
   config_media_type,subject_digest,artifact_type,annotations,config,supply_chain,pushed_by,
   signatures_checked_at)
 VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,CASE WHEN $12 THEN now() END)
 ON CONFLICT (repository_id,digest) DO UPDATE SET referenced_at=now()
 RETURNING (xmax=0) AS "inserted!""#,
        m.repository_id,
        m.digest,
        m.media_type,
        m.size,
        m.content_size,
        m.config_digest,
        m.config_media_type,
        m.subject_digest,
        m.artifact_type,
        m.annotations,
        m.config,
        m.supply_chain,
        m.pushed_by
    )
    .fetch_one(&mut *conn)
    .await?
    .inserted;
    if inserted && !m.references.is_empty() {
        let positions: Vec<i32> = (0..m.references.len() as i32).collect();
        let kinds: Vec<String> = m.references.iter().map(|r| r.kind.to_owned()).collect();
        let digests: Vec<String> = m.references.iter().map(|r| r.digest.clone()).collect();
        let types: Vec<String> = m.references.iter().map(|r| r.media_type.clone()).collect();
        let sizes: Vec<i64> = m.references.iter().map(|r| r.size).collect();
        let platforms: Vec<Value> = m
            .references
            .iter()
            .map(|r| r.platform.clone().unwrap_or(Value::Null))
            .collect();
        sqlx::query!(
            "INSERT INTO registry_manifest_references(repository_id,manifest_digest,position,kind,digest,media_type,size,platform)
 SELECT $1,$2,p,k,d,t,s,NULLIF(pl,'null'::jsonb) FROM UNNEST($3::int[],$4::text[],$5::text[],$6::text[],$7::bigint[],$8::jsonb[]) AS x(p,k,d,t,s,pl)",
            m.repository_id,
            m.digest,
            &positions,
            &kinds,
            &digests,
            &types,
            &sizes,
            &platforms
        )
        .execute(&mut *conn)
        .await?;
    }
    if let Some(tag) = &m.tag {
        sqlx::query!(
            "INSERT INTO registry_tags(repository_id,name,manifest_digest,pushed_by) VALUES($1,$2,$3,$4)
 ON CONFLICT (repository_id,name) DO UPDATE SET manifest_digest=EXCLUDED.manifest_digest,
   pushed_by=EXCLUDED.pushed_by,pushed_at=now()",
            m.repository_id,
            tag,
            m.digest,
            m.pushed_by
        )
        .execute(&mut *conn)
        .await?;
    }
    if let Some(subject) = &m.resign {
        sqlx::query!(
            "UPDATE registry_manifests SET signatures_checked_at=NULL WHERE repository_id=$1 AND digest=$2",
            m.repository_id,
            subject
        )
        .execute(&mut *conn)
        .await?;
    }
    if let Some(status) = m.scan {
        sqlx::query!(
            "INSERT INTO image_scans(repository_id,manifest_digest,status) VALUES($1,$2,$3)
 ON CONFLICT (repository_id,manifest_digest) DO NOTHING",
            m.repository_id,
            m.digest,
            status
        )
        .execute(&mut *conn)
        .await?;
    }
    if m.tag.is_some() || inserted {
        sqlx::query!(
            "INSERT INTO events(actor_id,project_id,action,target_type,target_id,data)
 VALUES($1,$2,'pushed','registry_repository',$3,$4)",
            m.pushed_by,
            m.project_id,
            m.repository_id,
            serde_json::json!({"tag": m.tag, "digest": m.digest, "media_type": m.media_type})
        )
        .execute(conn)
        .await?;
    }
    Ok(inserted)
}

/// A stored manifest.
#[derive(Debug, Clone)]
pub struct Manifest {
    pub digest: String,
    pub media_type: String,
    pub size: i64,
    pub supply_chain: bool,
    pub signatures_checked: bool,
}

pub async fn manifest_by_digest(
    pool: &PgPool,
    repository: i64,
    digest: &str,
) -> Result<Option<Manifest>> {
    sqlx::query_as!(
        Manifest,
        r#"SELECT digest,media_type,size,supply_chain,(signatures_checked_at IS NOT NULL) AS "signatures_checked!"
 FROM registry_manifests WHERE repository_id=$1 AND digest=$2"#,
        repository,
        digest
    )
    .fetch_optional(pool)
    .await
}

pub async fn manifest_by_tag(
    pool: &PgPool,
    repository: i64,
    tag: &str,
) -> Result<Option<Manifest>> {
    sqlx::query_as!(
        Manifest,
        r#"SELECT m.digest,m.media_type,m.size,m.supply_chain,(m.signatures_checked_at IS NOT NULL) AS "signatures_checked!"
 FROM registry_tags t JOIN registry_manifests m ON m.repository_id=t.repository_id AND m.digest=t.manifest_digest
 WHERE t.repository_id=$1 AND t.name=$2"#,
        repository,
        tag
    )
    .fetch_optional(pool)
    .await
}

/// Remember the pull time of a tag (at most once a minute per tag).
pub async fn pulled(pool: &PgPool, repository: i64, tag: &str) -> Result<()> {
    sqlx::query!(
        "UPDATE registry_tags SET last_pulled_at=now() WHERE repository_id=$1 AND name=$2
 AND (last_pulled_at IS NULL OR last_pulled_at<now()-interval '1 minute')",
        repository,
        tag
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Whether the manifest may be pulled under `require_signed_images`: it carries a
/// verified signature, or an index of the repository that lists it does.
#[derive(Debug, Clone, Copy)]
pub struct SignatureState {
    pub verified: bool,
    pub parent_verified: bool,
}

pub async fn signature_state(
    pool: &PgPool,
    repository: i64,
    digest: &str,
) -> Result<SignatureState> {
    let row = sqlx::query!(
        r#"SELECT EXISTS(SELECT 1 FROM image_signatures s WHERE s.repository_id=$1 AND s.manifest_digest=$2 AND s.verified) AS "verified!",
 EXISTS(SELECT 1 FROM registry_manifest_references r JOIN image_signatures s
   ON s.repository_id=r.repository_id AND s.manifest_digest=r.manifest_digest AND s.verified
   WHERE r.repository_id=$1 AND r.digest=$2 AND r.kind='manifest') AS "parent_verified!""#,
        repository,
        digest
    )
    .fetch_one(pool)
    .await?;
    Ok(SignatureState {
        verified: row.verified,
        parent_verified: row.parent_verified,
    })
}

/// Audit a registry event (deletes, denied pulls) in its own transaction.
pub async fn audit(
    pool: &PgPool,
    actor: Option<i64>,
    ip: Option<&str>,
    action: &str,
    project: i64,
    details: Value,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,actor_ip,action,entity_type,entity_id,details)
 VALUES($1,$2::text::inet,$3,'project',$4,$5)",
        actor,
        ip,
        action,
        project,
        details
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Delete a manifest by digest (its tags, references, scans and signatures go with it).
pub async fn delete_manifest(
    pool: &PgPool,
    repository: i64,
    project: i64,
    digest: &str,
    actor: Option<i64>,
    ip: Option<&str>,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let deleted = sqlx::query!(
        "DELETE FROM registry_manifests WHERE repository_id=$1 AND digest=$2",
        repository,
        digest
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if deleted {
        delete_events(
            &mut tx,
            actor,
            ip,
            project,
            repository,
            "registry.manifest_delete",
            serde_json::json!({"repository_id":repository,"digest":digest}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(deleted)
}

/// Delete a tag (the manifest stays until GC finds it unreachable).
pub async fn delete_tag(
    pool: &PgPool,
    repository: i64,
    project: i64,
    tag: &str,
    actor: Option<i64>,
    ip: Option<&str>,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let row = sqlx::query!(
        "DELETE FROM registry_tags WHERE repository_id=$1 AND name=$2 RETURNING manifest_digest",
        repository,
        tag
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(r) = &row {
        // The manifest was referenced until now: GC keeps it for the grace period.
        sqlx::query!(
            "UPDATE registry_manifests SET referenced_at=now() WHERE repository_id=$1 AND digest=$2",
            repository,
            r.manifest_digest
        )
        .execute(&mut *tx)
        .await?;
        delete_events(
            &mut tx,
            actor,
            ip,
            project,
            repository,
            "registry.tag_delete",
            serde_json::json!({"repository_id":repository,"tag":tag,"digest":r.manifest_digest}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(row.is_some())
}

async fn delete_events(
    conn: &mut PgConnection,
    actor: Option<i64>,
    ip: Option<&str>,
    project: i64,
    repository: i64,
    action: &str,
    details: Value,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,actor_ip,action,entity_type,entity_id,details)
 VALUES($1,$2::text::inet,$3,'project',$4,$5)",
        actor,
        ip,
        action,
        project,
        details
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "INSERT INTO events(actor_id,project_id,action,target_type,target_id,data)
 VALUES($1,$2,'deleted','registry_repository',$3,$4)",
        actor,
        project,
        repository,
        details
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Tag names after `last` in byte order.
pub async fn tag_names(
    pool: &PgPool,
    repository: i64,
    last: &str,
    limit: i64,
) -> Result<Vec<String>> {
    Ok(sqlx::query!(
        r#"SELECT name AS "name!" FROM registry_tags WHERE repository_id=$1 AND name>$2::text COLLATE "C"
 ORDER BY name COLLATE "C" LIMIT $3"#,
        repository,
        last,
        limit
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| r.name)
    .collect())
}

/// A referrer of a subject.
#[derive(Debug, Clone)]
pub struct Referrer {
    pub digest: String,
    pub media_type: String,
    pub size: i64,
    pub artifact_type: Option<String>,
    pub annotations: Option<Value>,
}

pub async fn referrers(
    pool: &PgPool,
    repository: i64,
    subject: &str,
    artifact_type: Option<&str>,
    limit: i64,
) -> Result<Vec<Referrer>> {
    sqlx::query_as!(
        Referrer,
        "SELECT digest,media_type,size,artifact_type,annotations FROM registry_manifests
 WHERE repository_id=$1 AND subject_digest=$2 AND ($3::text IS NULL OR artifact_type=$3)
 ORDER BY created_at,digest LIMIT $4",
        repository,
        subject,
        artifact_type,
        limit
    )
    .fetch_all(pool)
    .await
}
