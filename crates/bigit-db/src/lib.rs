#![forbid(unsafe_code)]
pub mod admin;
pub mod admin_users;
pub mod ai;
pub mod ai_chat;
pub mod audit_chain;
pub mod boards;
pub mod ci;
pub mod deploy_keys;
pub mod events;
pub mod git;
pub mod group_lists;
pub mod identity;
pub mod imports;
pub mod issues;
pub mod keys;
pub mod labels;
pub mod lfs;
pub mod mcp;
pub mod merge_requests;
pub mod milestones;
pub mod mirrors;
pub mod namespaces;
pub mod notes;
pub mod notifications;
pub mod ops;
pub mod packages;
pub mod people;
pub mod profile;
pub mod references;
pub mod registry;
pub mod releases;
pub mod repository_tokens;
pub mod search;
pub mod signatures;
pub mod snippets;
pub mod telegram;
pub mod todos;
pub mod tokens;
pub mod uploads;
pub mod webhooks;
pub mod wikis;
use secrecy::{ExposeSecret, SecretString};
pub use sqlx::{Error, PgConnection, PgPool};
/// A transaction on the pool.
pub type PgTransaction = sqlx::Transaction<'static, sqlx::Postgres>;
use sqlx::{Result, postgres::PgPoolOptions};

pub async fn connect(url: &SecretString) -> Result<PgPool> {
    PgPoolOptions::new()
        .max_connections(10)
        .connect(url.expose_secret())
        .await
}

pub async fn migrate(url: &SecretString) -> Result<()> {
    let pool = connect(url).await?;
    sqlx::migrate!().run(&pool).await?;
    pool.close().await;
    Ok(())
}

pub struct Job {
    pub id: i64,
    pub kind: String,
    pub payload: serde_json::Value,
    attempt: i32,
}

pub async fn enqueue(pool: &PgPool, kind: &str, payload: serde_json::Value) -> Result<i64> {
    Ok(sqlx::query!(
        "INSERT INTO jobs(kind,payload) VALUES ($1,$2) RETURNING id",
        kind,
        payload
    )
    .fetch_one(pool)
    .await?
    .id)
}

pub async fn claim(pool: &PgPool, worker: &str, kinds: &[String]) -> Result<Option<Job>> {
    // Expiry consumes an attempt even if the previous process crashed.
    sqlx::query!(
        "UPDATE jobs SET state='dead',locked_by=NULL,locked_until=NULL,
        last_error='lease expired',updated_at=now()
        WHERE state='running' AND locked_until<=now() AND attempts=max_attempts"
    )
    .execute(pool)
    .await?;
    sqlx::query_as!(
        Job,
        "UPDATE jobs SET state='running', attempts=attempts+1, locked_by=$1,
        locked_until=now()+interval '1 minute', updated_at=now()
        WHERE id=(SELECT id FROM jobs WHERE kind=ANY($2) AND attempts<max_attempts AND
        ((state='queued' AND run_at<=now()) OR (state='running' AND locked_until<=now()))
        ORDER BY run_at,id LIMIT 1 FOR UPDATE SKIP LOCKED)
        RETURNING id,kind,payload,attempts AS attempt",
        worker,
        kinds
    )
    .fetch_optional(pool)
    .await
}

pub async fn finish(pool: &PgPool, job: &Job, success: bool) -> Result<bool> {
    let result=sqlx::query!("UPDATE jobs SET
        state=CASE WHEN $3 THEN 'completed' WHEN attempts=max_attempts THEN 'dead' ELSE 'queued' END,
        last_error=CASE WHEN $3 THEN NULL ELSE 'handler failed' END,
        locked_by=NULL, locked_until=NULL,updated_at=now(),
        run_at=now()+make_interval(secs=>least(3600,1 << attempts))
        WHERE id=$1 AND attempts=$2 AND state='running' AND locked_until>now()",
        job.id,job.attempt,success).execute(pool).await?;
    Ok(result.rows_affected() == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[sqlx::test]
    async fn leases(pool: PgPool) -> Result<()> {
        let kinds = ["send_email".to_owned()];
        let id = enqueue(&pool, &kinds[0], serde_json::json!({})).await?;
        assert!(claim(&pool, "unknown", &[]).await?.is_none());
        let (a, b) = tokio::try_join!(claim(&pool, "a", &kinds), claim(&pool, "b", &kinds))?;
        assert_ne!(a.is_some(), b.is_some());
        let first = a.or(b).unwrap();
        sqlx::query!(
            "UPDATE jobs SET locked_until=now(),max_attempts=3 WHERE id=$1",
            id
        )
        .execute(&pool)
        .await?;
        let second = claim(&pool, "b", &kinds).await?.unwrap();
        assert!(!finish(&pool, &first, true).await?);
        assert!(finish(&pool, &second, false).await?);
        assert!(claim(&pool, "b", &kinds).await?.is_none());
        sqlx::query!("UPDATE jobs SET run_at=now() WHERE id=$1", id)
            .execute(&pool)
            .await?;
        let third = claim(&pool, "b", &kinds).await?.unwrap();
        assert!(finish(&pool, &third, false).await?);
        assert_eq!(
            sqlx::query!("SELECT state FROM jobs WHERE id=$1", id)
                .fetch_one(&pool)
                .await?
                .state,
            "dead"
        );
        Ok(())
    }
}
