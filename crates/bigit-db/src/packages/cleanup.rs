//! Removing stored package files nothing references any more. The server's cleanup task
//! claims queued candidates one at a time, takes the content lock
//! ([`super::lock_content`]), deletes the object if no file row references it, and drops
//! the queue row, all in one short transaction.
use sqlx::{PgConnection, Result};

/// A stored object that may be unreferenced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Orphan {
    pub project_id: i64,
    pub package_type: String,
    pub sha256: String,
}

/// Claim the oldest candidate queued more than `grace_seconds` ago (skipping rows another
/// process holds). Call inside a transaction.
pub async fn claim(conn: &mut PgConnection, grace_seconds: i64) -> Result<Option<Orphan>> {
    sqlx::query_as!(
        Orphan,
        "SELECT project_id,package_type,sha256 FROM package_file_orphans
 WHERE queued_at < now() - make_interval(secs => $1::bigint)
 ORDER BY queued_at LIMIT 1 FOR UPDATE SKIP LOCKED",
        grace_seconds
    )
    .fetch_optional(conn)
    .await
}

/// Whether any file row still references the object (call with the content lock held).
pub async fn referenced(conn: &mut PgConnection, orphan: &Orphan) -> Result<bool> {
    Ok(sqlx::query!(
        r#"SELECT EXISTS(SELECT 1 FROM package_files WHERE project_id=$1 AND package_type=$2 AND sha256=$3) AS "used!""#,
        orphan.project_id,
        orphan.package_type,
        orphan.sha256
    )
    .fetch_one(conn)
    .await?
    .used)
}

/// Drop the candidate.
pub async fn forget(conn: &mut PgConnection, orphan: &Orphan) -> Result<()> {
    sqlx::query!(
        "DELETE FROM package_file_orphans WHERE project_id=$1 AND package_type=$2 AND sha256=$3",
        orphan.project_id,
        orphan.package_type,
        orphan.sha256
    )
    .execute(conn)
    .await?;
    Ok(())
}
