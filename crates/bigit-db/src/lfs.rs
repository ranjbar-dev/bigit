//! Git LFS objects (content addressed, linked per project) and file locks (REPO-6).
use sqlx::{PgPool, Result};

/// The LFS state of a project the caller may already access.
pub struct ProjectLfs {
    pub enabled: bool,
    pub objects: i64,
    pub size: i64,
}

pub async fn project(pool: &PgPool, project: i64) -> Result<Option<ProjectLfs>> {
    sqlx::query_as!(
        ProjectLfs,
        r#"SELECT p.lfs_enabled AS enabled,
        coalesce((SELECT u.objects FROM lfs_project_usage u WHERE u.project_id=p.id),0) AS "objects!",
        coalesce((SELECT u.size FROM lfs_project_usage u WHERE u.project_id=p.id),0) AS "size!"
        FROM projects p WHERE p.id=$1 AND p.deleted_at IS NULL"#,
        project
    )
    .fetch_optional(pool)
    .await
}

/// Turns LFS on or off (audited).
pub async fn set_enabled(pool: &PgPool, actor: i64, project: i64, enabled: bool) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let changed = sqlx::query!(
        "UPDATE projects SET lfs_enabled=$2,updated_at=now()
        WHERE id=$1 AND deleted_at IS NULL AND archived_at IS NULL",
        project,
        enabled
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if changed {
        sqlx::query!(
            "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
            VALUES($1,'project.lfs_settings','project',$2,jsonb_build_object('lfs_enabled',$3::boolean))",
            actor,
            project,
            enabled
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(changed)
}

/// The objects of `oids` linked to `project`, as (oid, size).
pub async fn linked(pool: &PgPool, project: i64, oids: &[String]) -> Result<Vec<(String, i64)>> {
    Ok(sqlx::query!(
        "SELECT o.oid,o.size FROM lfs_objects o
        JOIN lfs_objects_projects l ON l.lfs_object_id=o.id AND l.project_id=$1
        WHERE o.oid=ANY($2)",
        project,
        oids
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| (r.oid, r.size))
    .collect())
}

/// How linking an uploaded object ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Link {
    Linked,
    /// The oid is already stored with another size (impossible for honest content).
    SizeConflict,
}

/// Records a stored object (verified sha256 and size) and links it to `project`.
pub async fn link(pool: &PgPool, project: i64, oid: &str, size: i64) -> Result<Link> {
    let mut tx = pool.begin().await?;
    let row = sqlx::query!(
        "WITH new AS (INSERT INTO lfs_objects(oid,size) VALUES($1,$2) ON CONFLICT (oid) DO NOTHING
            RETURNING id,size)
        SELECT id AS \"id!\",size AS \"size!\" FROM new
        UNION ALL SELECT id,size FROM lfs_objects WHERE oid=$1 LIMIT 1",
        oid,
        size
    )
    .fetch_one(&mut *tx)
    .await?;
    if row.size != size {
        return Ok(Link::SizeConflict);
    }
    sqlx::query!(
        "INSERT INTO lfs_objects_projects(project_id,lfs_object_id) VALUES($1,$2)
        ON CONFLICT DO NOTHING",
        project,
        row.id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Link::Linked)
}

/// Bytes of LFS objects linked to `project`.
pub async fn usage(pool: &PgPool, project: i64) -> Result<i64> {
    Ok(sqlx::query_scalar!(
        "SELECT size FROM lfs_project_usage WHERE project_id=$1",
        project
    )
    .fetch_optional(pool)
    .await?
    .unwrap_or(0))
}

#[derive(Debug)]
pub struct Lock {
    pub id: i64,
    pub path: String,
    pub user_id: i64,
    pub username: String,
    pub name: String,
    pub created_at: String,
}

/// Creates a lock; `Err(existing)` when the path is already locked.
pub async fn create_lock(
    pool: &PgPool,
    project: i64,
    path: &str,
    user: i64,
) -> Result<std::result::Result<Lock, Lock>> {
    let id = sqlx::query_scalar!(
        "INSERT INTO lfs_locks(project_id,path,user_id) VALUES($1,$2,$3)
        ON CONFLICT (project_id,path) DO NOTHING RETURNING id",
        project,
        path,
        user
    )
    .fetch_optional(pool)
    .await?;
    let lock = sqlx::query_as!(
        Lock,
        r#"SELECT l.id,l.path,l.user_id,u.username::text AS "username!",u.name,
        registry_time(l.created_at) AS "created_at!"
        FROM lfs_locks l JOIN users u ON u.id=l.user_id WHERE l.project_id=$1 AND l.path=$2"#,
        project,
        path
    )
    .fetch_one(pool)
    .await?;
    Ok(if id == Some(lock.id) {
        Ok(lock)
    } else {
        Err(lock)
    })
}

/// A page of locks in id order, optionally for one path or one id.
pub async fn locks(
    pool: &PgPool,
    project: i64,
    path: Option<&str>,
    id: Option<i64>,
    after: i64,
    limit: i64,
) -> Result<Vec<Lock>> {
    sqlx::query_as!(
        Lock,
        r#"SELECT l.id,l.path,l.user_id,u.username::text AS "username!",u.name,
        registry_time(l.created_at) AS "created_at!"
        FROM lfs_locks l JOIN users u ON u.id=l.user_id
        WHERE l.project_id=$1 AND l.id>$2 AND ($3::text IS NULL OR l.path=$3)
          AND ($4::bigint IS NULL OR l.id=$4)
        ORDER BY l.id LIMIT $5"#,
        project,
        after,
        path,
        id,
        limit
    )
    .fetch_all(pool)
    .await
}

pub async fn lock(pool: &PgPool, project: i64, id: i64) -> Result<Option<Lock>> {
    Ok(locks(pool, project, None, Some(id), 0, 1).await?.pop())
}

/// Deletes a lock if it still belongs to `owner` (or to anyone with `force`).
pub async fn delete_lock(pool: &PgPool, project: i64, id: i64, owner: Option<i64>) -> Result<bool> {
    Ok(sqlx::query!(
        "DELETE FROM lfs_locks WHERE project_id=$1 AND id=$2 AND ($3::bigint IS NULL OR user_id=$3)",
        project,
        id,
        owner
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}
