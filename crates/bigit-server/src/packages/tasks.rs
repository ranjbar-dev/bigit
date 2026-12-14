//! Package storage cleanup, run by the server (it owns the storage volume):
//!
//! * every 5 minutes, stored objects queued as possibly unreferenced for longer than the
//!   grace period (deleted files, refused or failed publishes) are deleted when no file
//!   row references them, under the content lock publishes take;
//! * hourly, uploads abandoned in `packages/uploads/` for a day are removed (a publish
//!   moves or deletes its upload when it ends; these are left by crashes).
use bigit_db::{
    PgPool,
    packages::{self as db, cleanup},
};
use bigit_registry::packages::PackageType;
use bigit_storage::{Storage, StorageKey};
use std::time::Duration;

const TICK: Duration = Duration::from_secs(300);
/// Longer than any publish takes between queueing its object and committing.
pub(crate) const GRACE_S: i64 = 3600;
const UPLOAD_AGE: Duration = Duration::from_secs(24 * 3600);
const BATCH: usize = 1000;

pub(crate) fn spawn(pool: PgPool) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut n: u64 = 0;
        loop {
            tick.tick().await;
            match orphans(&pool, GRACE_S, BATCH).await {
                Ok(0) => {}
                Ok(removed) => tracing::info!(removed, "package files cleaned up"),
                Err(e) => tracing::warn!(error = %e, "package cleanup failed"),
            }
            if n.is_multiple_of(12) {
                match uploads(UPLOAD_AGE).await {
                    Ok(0) => {}
                    Ok(removed) => tracing::info!(removed, "abandoned package uploads removed"),
                    Err(e) => tracing::warn!(error = %e, "package upload cleanup failed"),
                }
            }
            n += 1;
        }
    });
}

/// Process up to `limit` queued objects older than `grace_s`; returns how many objects
/// were deleted.
pub(crate) async fn orphans(pool: &PgPool, grace_s: i64, limit: usize) -> anyhow::Result<usize> {
    let disk = super::disk()
        .await
        .map_err(|_| anyhow::anyhow!("storage unavailable"))?;
    let mut removed = 0;
    for _ in 0..limit {
        let mut tx = pool.begin().await?;
        let Some(orphan) = cleanup::claim(&mut tx, grace_s).await? else {
            break;
        };
        db::lock_content(
            &mut tx,
            orphan.project_id,
            &orphan.package_type,
            &orphan.sha256,
        )
        .await?;
        if !cleanup::referenced(&mut tx, &orphan).await? {
            let kind = PackageType::parse(&orphan.package_type)
                .ok_or_else(|| anyhow::anyhow!("unknown package type"))?;
            let key = super::file_key(kind, orphan.project_id, &orphan.sha256)
                .map_err(|_| anyhow::anyhow!("invalid queued digest"))?;
            if disk.delete(&key).await? {
                removed += 1;
            }
        }
        cleanup::forget(&mut tx, &orphan).await?;
        tx.commit().await?;
    }
    Ok(removed)
}

/// Remove uploads older than `age`; returns how many.
pub(crate) async fn uploads(age: Duration) -> anyhow::Result<usize> {
    let disk = super::disk()
        .await
        .map_err(|_| anyhow::anyhow!("storage unavailable"))?;
    let stale = disk.stale_package_uploads(age).await?;
    let mut removed = 0;
    for secret in stale {
        if disk.delete(&StorageKey::package_upload(&secret)).await? {
            removed += 1;
        }
    }
    Ok(removed)
}
