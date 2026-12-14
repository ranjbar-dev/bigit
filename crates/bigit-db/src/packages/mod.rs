//! Package registry metadata (docs/REGISTRY.md §2, DATA_MODEL.md "Registry and packages").
//!
//! * this module: project and group resolution with the caller's access level, recording
//!   published files, and the lookups behind the npm, cargo and generic protocols;
//! * [`api`]: the package pages of the UI (lists, details, deletes, settings);
//! * [`cleanup`]: removing stored files nothing references any more.
//!
//! Stored files are content-addressed per project and package type. A file object is
//! created (moved into place) and deleted only while holding the transaction advisory
//! lock of its `(project, type, sha256)` ([`lock_content`]), and the rows that reference
//! it are inserted under the same lock, so a cleanup can never delete an object a
//! concurrent publish is about to reference.
use serde_json::Value;
use sqlx::{PgConnection, PgPool, Result};

pub mod api;
pub mod cleanup;

/// A project as a package endpoint sees it, with the principal's level.
#[derive(Debug, Clone)]
pub struct Target {
    pub id: i64,
    pub full_path: String,
    pub namespace_id: i64,
    /// The top-level namespace (group or user) above the project.
    pub root_namespace_id: i64,
    pub root_path: String,
    pub visibility: String,
    pub archived: bool,
    pub packages_enabled: bool,
    /// The user's effective level (0 without membership).
    pub level: i16,
}

/// A live project by id, with `user`'s access level.
pub async fn target(pool: &PgPool, project: i64, user: i64) -> Result<Option<Target>> {
    sqlx::query_as!(
        Target,
        r#"SELECT p.id,p.full_path::text AS "full_path!",p.namespace_id,
 (SELECT n.id FROM namespaces n WHERE n.id=ANY(namespace_ancestors(p.namespace_id)) AND n.parent_id IS NULL) AS "root_namespace_id!",
 (SELECT n.path::text FROM namespaces n WHERE n.id=ANY(namespace_ancestors(p.namespace_id)) AND n.parent_id IS NULL) AS "root_path!",
 p.visibility,(p.archived_at IS NOT NULL) AS "archived!",p.packages_enabled,
 effective_level($2,p.namespace_id,p.id) AS "level!"
 FROM projects p WHERE p.id=$1 AND p.deleted_at IS NULL"#,
        project,
        user
    )
    .fetch_optional(pool)
    .await
}

/// A live project by full path (case-insensitive).
pub async fn target_by_path(pool: &PgPool, path: &str, user: i64) -> Result<Option<Target>> {
    let Some(id) = sqlx::query!(
        "SELECT id FROM projects WHERE full_path=$1::text::citext AND deleted_at IS NULL",
        path
    )
    .fetch_optional(pool)
    .await?
    .map(|r| r.id) else {
        return Ok(None);
    };
    target(pool, id, user).await
}

/// A namespace that can hold a package index or scope.
#[derive(Debug, Clone)]
pub struct Namespace {
    pub id: i64,
    pub full_path: String,
    /// The group (`None` for a user namespace).
    pub group_id: Option<i64>,
    /// `internal` groups are visible to every signed-in user.
    pub visibility: String,
    /// The user's effective level on the group.
    pub level: i16,
}

/// A live group (by full path) or, with `user_namespaces`, a top-level user namespace.
pub async fn namespace(
    pool: &PgPool,
    path: &str,
    user: i64,
    user_namespaces: bool,
) -> Result<Option<Namespace>> {
    sqlx::query_as!(
        Namespace,
        r#"SELECT n.id,n.full_path::text AS "full_path!",
 (SELECT g.id FROM groups g WHERE g.namespace_id=n.id AND g.deleted_at IS NULL) AS "group_id?",
 coalesce((SELECT g.visibility FROM groups g WHERE g.namespace_id=n.id),'private') AS "visibility!",
 CASE WHEN n.kind='user' THEN (CASE WHEN n.owner_user_id=$2 THEN 50 ELSE 0 END)::smallint
      ELSE effective_level($2,n.id,NULL) END AS "level!"
 FROM namespaces n WHERE n.full_path=$1::text::citext
 AND ((n.kind='group' AND EXISTS (SELECT 1 FROM groups g WHERE g.namespace_id=n.id AND g.deleted_at IS NULL))
      OR (n.kind='user' AND $3 AND n.parent_id IS NULL))"#,
        path,
        user,
        user_namespaces
    )
    .fetch_optional(pool)
    .await
}

/// Whether `project` lies inside the namespace `ns` (at any depth).
pub async fn project_in(pool: &PgPool, project: i64, ns: i64) -> Result<bool> {
    Ok(sqlx::query!(
        r#"SELECT EXISTS(SELECT 1 FROM projects p WHERE p.id=$1 AND p.deleted_at IS NULL
 AND $2=ANY(namespace_ancestors(p.namespace_id))) AS "inside!""#,
        project,
        ns
    )
    .fetch_one(pool)
    .await?
    .inside)
}

/// The project inside namespace `ns` that holds packages of `kind` named `normalized`
/// (names are unique per top-level namespace, see [`name_taken`]).
pub async fn holder(pool: &PgPool, ns: i64, kind: &str, normalized: &str) -> Result<Option<i64>> {
    Ok(sqlx::query!(
        "SELECT k.project_id FROM packages k JOIN projects p ON p.id=k.project_id
 WHERE k.package_type=$2 AND k.normalized_name=$3 AND p.deleted_at IS NULL
 AND $1=ANY(namespace_ancestors(p.namespace_id)) ORDER BY k.id LIMIT 1",
        ns,
        kind,
        normalized
    )
    .fetch_optional(pool)
    .await?
    .map(|r| r.project_id))
}

/// The CI pipeline of a job (to link packages published by `CI_JOB_TOKEN`).
pub async fn job_pipeline(pool: &PgPool, job: i64) -> Result<Option<i64>> {
    Ok(
        sqlx::query!("SELECT pipeline_id FROM ci_jobs WHERE id=$1", job)
            .fetch_optional(pool)
            .await?
            .map(|r| r.pipeline_id),
    )
}

// ---------------------------------------------------------------------------------------
// Recording published files.

/// Serialize creating, referencing and deleting the stored object of `sha256`.
pub async fn lock_content(
    conn: &mut PgConnection,
    project: i64,
    kind: &str,
    sha256: &str,
) -> Result<()> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('package-file:' || $1::bigint::text || ':' || $2::text || ':' || $3::text, 0))",
        project,
        kind,
        sha256
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Serialize publishes of one package name within a top-level namespace.
pub async fn lock_name(
    conn: &mut PgConnection,
    root: i64,
    kind: &str,
    normalized: &str,
) -> Result<()> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('package-name:' || $1::bigint::text || ':' || $2::text || ':' || $3::text, 0))",
        root,
        kind,
        normalized
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Whether another project in the top-level namespace `root` already holds the name.
pub async fn name_taken(
    conn: &mut PgConnection,
    root: i64,
    kind: &str,
    normalized: &str,
    project: i64,
) -> Result<bool> {
    Ok(sqlx::query!(
        r#"SELECT EXISTS(SELECT 1 FROM packages k JOIN projects p ON p.id=k.project_id
 WHERE k.package_type=$2 AND k.normalized_name=$3 AND k.project_id<>$4 AND p.deleted_at IS NULL
 AND $1=ANY(namespace_ancestors(p.namespace_id))) AS "taken!""#,
        root,
        kind,
        normalized,
        project
    )
    .fetch_one(conn)
    .await?
    .taken)
}

/// Whether a version of the package exists (cargo: ignoring build metadata).
pub async fn version_exists(
    conn: &mut PgConnection,
    project: i64,
    kind: &str,
    normalized: &str,
    version: &str,
    ignore_build: bool,
) -> Result<bool> {
    Ok(sqlx::query!(
        r#"SELECT EXISTS(SELECT 1 FROM packages WHERE project_id=$1 AND package_type=$2
 AND normalized_name=$3 AND (version=$4 OR ($5 AND split_part(version,'+',1)=$4))) AS "exists!""#,
        project,
        kind,
        normalized,
        version,
        ignore_build
    )
    .fetch_one(conn)
    .await?
    .exists)
}

/// A package version to create.
#[derive(Debug, Clone)]
pub struct NewPackage<'a> {
    pub project: i64,
    pub kind: &'a str,
    pub name: &'a str,
    pub normalized: &'a str,
    pub version: &'a str,
    pub status: &'a str,
    pub metadata: Value,
    pub readme: Option<&'a str>,
    pub creator: Option<i64>,
    pub pipeline: Option<i64>,
}

/// Create the package version, or return the existing one (generic uploads add files to
/// an existing version; npm and cargo check [`version_exists`] first). `status` is
/// applied to an existing version when it is `hidden` or `default` and differs.
pub async fn upsert_package(
    conn: &mut PgConnection,
    p: &NewPackage<'_>,
    set_status: bool,
) -> Result<i64> {
    if let Some(row) = sqlx::query!(
        "SELECT id FROM packages WHERE project_id=$1 AND package_type=$2 AND name=$3 AND version=$4",
        p.project,
        p.kind,
        p.name,
        p.version
    )
    .fetch_optional(&mut *conn)
    .await?
    {
        sqlx::query!(
            "UPDATE packages SET updated_at=now(),status=CASE WHEN $2 THEN $3 ELSE status END WHERE id=$1",
            row.id,
            set_status,
            p.status
        )
        .execute(&mut *conn)
        .await?;
        return Ok(row.id);
    }
    Ok(sqlx::query!(
        "INSERT INTO packages(project_id,package_type,name,normalized_name,version,status,metadata,readme,creator_id,pipeline_id)
 VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) RETURNING id",
        p.project,
        p.kind,
        p.name,
        p.normalized,
        p.version,
        p.status,
        p.metadata,
        p.readme,
        p.creator,
        p.pipeline
    )
    .fetch_one(conn)
    .await?
    .id)
}

/// A file to record.
#[derive(Debug, Clone)]
pub struct NewFile<'a> {
    pub file_name: &'a str,
    pub size: i64,
    pub sha256: &'a str,
    pub sha1: Option<&'a str>,
    pub sha512: Option<&'a str>,
}

/// Whether the package already has a file of that name.
pub async fn file_exists(conn: &mut PgConnection, package: i64, file_name: &str) -> Result<bool> {
    Ok(sqlx::query!(
        r#"SELECT EXISTS(SELECT 1 FROM package_files WHERE package_id=$1 AND file_name=$2) AS "exists!""#,
        package,
        file_name
    )
    .fetch_one(conn)
    .await?
    .exists)
}

/// Lock the project's usage row and check that `add` more bytes stay within `quota`
/// (0 = unlimited). Hold until the file row is inserted.
pub async fn within_quota(
    conn: &mut PgConnection,
    project: i64,
    add: i64,
    quota: i64,
) -> Result<bool> {
    sqlx::query!(
        "INSERT INTO package_usage(project_id) VALUES($1) ON CONFLICT (project_id) DO NOTHING",
        project
    )
    .execute(&mut *conn)
    .await?;
    let used = sqlx::query!(
        "SELECT bytes FROM package_usage WHERE project_id=$1 FOR UPDATE",
        project
    )
    .fetch_one(conn)
    .await?
    .bytes;
    Ok(quota <= 0 || used.saturating_add(add) <= quota)
}

/// Record a stored file (call with [`lock_content`] held, after the object is in place).
pub async fn insert_file(
    conn: &mut PgConnection,
    package: i64,
    project: i64,
    kind: &str,
    file: &NewFile<'_>,
    creator: Option<i64>,
) -> Result<i64> {
    Ok(sqlx::query!(
        "INSERT INTO package_files(package_id,project_id,package_type,file_name,size,sha256,sha1,sha512,creator_id)
 VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING id",
        package,
        project,
        kind,
        file.file_name,
        file.size,
        file.sha256,
        file.sha1,
        file.sha512,
        creator
    )
    .fetch_one(conn)
    .await?
    .id)
}

/// Queue a stored object for the cleanup check (before moving a new file into place, so
/// a publish that fails or crashes afterwards leaves nothing behind for good).
pub async fn queue_orphan(pool: &PgPool, project: i64, kind: &str, sha256: &str) -> Result<()> {
    sqlx::query!(
        "INSERT INTO package_file_orphans(project_id,package_type,sha256) VALUES($1,$2,$3)
 ON CONFLICT (project_id,package_type,sha256) DO UPDATE SET queued_at=now()",
        project,
        kind,
        sha256
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Point a dist-tag at a package version.
pub async fn set_tag(
    conn: &mut PgConnection,
    project: i64,
    normalized: &str,
    tag: &str,
    package: i64,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO package_tags(project_id,package_type,normalized_name,tag,package_id) VALUES($1,'npm',$2,$3,$4)
 ON CONFLICT (project_id,package_type,normalized_name,tag) DO UPDATE SET package_id=EXCLUDED.package_id,updated_at=now()",
        project,
        normalized,
        tag,
        package
    )
    .execute(conn)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Protocol lookups.

/// A stored file to serve.
#[derive(Debug, Clone)]
pub struct StoredFile {
    pub id: i64,
    pub package_id: i64,
    pub file_name: String,
    pub size: i64,
    pub sha256: String,
    pub status: String,
}

/// One version of an npm package (packuments).
#[derive(Debug, Clone)]
pub struct NpmVersion {
    pub id: i64,
    pub version: String,
    pub metadata: Value,
    pub created_at: String,
    pub updated_at: String,
    pub file_name: Option<String>,
    pub sha1: Option<String>,
    pub sha512: Option<String>,
}

/// Every version of an npm package of a project, oldest first.
pub async fn npm_versions(pool: &PgPool, project: i64, name: &str) -> Result<Vec<NpmVersion>> {
    sqlx::query_as!(
        NpmVersion,
        r#"SELECT k.id,k.version,k.metadata,registry_time(k.created_at) AS "created_at!",
 registry_time(k.updated_at) AS "updated_at!",
 (SELECT f.file_name FROM package_files f WHERE f.package_id=k.id ORDER BY f.id LIMIT 1) AS "file_name?",
 (SELECT f.sha1 FROM package_files f WHERE f.package_id=k.id ORDER BY f.id LIMIT 1) AS "sha1?",
 (SELECT f.sha512 FROM package_files f WHERE f.package_id=k.id ORDER BY f.id LIMIT 1) AS "sha512?"
 FROM packages k WHERE k.project_id=$1 AND k.package_type='npm' AND k.normalized_name=$2
 ORDER BY k.id"#,
        project,
        name
    )
    .fetch_all(pool)
    .await
}

/// The dist-tags of an npm package: `(tag, version)`.
pub async fn npm_tags(pool: &PgPool, project: i64, name: &str) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query!(
        r#"SELECT t.tag,(SELECT k.version FROM packages k WHERE k.id=t.package_id) AS "version!"
 FROM package_tags t WHERE t.project_id=$1 AND t.package_type='npm' AND t.normalized_name=$2
 ORDER BY t.tag"#,
        project,
        name
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| (r.tag, r.version))
    .collect())
}

/// The README of a package version.
pub async fn readme(pool: &PgPool, package: i64) -> Result<Option<String>> {
    Ok(
        sqlx::query!("SELECT readme FROM packages WHERE id=$1", package)
            .fetch_optional(pool)
            .await?
            .and_then(|r| r.readme),
    )
}

/// A file of a package of a project by package name, version and file name.
pub async fn file(
    pool: &PgPool,
    project: i64,
    kind: &str,
    normalized: &str,
    version: &str,
    file_name: &str,
) -> Result<Option<StoredFile>> {
    sqlx::query_as!(
        StoredFile,
        "SELECT f.id,f.package_id,f.file_name,f.size,f.sha256,k.status FROM packages k
 JOIN package_files f ON f.package_id=k.id
 WHERE k.project_id=$1 AND k.package_type=$2 AND k.normalized_name=$3 AND k.version=$4 AND f.file_name=$5",
        project,
        kind,
        normalized,
        version,
        file_name
    )
    .fetch_optional(pool)
    .await
}

/// The npm tarball named `file_name` (unique per package name).
pub async fn npm_tarball(
    pool: &PgPool,
    project: i64,
    name: &str,
    file_name: &str,
) -> Result<Option<StoredFile>> {
    sqlx::query_as!(
        StoredFile,
        "SELECT f.id,f.package_id,f.file_name,f.size,f.sha256,k.status FROM packages k
 JOIN package_files f ON f.package_id=k.id
 WHERE k.project_id=$1 AND k.package_type='npm' AND k.normalized_name=$2 AND f.file_name=$3",
        project,
        name,
        file_name
    )
    .fetch_optional(pool)
    .await
}

/// Versions of a package (`latest` for generic downloads, the cargo index).
pub async fn versions(
    pool: &PgPool,
    project: i64,
    kind: &str,
    normalized: &str,
) -> Result<Vec<String>> {
    Ok(sqlx::query!(
        "SELECT version FROM packages WHERE project_id=$1 AND package_type=$2 AND normalized_name=$3 ORDER BY id",
        project,
        kind,
        normalized
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| r.version)
    .collect())
}

/// One crate version for the sparse index.
#[derive(Debug, Clone)]
pub struct CrateVersion {
    pub id: i64,
    pub version: String,
    pub status: String,
    pub metadata: Value,
    pub sha256: Option<String>,
}

/// Every version of a crate of a project, in publish order.
pub async fn crate_versions(pool: &PgPool, project: i64, key: &str) -> Result<Vec<CrateVersion>> {
    sqlx::query_as!(
        CrateVersion,
        r#"SELECT k.id,k.version,k.status,k.metadata,
 (SELECT f.sha256 FROM package_files f WHERE f.package_id=k.id ORDER BY f.id LIMIT 1) AS "sha256?"
 FROM packages k WHERE k.project_id=$1 AND k.package_type='cargo' AND k.normalized_name=$2 ORDER BY k.id"#,
        project,
        key
    )
    .fetch_all(pool)
    .await
}

/// A package version by exact name and version.
pub async fn package_id(
    pool: &PgPool,
    project: i64,
    kind: &str,
    normalized: &str,
    version: &str,
) -> Result<Option<(i64, String)>> {
    Ok(sqlx::query!(
        "SELECT id,status FROM packages WHERE project_id=$1 AND package_type=$2 AND normalized_name=$3 AND version=$4",
        project,
        kind,
        normalized,
        version
    )
    .fetch_optional(pool)
    .await?
    .map(|r| (r.id, r.status)))
}

/// Set a package version's status (cargo yank and unyank), audited.
pub async fn set_status(
    pool: &PgPool,
    project: i64,
    package: i64,
    status: &str,
    actor: i64,
    ip: &str,
    action: &str,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    let row = sqlx::query!(
        "UPDATE packages SET status=$2,updated_at=now() WHERE id=$1 RETURNING name,version,package_type",
        package,
        status
    )
    .fetch_one(&mut *tx)
    .await?;
    api::audit(
        &mut tx,
        actor,
        ip,
        action,
        project,
        serde_json::json!({"package_id": package, "package_type": row.package_type, "name": row.name, "version": row.version}),
    )
    .await?;
    tx.commit().await
}

/// One search hit of `cargo search`: crate name, version, description.
#[derive(Debug, Clone)]
pub struct CrateHit {
    pub name: String,
    pub version: String,
    pub description: Option<String>,
}

/// Crates of readable projects inside namespace `ns` whose name contains `query`
/// (at most `limit` versions). `only`: restrict to one project (project-bound tokens).
pub async fn crate_search(
    pool: &PgPool,
    ns: i64,
    query: &str,
    user: i64,
    only: Option<i64>,
    limit: i64,
) -> Result<Vec<CrateHit>> {
    sqlx::query_as!(
        CrateHit,
        r#"SELECT k.name,k.version,k.metadata#>>'{info,description}' AS "description?"
 FROM packages k JOIN projects p ON p.id=k.project_id
 WHERE k.package_type='cargo' AND strpos(k.normalized_name,$2)>0 AND k.status='default'
 AND p.deleted_at IS NULL AND p.packages_enabled AND $1=ANY(namespace_ancestors(p.namespace_id))
 AND ($4::bigint IS NULL OR p.id=$4)
 AND (p.visibility='internal' OR effective_level($3,p.namespace_id,p.id)>=20)
 ORDER BY k.normalized_name,k.id LIMIT $5"#,
        ns,
        query,
        user,
        only,
        limit
    )
    .fetch_all(pool)
    .await
}
