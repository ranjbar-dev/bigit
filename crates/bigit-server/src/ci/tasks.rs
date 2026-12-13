//! Periodic CI work, run by the server (the worker has no repository access): queued
//! pipeline creation, delayed jobs, timeouts and abandoned jobs, schedules and expiry.
use super::*;
use crate::ci::process::{self, Final};
use bigit_ci::FailureReason;
use bigit_db::ci::files;
use bigit_storage::{ArtifactFile as StoredFile, Storage, StorageKey};
use std::time::Duration;

/// A running job without runner contact for this long failed (`runner_system_failure`).
/// Runners send a keep-alive every 30 s.
pub(crate) const ABANDONED_S: i64 = 15 * 60;
/// After a cancel or timeout the runner runs `after_script` (≤300 s) before reporting.
pub(crate) const GRACE_S: i64 = 300 + 60;
const TICK: Duration = Duration::from_secs(15);
/// Days a finished job's trace is kept.
const TRACE_DAYS: i32 = 90;
/// Days an unused cache is kept.
const CACHE_DAYS: i32 = 30;

pub(crate) fn spawn(pool: PgPool) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut n: u64 = 0;
        loop {
            tick.tick().await;
            run_once(&pool, n.is_multiple_of(20)).await;
            n = n.wrapping_add(1);
        }
    });
}

pub(crate) async fn run_once(pool: &PgPool, expiry: bool) {
    super::create::drain(pool).await;
    delayed(pool).await;
    overdue(pool).await;
    for _ in 0..20 {
        match super::schedules::fire_due(pool).await {
            Ok(true) => {}
            Ok(false) => break,
            Err(status) => {
                tracing::warn!(status = status.as_u16(), "schedule tick failed");
                break;
            }
        }
    }
    if expiry {
        expire(pool).await;
    }
}

async fn delayed(pool: &PgPool) {
    let mut pipelines = match db::due_delayed(pool, 100).await {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "delayed jobs unavailable");
            return;
        }
    };
    pipelines.sort_unstable();
    pipelines.dedup();
    for id in pipelines {
        if let Err(status) = process::process(pool, id).await {
            tracing::warn!(pipeline = id, status = status.as_u16(), "processing failed");
        }
    }
}

async fn overdue(pool: &PgPool) {
    let rows = match db::overdue(pool, ABANDONED_S, GRACE_S, 100).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "overdue jobs unavailable");
            return;
        }
    };
    for o in rows {
        let result = match o.action.as_str() {
            "timeout" => {
                async {
                    let mut tx = pool.begin().await.map_err(internal)?;
                    db::request_cancel(&mut tx, o.id, "timeout")
                        .await
                        .map_err(internal)?;
                    tx.commit().await.map_err(internal)
                }
                .await
            }
            "finish_canceled" | "finish_timeout" | "abandoned" => process::finish_job(
                pool,
                o.id,
                Final {
                    state: "failed",
                    failure_reason: Some(if o.action == "abandoned" {
                        FailureReason::RunnerSystemFailure
                    } else {
                        FailureReason::StuckOrTimeoutFailure
                    }),
                    exit_code: None,
                    checksum: None,
                },
            )
            .await
            .map(|_| ()),
            _ => process::fail_pending(pool, o.id, o.pipeline_id).await,
        };
        if let Err(status) = result {
            tracing::warn!(job = o.id, action = %o.action, status = status.as_u16(), "overdue job not handled");
        }
    }
}

async fn expire(pool: &PgPool) {
    match files::expire_artifacts(pool, 500).await {
        Ok(rows) => {
            if let Ok(storage) = crate::uploads::storage().await {
                for (project, job, kind) in rows {
                    if kind == "archive"
                        && let Ok(key) = StorageKey::artifact(project, job, StoredFile::Archive)
                    {
                        let _ = storage.delete(&key).await;
                    }
                }
            }
        }
        Err(e) => tracing::warn!(error = %e, "artifact expiry failed"),
    }
    if let Err(e) = files::expire_traces(pool, TRACE_DAYS, 500).await {
        tracing::warn!(error = %e, "trace expiry failed");
    }
    match files::expire_caches(pool, CACHE_DAYS, 500).await {
        Ok(rows) => {
            for (project, secret) in rows {
                super::runner::remove_cache_file(project, &secret).await;
            }
        }
        Err(e) => tracing::warn!(error = %e, "cache expiry failed"),
    }
    if let Err(e) = db::prune_requests(pool).await {
        tracing::warn!(error = %e, "request pruning failed");
    }
}
