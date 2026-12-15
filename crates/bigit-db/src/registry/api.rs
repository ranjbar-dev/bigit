//! Queries behind the registry pages of the UI. Lists are keyset-paginated and their
//! badges (platforms, scans, signatures) are loaded in one batched query per page.
use serde_json::Value;
use sqlx::{PgConnection, PgPool, Result};

#[derive(Debug, Clone)]
pub struct Repository {
    pub id: i64,
    pub name: String,
    pub created_at: String,
    pub tags_count: i64,
}

pub async fn repositories(
    pool: &PgPool,
    project: i64,
    after: i64,
    limit: i64,
) -> Result<Vec<Repository>> {
    sqlx::query_as!(
        Repository,
        r#"SELECT r.id,r.name,registry_time(r.created_at) AS "created_at!",
 (SELECT count(*) FROM registry_tags t WHERE t.repository_id=r.id) AS "tags_count!"
 FROM registry_repositories r WHERE r.project_id=$1 AND r.id>$2 ORDER BY r.id LIMIT $3"#,
        project,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

pub async fn repository(pool: &PgPool, project: i64, id: i64) -> Result<Option<Repository>> {
    sqlx::query_as!(
        Repository,
        r#"SELECT r.id,r.name,registry_time(r.created_at) AS "created_at!",
 (SELECT count(*) FROM registry_tags t WHERE t.repository_id=r.id) AS "tags_count!"
 FROM registry_repositories r WHERE r.project_id=$1 AND r.id=$2"#,
        project,
        id
    )
    .fetch_optional(pool)
    .await
}

/// Delete a repository with its tags and manifests (blobs go with the next GC).
pub async fn delete_repository(
    pool: &PgPool,
    project: i64,
    id: i64,
    actor: i64,
    ip: &str,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let Some(row) = sqlx::query!(
        "DELETE FROM registry_repositories WHERE project_id=$1 AND id=$2 RETURNING name",
        project,
        id
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(false);
    };
    audit(
        &mut tx,
        actor,
        ip,
        "registry.repository_delete",
        project,
        serde_json::json!({"repository_id": id, "name": row.name}),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

pub(crate) async fn audit(
    conn: &mut PgConnection,
    actor: i64,
    ip: &str,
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
    .execute(conn)
    .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Tag {
    pub name: String,
    pub digest: String,
    pub media_type: String,
    pub size: i64,
    /// Config plus layers; for an index the sum over its manifests.
    pub total_size: i64,
    pub artifact_type: Option<String>,
    pub subject_digest: Option<String>,
    pub config: Option<Value>,
    pub annotations: Option<Value>,
    pub pushed_at: String,
    pub pushed_by: Option<i64>,
    pub pushed_by_username: Option<String>,
    pub pushed_by_name: Option<String>,
    pub pushed_by_avatar_path: Option<String>,
    pub last_pulled_at: Option<String>,
    pub signatures_checked: bool,
}

pub async fn tags(pool: &PgPool, repository: i64, after: &str, limit: i64) -> Result<Vec<Tag>> {
    sqlx::query_as!(
        Tag,
        r#"SELECT t.name AS "name!",t.manifest_digest AS digest,m.media_type,m.size,
 CASE WHEN m.config_digest IS NULL THEN
   (SELECT coalesce(sum(c.content_size),0)::bigint FROM registry_manifest_references r
    JOIN registry_manifests c ON c.repository_id=r.repository_id AND c.digest=r.digest
    WHERE r.repository_id=m.repository_id AND r.manifest_digest=m.digest AND r.kind='manifest')
 ELSE m.content_size END AS "total_size!",
 m.artifact_type,m.subject_digest,m.config,m.annotations,registry_time(t.pushed_at) AS "pushed_at!",t.pushed_by,
 (SELECT u.username::text FROM users u WHERE u.id=t.pushed_by) AS "pushed_by_username?",
 (SELECT u.name FROM users u WHERE u.id=t.pushed_by) AS "pushed_by_name?",
 (SELECT u.avatar_path FROM users u WHERE u.id=t.pushed_by) AS "pushed_by_avatar_path?",
 registry_time(t.last_pulled_at) AS "last_pulled_at?",(m.signatures_checked_at IS NOT NULL) AS "signatures_checked!"
 FROM registry_tags t JOIN registry_manifests m ON m.repository_id=t.repository_id AND m.digest=t.manifest_digest
 WHERE t.repository_id=$1 AND t.name>$2::text COLLATE "C" ORDER BY t.name COLLATE "C" LIMIT $3"#,
        repository,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

pub async fn tag(pool: &PgPool, repository: i64, name: &str) -> Result<Option<Tag>> {
    sqlx::query_as!(
        Tag,
        r#"SELECT t.name AS "name!",t.manifest_digest AS digest,m.media_type,m.size,
 CASE WHEN m.config_digest IS NULL THEN
   (SELECT coalesce(sum(c.content_size),0)::bigint FROM registry_manifest_references r
    JOIN registry_manifests c ON c.repository_id=r.repository_id AND c.digest=r.digest
    WHERE r.repository_id=m.repository_id AND r.manifest_digest=m.digest AND r.kind='manifest')
 ELSE m.content_size END AS "total_size!",
 m.artifact_type,m.subject_digest,m.config,m.annotations,registry_time(t.pushed_at) AS "pushed_at!",t.pushed_by,
 (SELECT u.username::text FROM users u WHERE u.id=t.pushed_by) AS "pushed_by_username?",
 (SELECT u.name FROM users u WHERE u.id=t.pushed_by) AS "pushed_by_name?",
 (SELECT u.avatar_path FROM users u WHERE u.id=t.pushed_by) AS "pushed_by_avatar_path?",
 registry_time(t.last_pulled_at) AS "last_pulled_at?",(m.signatures_checked_at IS NOT NULL) AS "signatures_checked!"
 FROM registry_tags t JOIN registry_manifests m ON m.repository_id=t.repository_id AND m.digest=t.manifest_digest
 WHERE t.repository_id=$1 AND t.name=$2"#,
        repository,
        name
    )
    .fetch_optional(pool)
    .await
}

/// A manifest's references (layers of an image, manifests of an index).
#[derive(Debug, Clone)]
pub struct Reference {
    pub manifest_digest: String,
    pub kind: String,
    pub digest: String,
    pub media_type: String,
    pub size: i64,
    pub platform: Option<Value>,
    /// For index entries: the child's image config summary.
    pub config: Option<Value>,
}

/// References of several manifests at once (`kind` filters, e.g. `manifest` for the
/// platforms of index tags).
pub async fn references(
    pool: &PgPool,
    repository: i64,
    digests: &[String],
    kind: Option<&str>,
) -> Result<Vec<Reference>> {
    sqlx::query_as!(
        Reference,
        r#"SELECT r.manifest_digest,r.kind,r.digest,r.media_type,r.size,r.platform,
 (SELECT c.config FROM registry_manifests c WHERE c.repository_id=r.repository_id AND c.digest=r.digest AND r.kind='manifest') AS "config?"
 FROM registry_manifest_references r WHERE r.repository_id=$1 AND r.manifest_digest=ANY($2)
 AND ($3::text IS NULL OR r.kind=$3) ORDER BY r.manifest_digest,r.position"#,
        repository,
        digests,
        kind
    )
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone)]
pub struct Scan {
    pub id: i64,
    pub manifest_digest: String,
    pub status: String,
    pub scanner_version: Option<String>,
    pub error: Option<String>,
    pub scanned_at: Option<String>,
    pub critical: i32,
    pub high: i32,
    pub medium: i32,
    pub low: i32,
    pub unknown: i32,
}

pub async fn scans(pool: &PgPool, repository: i64, digests: &[String]) -> Result<Vec<Scan>> {
    sqlx::query_as!(
        Scan,
        r#"SELECT id,manifest_digest,status,scanner_version,error,registry_time(scanned_at) AS "scanned_at?",
 critical,high,medium,low,unknown FROM image_scans WHERE repository_id=$1 AND manifest_digest=ANY($2)"#,
        repository,
        digests
    )
    .fetch_all(pool)
    .await
}

/// Queue scans of image manifests again (on demand).
pub async fn rescan(pool: &PgPool, repository: i64, digests: &[String]) -> Result<u64> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "INSERT INTO image_scans(repository_id,manifest_digest,status)
 SELECT repository_id,digest,'pending' FROM registry_manifests
 WHERE repository_id=$1 AND digest=ANY($2) AND config_digest IS NOT NULL AND NOT supply_chain
   AND config_media_type IN ('application/vnd.oci.image.config.v1+json','application/vnd.docker.container.image.v1+json')
 ON CONFLICT (repository_id,manifest_digest) DO NOTHING",
        repository,
        digests
    )
    .execute(&mut *tx)
    .await?;
    let n = sqlx::query!(
        "UPDATE image_scans SET status='pending',attempts=0,error=NULL,requested_at=now(),locked_until=NULL
 WHERE repository_id=$1 AND manifest_digest=ANY($2) AND status IN ('done','failed')",
        repository,
        digests
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(n)
}

#[derive(Debug, Clone)]
pub struct Vulnerability {
    pub position: i32,
    pub severity: String,
    pub vulnerability_id: String,
    pub package_name: String,
    pub installed_version: Option<String>,
    pub fixed_version: Option<String>,
    pub title: Option<String>,
    pub primary_url: Option<String>,
    pub target: Option<String>,
}

/// Findings of a scan in severity order (positions follow severity), keyset by position.
pub async fn vulnerabilities(
    pool: &PgPool,
    scan: i64,
    severities: &[String],
    after: i32,
    limit: i64,
) -> Result<Vec<Vulnerability>> {
    sqlx::query_as!(
        Vulnerability,
        "SELECT position,severity,vulnerability_id,package_name,installed_version,fixed_version,title,primary_url,target
 FROM image_vulnerabilities WHERE scan_id=$1 AND (cardinality($2::text[])=0 OR severity=ANY($2))
 AND position>$3 ORDER BY position LIMIT $4",
        scan,
        severities,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone)]
pub struct Signature {
    pub manifest_digest: String,
    pub sig_digest: String,
    pub verified: bool,
    pub key_id: Option<i64>,
    pub key_name: Option<String>,
    pub checked_at: String,
}

pub async fn signatures(
    pool: &PgPool,
    repository: i64,
    digests: &[String],
) -> Result<Vec<Signature>> {
    sqlx::query_as!(
        Signature,
        r#"SELECT s.manifest_digest,s.sig_digest,s.verified,s.key_id,
 (SELECT k.name FROM trusted_signing_keys k WHERE k.id=s.key_id) AS "key_name?",
 registry_time(s.checked_at) AS "checked_at!"
 FROM image_signatures s WHERE s.repository_id=$1 AND s.manifest_digest=ANY($2)
 ORDER BY s.manifest_digest,s.verified DESC,s.sig_digest"#,
        repository,
        digests
    )
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub registry_enabled: bool,
    pub require_signed_images: bool,
    pub storage_size: i64,
}

pub async fn settings(pool: &PgPool, project: i64) -> Result<Settings> {
    sqlx::query_as!(
        Settings,
        r#"SELECT p.registry_enabled,p.require_signed_images,
 (SELECT coalesce(sum(b.size),0)::bigint FROM registry_blobs b WHERE b.digest IN
   (SELECT l.digest FROM registry_blob_links l JOIN registry_repositories r ON r.id=l.repository_id
    WHERE r.project_id=p.id)) AS "storage_size!"
 FROM projects p WHERE p.id=$1"#,
        project
    )
    .fetch_one(pool)
    .await
}

pub async fn update_settings(
    pool: &PgPool,
    project: i64,
    enabled: Option<bool>,
    require_signed: Option<bool>,
    actor: i64,
    ip: &str,
) -> Result<Settings> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "UPDATE projects SET registry_enabled=coalesce($2,registry_enabled),
 require_signed_images=coalesce($3,require_signed_images),updated_at=now() WHERE id=$1",
        project,
        enabled,
        require_signed
    )
    .execute(&mut *tx)
    .await?;
    audit(
        &mut tx,
        actor,
        ip,
        "registry.settings",
        project,
        serde_json::json!({"registry_enabled": enabled, "require_signed_images": require_signed}),
    )
    .await?;
    tx.commit().await?;
    settings(pool, project).await
}

#[derive(Debug, Clone)]
pub struct Policy {
    pub enabled: bool,
    pub cadence: String,
    pub keep_n: Option<i32>,
    pub older_than_days: Option<i32>,
    pub name_regex_delete: Option<String>,
    pub name_regex_keep: Option<String>,
    pub next_run_at: Option<String>,
    pub last_run_at: Option<String>,
    pub last_run_deleted: Option<i32>,
}

pub async fn policy(pool: &PgPool, project: i64) -> Result<Option<Policy>> {
    sqlx::query_as!(
        Policy,
        r#"SELECT enabled,cadence,keep_n,older_than_days,name_regex_delete,name_regex_keep,
 registry_time(next_run_at) AS "next_run_at?",registry_time(last_run_at) AS "last_run_at?",last_run_deleted
 FROM registry_cleanup_policies WHERE project_id=$1"#,
        project
    )
    .fetch_optional(pool)
    .await
}

/// The editable part of a policy.
#[derive(Debug, Clone)]
pub struct PolicyInput {
    pub enabled: bool,
    pub cadence: String,
    pub cadence_days: i32,
    pub keep_n: Option<i32>,
    pub older_than_days: Option<i32>,
    pub name_regex_delete: Option<String>,
    pub name_regex_keep: Option<String>,
}

pub async fn save_policy(
    pool: &PgPool,
    project: i64,
    p: &PolicyInput,
    actor: i64,
    ip: &str,
) -> Result<Policy> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "INSERT INTO registry_cleanup_policies AS c(project_id,enabled,cadence,keep_n,older_than_days,
   name_regex_delete,name_regex_keep,next_run_at,updated_by)
 VALUES($1,$2,$3,$4,$5,$6,$7,CASE WHEN $2 THEN now()+make_interval(days=>$8) END,$9)
 ON CONFLICT (project_id) DO UPDATE SET enabled=EXCLUDED.enabled,cadence=EXCLUDED.cadence,
   keep_n=EXCLUDED.keep_n,older_than_days=EXCLUDED.older_than_days,
   name_regex_delete=EXCLUDED.name_regex_delete,name_regex_keep=EXCLUDED.name_regex_keep,
   next_run_at=CASE WHEN NOT EXCLUDED.enabled THEN NULL
     WHEN c.enabled AND c.cadence=EXCLUDED.cadence AND c.next_run_at IS NOT NULL THEN c.next_run_at
     ELSE EXCLUDED.next_run_at END,
   updated_by=EXCLUDED.updated_by,updated_at=now()",
        project,
        p.enabled,
        p.cadence,
        p.keep_n,
        p.older_than_days,
        p.name_regex_delete,
        p.name_regex_keep,
        p.cadence_days,
        actor
    )
    .execute(&mut *tx)
    .await?;
    audit(
        &mut tx,
        actor,
        ip,
        "registry.cleanup_policy",
        project,
        serde_json::json!({"enabled": p.enabled, "cadence": p.cadence, "keep_n": p.keep_n,
            "older_than_days": p.older_than_days, "name_regex": p.name_regex_delete,
            "name_regex_keep": p.name_regex_keep}),
    )
    .await?;
    tx.commit().await?;
    Ok(policy(pool, project).await?.unwrap_or(Policy {
        enabled: p.enabled,
        cadence: p.cadence.clone(),
        keep_n: p.keep_n,
        older_than_days: p.older_than_days,
        name_regex_delete: p.name_regex_delete.clone(),
        name_regex_keep: p.name_regex_keep.clone(),
        next_run_at: None,
        last_run_at: None,
        last_run_deleted: None,
    }))
}

/// A tag as the cleanup policy sees it.
#[derive(Debug, Clone)]
pub struct CleanupTag {
    pub id: i64,
    pub repository_id: i64,
    pub repository: String,
    pub name: String,
    pub pushed_at: i64,
}

/// Every tag of the project's repositories (bounded).
pub async fn cleanup_tags(pool: &PgPool, project: i64, limit: i64) -> Result<Vec<CleanupTag>> {
    sqlx::query_as!(
        CleanupTag,
        r#"SELECT t.id,t.repository_id,r.name AS repository,t.name AS "name!",
 extract(epoch FROM t.pushed_at)::bigint AS "pushed_at!"
 FROM registry_tags t JOIN registry_repositories r ON r.id=t.repository_id
 WHERE r.project_id=$1 ORDER BY t.repository_id,t.id LIMIT $2"#,
        project,
        limit
    )
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------------------
// Trusted signing keys.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyScope {
    Project(i64),
    Group(i64),
    Instance,
}

impl KeyScope {
    fn ids(self) -> (Option<i64>, Option<i64>) {
        match self {
            Self::Project(p) => (Some(p), None),
            Self::Group(g) => (None, Some(g)),
            Self::Instance => (None, None),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SigningKey {
    pub id: i64,
    pub name: String,
    pub algorithm: String,
    pub fingerprint: String,
    pub public_key_pem: String,
    pub project_id: Option<i64>,
    pub group_id: Option<i64>,
    pub created_at: String,
}

pub async fn keys(
    pool: &PgPool,
    scope: KeyScope,
    after: i64,
    limit: i64,
) -> Result<Vec<SigningKey>> {
    let (project, group) = scope.ids();
    sqlx::query_as!(
        SigningKey,
        r#"SELECT id,name,algorithm,fingerprint,public_key_pem,project_id,group_id,registry_time(created_at) AS "created_at!"
 FROM trusted_signing_keys WHERE project_id IS NOT DISTINCT FROM $1 AND group_id IS NOT DISTINCT FROM $2
 AND id>$3 ORDER BY id LIMIT $4"#,
        project,
        group,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

/// A new trusted key.
pub struct NewKey<'a> {
    pub name: &'a str,
    pub algorithm: &'a str,
    pub public_key_pem: &'a str,
    pub fingerprint: &'a str,
}

/// Add a key (`None` when the same key is already trusted at this scope). Manifests in
/// scope whose signatures were made by an unknown key are verified again.
pub async fn add_key(
    pool: &PgPool,
    scope: KeyScope,
    key: NewKey<'_>,
    actor: i64,
    ip: &str,
) -> Result<Option<SigningKey>> {
    let (project, group) = scope.ids();
    let mut tx = pool.begin().await?;
    let Some(row) = sqlx::query_as!(
        SigningKey,
        r#"INSERT INTO trusted_signing_keys(project_id,group_id,name,algorithm,public_key_pem,fingerprint,created_by)
 VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING
 RETURNING id,name,algorithm,fingerprint,public_key_pem,project_id,group_id,registry_time(created_at) AS "created_at!""#,
        project,
        group,
        key.name,
        key.algorithm,
        key.public_key_pem,
        key.fingerprint,
        actor
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    sqlx::query!(
        "WITH RECURSIVE sub AS (
   SELECT namespace_id AS id FROM groups WHERE id=$2
   UNION ALL SELECT n.id FROM namespaces n JOIN sub ON n.parent_id=sub.id)
 UPDATE registry_manifests m SET signatures_checked_at=NULL FROM registry_repositories r, projects p
 WHERE r.id=m.repository_id AND p.id=r.project_id AND m.signatures_checked_at IS NOT NULL
 AND EXISTS (SELECT 1 FROM image_signatures s WHERE s.repository_id=m.repository_id AND s.manifest_digest=m.digest AND NOT s.verified)
 AND (($1::bigint IS NULL AND $2::bigint IS NULL) OR p.id=$1 OR p.namespace_id IN (SELECT id FROM sub))",
        project,
        group
    )
    .execute(&mut *tx)
    .await?;
    let entity = project.or(group);
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,actor_ip,action,entity_type,entity_id,details)
 VALUES($1,$2::text::inet,'registry.signing_key_create',$3,$4,$5)",
        actor,
        ip,
        scope_kind(scope),
        entity,
        serde_json::json!({"id": row.id, "name": row.name, "fingerprint": row.fingerprint})
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(row))
}

fn scope_kind(scope: KeyScope) -> &'static str {
    match scope {
        KeyScope::Project(_) => "project",
        KeyScope::Group(_) => "group",
        KeyScope::Instance => "instance",
    }
}

/// Remove a key. Signatures it verified stop counting at once.
pub async fn delete_key(
    pool: &PgPool,
    scope: KeyScope,
    id: i64,
    actor: i64,
    ip: &str,
) -> Result<bool> {
    let (project, group) = scope.ids();
    let mut tx = pool.begin().await?;
    let Some(row) = sqlx::query!(
        "SELECT id,name,fingerprint FROM trusted_signing_keys WHERE id=$1
 AND project_id IS NOT DISTINCT FROM $2 AND group_id IS NOT DISTINCT FROM $3 FOR UPDATE",
        id,
        project,
        group
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(false);
    };
    sqlx::query!(
        "UPDATE registry_manifests m SET signatures_checked_at=NULL FROM image_signatures s
 WHERE s.key_id=$1 AND m.repository_id=s.repository_id AND m.digest=s.manifest_digest",
        id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!("DELETE FROM image_signatures WHERE key_id=$1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM trusted_signing_keys WHERE id=$1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,actor_ip,action,entity_type,entity_id,details)
 VALUES($1,$2::text::inet,'registry.signing_key_delete',$3,$4,$5)",
        actor,
        ip,
        scope_kind(scope),
        project.or(group),
        serde_json::json!({"id": row.id, "name": row.name, "fingerprint": row.fingerprint})
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// A group with the viewer's level in it and its visibility.
pub async fn group_level(pool: &PgPool, viewer: i64, group: i64) -> Result<Option<(i16, bool)>> {
    Ok(sqlx::query!(
        r#"SELECT effective_level($1,g.namespace_id,NULL) AS "level!",(g.visibility='internal') AS "internal!"
 FROM groups g JOIN users u ON u.id=$1 AND u.state='active'
 WHERE g.id=$2 AND g.deleted_at IS NULL"#,
        viewer,
        group
    )
    .fetch_optional(pool)
    .await?
    .map(|r| (r.level, r.internal)))
}
