//! Queries behind the package pages of the UI: keyset-paginated lists with the creator,
//! pipeline and file totals of each row loaded in the same query, details, deletes and
//! the project's package setting. Deletes are audited in their own transaction; the
//! stored objects are removed later by the cleanup task (the file rows' delete trigger
//! queues them).
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Result};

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

/// A package version row of the list.
#[derive(Debug, Clone)]
pub struct Package {
    pub id: i64,
    pub project_id: i64,
    pub package_type: String,
    pub name: String,
    pub normalized_name: String,
    pub version: String,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
    pub creator_id: Option<i64>,
    pub creator_username: Option<String>,
    pub creator_name: Option<String>,
    pub creator_avatar_path: Option<String>,
    pub pipeline_id: Option<i64>,
    pub pipeline_iid: Option<i64>,
    pub pipeline_status: Option<String>,
    pub pipeline_ref: Option<String>,
    pub pipeline_sha: Option<String>,
    pub files_count: i64,
    pub size: i64,
}

/// List filters.
#[derive(Debug, Clone, Default)]
pub struct Filter<'a> {
    pub kind: Option<&'a str>,
    /// Case-insensitive substring of the name.
    pub name: Option<&'a str>,
    /// `None`: everything but hidden versions.
    pub status: Option<&'a str>,
}

/// Package versions of a project, newest first, with ids below `before`.
pub async fn list(
    pool: &PgPool,
    project: i64,
    filter: &Filter<'_>,
    before: i64,
    limit: i64,
) -> Result<Vec<Package>> {
    sqlx::query_as!(
        Package,
        r#"SELECT k.id,k.project_id,k.package_type,k.name,k.normalized_name,k.version,k.status,
 registry_time(k.created_at) AS "created_at!",registry_time(k.updated_at) AS "updated_at!",
 k.creator_id,
 (SELECT u.username::text FROM users u WHERE u.id=k.creator_id) AS "creator_username?",
 (SELECT u.name FROM users u WHERE u.id=k.creator_id) AS "creator_name?",
 (SELECT u.avatar_path FROM users u WHERE u.id=k.creator_id) AS "creator_avatar_path?",
 k.pipeline_id,
 (SELECT c.iid FROM ci_pipelines c WHERE c.id=k.pipeline_id) AS "pipeline_iid?",
 (SELECT c.status FROM ci_pipelines c WHERE c.id=k.pipeline_id) AS "pipeline_status?",
 (SELECT c.ref FROM ci_pipelines c WHERE c.id=k.pipeline_id) AS "pipeline_ref?",
 (SELECT c.sha FROM ci_pipelines c WHERE c.id=k.pipeline_id) AS "pipeline_sha?",
 (SELECT count(*) FROM package_files f WHERE f.package_id=k.id) AS "files_count!",
 (SELECT coalesce(sum(f.size),0)::bigint FROM package_files f WHERE f.package_id=k.id) AS "size!"
 FROM packages k WHERE k.project_id=$1 AND k.id<$2
 AND ($3::text IS NULL OR k.package_type=$3)
 AND ($4::text IS NULL OR strpos(lower(k.name),lower($4))>0)
 AND (CASE WHEN $5::text IS NULL THEN k.status<>'hidden' ELSE k.status=$5 END)
 ORDER BY k.id DESC LIMIT $6"#,
        project,
        before,
        filter.kind,
        filter.name,
        filter.status,
        limit
    )
    .fetch_all(pool)
    .await
}

/// One package version of a project.
pub async fn get(pool: &PgPool, project: i64, id: i64) -> Result<Option<Package>> {
    sqlx::query_as!(
        Package,
        r#"SELECT k.id,k.project_id,k.package_type,k.name,k.normalized_name,k.version,k.status,
 registry_time(k.created_at) AS "created_at!",registry_time(k.updated_at) AS "updated_at!",
 k.creator_id,
 (SELECT u.username::text FROM users u WHERE u.id=k.creator_id) AS "creator_username?",
 (SELECT u.name FROM users u WHERE u.id=k.creator_id) AS "creator_name?",
 (SELECT u.avatar_path FROM users u WHERE u.id=k.creator_id) AS "creator_avatar_path?",
 k.pipeline_id,
 (SELECT c.iid FROM ci_pipelines c WHERE c.id=k.pipeline_id) AS "pipeline_iid?",
 (SELECT c.status FROM ci_pipelines c WHERE c.id=k.pipeline_id) AS "pipeline_status?",
 (SELECT c.ref FROM ci_pipelines c WHERE c.id=k.pipeline_id) AS "pipeline_ref?",
 (SELECT c.sha FROM ci_pipelines c WHERE c.id=k.pipeline_id) AS "pipeline_sha?",
 (SELECT count(*) FROM package_files f WHERE f.package_id=k.id) AS "files_count!",
 (SELECT coalesce(sum(f.size),0)::bigint FROM package_files f WHERE f.package_id=k.id) AS "size!"
 FROM packages k WHERE k.project_id=$1 AND k.id=$2"#,
        project,
        id
    )
    .fetch_optional(pool)
    .await
}

/// The metadata and README of a package version.
pub async fn details(pool: &PgPool, id: i64) -> Result<Option<(Value, Option<String>)>> {
    Ok(
        sqlx::query!("SELECT metadata,readme FROM packages WHERE id=$1", id)
            .fetch_optional(pool)
            .await?
            .map(|r| (r.metadata, r.readme)),
    )
}

/// A stored file of a package.
#[derive(Debug, Clone)]
pub struct File {
    pub id: i64,
    pub package_id: i64,
    pub file_name: String,
    pub size: i64,
    pub sha256: String,
    pub sha1: Option<String>,
    pub sha512: Option<String>,
    pub created_at: String,
}

/// The files of a package version (at most `limit`, by id).
pub async fn files(pool: &PgPool, package: i64, limit: i64) -> Result<Vec<File>> {
    sqlx::query_as!(
        File,
        r#"SELECT id,package_id,file_name,size,sha256,sha1,sha512,registry_time(created_at) AS "created_at!"
 FROM package_files WHERE package_id=$1 ORDER BY id LIMIT $2"#,
        package,
        limit
    )
    .fetch_all(pool)
    .await
}

/// One file of a package version.
pub async fn file(pool: &PgPool, package: i64, id: i64) -> Result<Option<File>> {
    sqlx::query_as!(
        File,
        r#"SELECT id,package_id,file_name,size,sha256,sha1,sha512,registry_time(created_at) AS "created_at!"
 FROM package_files WHERE package_id=$1 AND id=$2"#,
        package,
        id
    )
    .fetch_optional(pool)
    .await
}

/// Another version of the same package.
#[derive(Debug, Clone)]
pub struct Version {
    pub id: i64,
    pub version: String,
    pub status: String,
    pub created_at: String,
}

/// The newest versions of a package (at most `limit`).
pub async fn versions(
    pool: &PgPool,
    project: i64,
    kind: &str,
    normalized: &str,
    limit: i64,
) -> Result<Vec<Version>> {
    sqlx::query_as!(
        Version,
        r#"SELECT id,version,status,registry_time(created_at) AS "created_at!" FROM packages
 WHERE project_id=$1 AND package_type=$2 AND normalized_name=$3 ORDER BY id DESC LIMIT $4"#,
        project,
        kind,
        normalized,
        limit
    )
    .fetch_all(pool)
    .await
}

/// The dist-tags pointing at a package version.
pub async fn tags(pool: &PgPool, package: i64) -> Result<Vec<String>> {
    Ok(sqlx::query!(
        "SELECT tag FROM package_tags WHERE package_id=$1 ORDER BY tag",
        package
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| r.tag)
    .collect())
}

/// Delete package versions by id (with their files and tags), audited as `action`.
/// Returns how many were deleted.
pub async fn delete(
    pool: &PgPool,
    project: i64,
    ids: &[i64],
    actor: i64,
    ip: &str,
    action: &str,
) -> Result<u64> {
    let mut tx = pool.begin().await?;
    let rows = sqlx::query!(
        "DELETE FROM packages WHERE project_id=$1 AND id=ANY($2) RETURNING id,package_type,name,version",
        project,
        ids
    )
    .fetch_all(&mut *tx)
    .await?;
    for r in &rows {
        audit(
            &mut tx,
            actor,
            ip,
            action,
            project,
            json!({"package_id": r.id, "package_type": r.package_type, "name": r.name, "version": r.version}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(rows.len() as u64)
}

/// Versions of a package by version string (npm unpublish).
pub async fn ids_of(
    pool: &PgPool,
    project: i64,
    kind: &str,
    normalized: &str,
    versions: Option<&[String]>,
) -> Result<Vec<i64>> {
    Ok(sqlx::query!(
        "SELECT id FROM packages WHERE project_id=$1 AND package_type=$2 AND normalized_name=$3
 AND ($4::text[] IS NULL OR version=ANY($4)) ORDER BY id",
        project,
        kind,
        normalized,
        versions
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| r.id)
    .collect())
}

/// Delete one file of a package version, audited.
pub async fn delete_file(
    pool: &PgPool,
    project: i64,
    package: i64,
    file: i64,
    actor: i64,
    ip: &str,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let Some(row) = sqlx::query!(
        "DELETE FROM package_files f USING packages k WHERE f.id=$3 AND f.package_id=$2 AND k.id=f.package_id
 AND k.project_id=$1 RETURNING f.file_name,k.name,k.version,k.package_type",
        project,
        package,
        file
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
        "package.file_delete",
        project,
        json!({"package_id": package, "package_file_id": file, "file_name": row.file_name,
               "package_type": row.package_type, "name": row.name, "version": row.version}),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// Set (or clear) the `deprecated` message of npm versions; returns how many changed.
pub async fn deprecate(
    pool: &PgPool,
    project: i64,
    normalized: &str,
    changes: &[(String, Option<String>)],
    actor: i64,
    ip: &str,
) -> Result<u64> {
    let mut tx = pool.begin().await?;
    let mut changed = 0;
    for (version, message) in changes {
        let row = sqlx::query!(
            r#"UPDATE packages SET metadata=CASE WHEN $4::text IS NULL THEN metadata-'deprecated'
 ELSE jsonb_set(metadata,'{deprecated}',to_jsonb($4::text)) END,updated_at=now()
 WHERE project_id=$1 AND package_type='npm' AND normalized_name=$2 AND version=$3
 AND (metadata->>'deprecated') IS DISTINCT FROM $4 RETURNING id"#,
            project,
            normalized,
            version,
            message.as_deref()
        )
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(r) = row {
            changed += 1;
            audit(
                &mut tx,
                actor,
                ip,
                "package.deprecate",
                project,
                json!({"package_id": r.id, "version": version, "deprecated": message}),
            )
            .await?;
        }
    }
    tx.commit().await?;
    Ok(changed)
}

/// Remove a dist-tag; returns whether it existed.
pub async fn delete_tag(pool: &PgPool, project: i64, normalized: &str, tag: &str) -> Result<bool> {
    Ok(sqlx::query!(
        "DELETE FROM package_tags WHERE project_id=$1 AND package_type='npm' AND normalized_name=$2 AND tag=$3",
        project,
        normalized,
        tag
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// The project's `packages_enabled` setting.
pub async fn enabled(pool: &PgPool, project: i64) -> Result<bool> {
    Ok(
        sqlx::query!("SELECT packages_enabled FROM projects WHERE id=$1", project)
            .fetch_one(pool)
            .await?
            .packages_enabled,
    )
}

/// Turn the package registry of a project on or off, audited when it changes.
pub async fn set_enabled(
    pool: &PgPool,
    project: i64,
    on: bool,
    actor: i64,
    ip: &str,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    let changed = sqlx::query!(
        "UPDATE projects SET packages_enabled=$2,updated_at=now() WHERE id=$1 AND packages_enabled<>$2",
        project,
        on
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if changed {
        audit(
            &mut tx,
            actor,
            ip,
            "project.packages_settings",
            project,
            json!({"packages_enabled": on}),
        )
        .await?;
    }
    tx.commit().await
}

/// Stored bytes and files of a project.
pub async fn usage(pool: &PgPool, project: i64) -> Result<(i64, i64)> {
    sqlx::query!(
        r#"SELECT coalesce((SELECT bytes FROM package_usage WHERE project_id=$1),0) AS "bytes!",
 coalesce((SELECT files FROM package_usage WHERE project_id=$1),0) AS "files!""#,
        project
    )
    .fetch_one(pool)
    .await
    .map(|r| (r.bytes, r.files))
}
