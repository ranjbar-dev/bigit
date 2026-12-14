//! Pull and push mirrors (REPO-8): settings, the run queue and run results.
//!
//! A run is claimed with a lease (`locked_until`) and a claim counter (`run`); only the
//! holder of the current claim can finish it. At most one mirror of a project runs at a
//! time, and none while the project is being imported. Claiming moves `next_run_at` to
//! infinity, so a push or a "sync now" during a run (which sets it to now) is not lost.
use serde_json::json;
use sqlx::{PgPool, Result};

/// Advisory lock class for "one mirror run per project".
const LOCK_CLASS: i32 = 0x6d69_7272; // "mirr"

pub struct Mirror {
    pub id: i64,
    pub project_id: i64,
    pub direction: String,
    pub url: String,
    pub auth_method: String,
    pub credentials_set: bool,
    pub enabled: bool,
    pub only_protected_branches: bool,
    pub keep_divergent_refs: bool,
    pub overwrite_diverged_branches: bool,
    pub trigger_builds: bool,
    pub interval_minutes: i32,
    pub update_status: String,
    pub last_error: Option<String>,
    pub last_update_started_at: Option<String>,
    pub last_update_at: Option<String>,
    pub last_successful_update_at: Option<String>,
    pub next_run_at: Option<String>,
    pub created_at: String,
}

/// Settings of a new mirror. `credentials` is sealed by the caller for the row id.
pub struct NewMirror {
    pub direction: String,
    pub url: String,
    pub auth_method: String,
    pub enabled: bool,
    pub only_protected_branches: bool,
    pub keep_divergent_refs: bool,
    pub overwrite_diverged_branches: bool,
    pub trigger_builds: bool,
    pub interval_minutes: i32,
}

/// A change; `None` keeps the value. `credentials: Some(None)` removes them.
#[derive(Default)]
pub struct MirrorChange {
    pub url: Option<String>,
    pub auth_method: Option<String>,
    pub enabled: Option<bool>,
    pub only_protected_branches: Option<bool>,
    pub keep_divergent_refs: Option<bool>,
    pub overwrite_diverged_branches: Option<bool>,
    pub trigger_builds: Option<bool>,
    pub interval_minutes: Option<i32>,
}

/// Seals credentials for a mirror id (`None`: no credentials).
pub type Seal<'a> =
    &'a (dyn Fn(i64) -> std::result::Result<Option<Vec<u8>>, ()> + Send + std::marker::Sync);

fn sealing_failed() -> sqlx::Error {
    sqlx::Error::Protocol("credentials could not be sealed".into())
}

pub async fn list(pool: &PgPool, project: i64, after: i64, limit: i64) -> Result<Vec<Mirror>> {
    sqlx::query_as!(
        Mirror,
        r#"SELECT id,project_id,direction,url,auth_method,(credentials_enc IS NOT NULL) AS "credentials_set!",
        enabled,only_protected_branches,keep_divergent_refs,overwrite_diverged_branches,trigger_builds,
        interval_minutes,update_status,last_error,registry_time(last_update_started_at) AS last_update_started_at,
        registry_time(last_update_at) AS last_update_at,
        registry_time(last_successful_update_at) AS last_successful_update_at,
        CASE WHEN enabled AND next_run_at<'infinity' THEN registry_time(next_run_at) END AS next_run_at,
        registry_time(created_at) AS "created_at!"
        FROM mirrors WHERE project_id=$1 AND id>$2 ORDER BY id LIMIT $3"#,
        project,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

pub async fn get(pool: &PgPool, project: i64, id: i64) -> Result<Option<Mirror>> {
    Ok(list(pool, project, id - 1, 1)
        .await?
        .into_iter()
        .find(|m| m.id == id))
}

/// Mirrors of a project in one direction.
pub async fn count(pool: &PgPool, project: i64, direction: &str) -> Result<i64> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM mirrors WHERE project_id=$1 AND direction=$2"#,
        project,
        direction
    )
    .fetch_one(pool)
    .await
}

async fn audit(
    db: &mut sqlx::PgConnection,
    actor: i64,
    action: &str,
    id: i64,
    details: serde_json::Value,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
        VALUES($1,$2,'mirror',$3,$4)",
        actor,
        action,
        id,
        details
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Creates a mirror (audited, without credentials or URL secrets). `Ok(None)` when the
/// project already has a pull mirror.
pub async fn create(
    pool: &PgPool,
    actor: i64,
    project: i64,
    m: &NewMirror,
    seal: Seal<'_>,
) -> Result<Option<i64>> {
    let mut tx = pool.begin().await?;
    let Some(id) = sqlx::query_scalar!(
        "INSERT INTO mirrors(project_id,direction,url,auth_method,enabled,only_protected_branches,
        keep_divergent_refs,overwrite_diverged_branches,trigger_builds,interval_minutes,created_by,
        update_status)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,CASE WHEN $5 THEN 'scheduled' ELSE 'none' END)
        ON CONFLICT (project_id) WHERE direction='pull' DO NOTHING RETURNING id",
        project,
        m.direction,
        m.url,
        m.auth_method,
        m.enabled,
        m.only_protected_branches,
        m.keep_divergent_refs,
        m.overwrite_diverged_branches,
        m.trigger_builds,
        m.interval_minutes,
        actor
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    let sealed = seal(id).map_err(|()| sealing_failed())?;
    sqlx::query!(
        "UPDATE mirrors SET credentials_enc=$2 WHERE id=$1",
        id,
        sealed
    )
    .execute(&mut *tx)
    .await?;
    audit(
        &mut tx,
        actor,
        "mirror.create",
        id,
        json!({"project_id":project,"direction":m.direction,"url":m.url,"auth_method":m.auth_method}),
    )
    .await?;
    tx.commit().await?;
    Ok(Some(id))
}

/// Applies a change (audited). `credentials`: `None` keeps them, `Some(seal)` replaces them.
/// `Ok(false)` when the mirror does not exist.
pub async fn update(
    pool: &PgPool,
    actor: i64,
    project: i64,
    id: i64,
    c: &MirrorChange,
    credentials: Option<Seal<'_>>,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let found = sqlx::query!(
        "UPDATE mirrors SET url=coalesce($3,url),auth_method=coalesce($4,auth_method),
        enabled=coalesce($5,enabled),only_protected_branches=coalesce($6,only_protected_branches),
        keep_divergent_refs=coalesce($7,keep_divergent_refs),
        overwrite_diverged_branches=coalesce($8,overwrite_diverged_branches),
        trigger_builds=coalesce($9,trigger_builds),interval_minutes=coalesce($10,interval_minutes),
        failures=0,next_run_at=CASE WHEN next_run_at<'infinity' THEN now() ELSE next_run_at END,
        update_status=CASE WHEN locked_until>now() THEN update_status
            WHEN coalesce($5,enabled) THEN 'scheduled' ELSE update_status END,
        updated_at=now()
        WHERE project_id=$1 AND id=$2 RETURNING id",
        project,
        id,
        c.url,
        c.auth_method,
        c.enabled,
        c.only_protected_branches,
        c.keep_divergent_refs,
        c.overwrite_diverged_branches,
        c.trigger_builds,
        c.interval_minutes
    )
    .fetch_optional(&mut *tx)
    .await?
    .is_some();
    if !found {
        return Ok(false);
    }
    if let Some(seal) = credentials {
        let sealed = seal(id).map_err(|()| sealing_failed())?;
        sqlx::query!(
            "UPDATE mirrors SET credentials_enc=$2 WHERE id=$1",
            id,
            sealed
        )
        .execute(&mut *tx)
        .await?;
    }
    audit(
        &mut tx,
        actor,
        "mirror.update",
        id,
        json!({
            "project_id": project,
            "url": c.url,
            "auth_method": c.auth_method,
            "credentials_changed": credentials.is_some(),
            "enabled": c.enabled,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

pub async fn delete(pool: &PgPool, actor: i64, project: i64, id: i64) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let Some(row) = sqlx::query!(
        "DELETE FROM mirrors WHERE project_id=$1 AND id=$2 RETURNING direction,url",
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
        "mirror.delete",
        id,
        json!({"project_id":project,"direction":row.direction,"url":row.url}),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// Outcome of a "sync now" request.
#[derive(Debug, PartialEq, Eq)]
pub enum Sync {
    Scheduled,
    NotFound,
    Disabled,
    /// Seconds until another manual sync is accepted.
    TooSoon(i64),
}

/// Schedules a run now unless one was requested less than `gap_seconds` ago.
pub async fn request_sync(pool: &PgPool, project: i64, id: i64, gap_seconds: i32) -> Result<Sync> {
    let scheduled = sqlx::query!(
        "UPDATE mirrors SET next_run_at=now(),last_manual_at=now(),
        update_status=CASE WHEN locked_until>now() THEN update_status ELSE 'scheduled' END,
        updated_at=now()
        WHERE project_id=$1 AND id=$2 AND enabled
          AND (last_manual_at IS NULL OR last_manual_at<=now()-make_interval(secs=>$3))
        RETURNING id",
        project,
        id,
        f64::from(gap_seconds)
    )
    .fetch_optional(pool)
    .await?;
    if scheduled.is_some() {
        return Ok(Sync::Scheduled);
    }
    let row = sqlx::query!(
        r#"SELECT enabled,ceil(extract(epoch FROM (last_manual_at+make_interval(secs=>$3))-now()))::bigint AS wait
        FROM mirrors WHERE project_id=$1 AND id=$2"#,
        project,
        id,
        f64::from(gap_seconds)
    )
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        None => Sync::NotFound,
        Some(r) if !r.enabled => Sync::Disabled,
        Some(r) => Sync::TooSoon(r.wait.unwrap_or(1).max(1)),
    })
}

/// After a push: run the project's enabled push mirrors now.
pub async fn schedule_push(pool: &PgPool, project: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE mirrors SET next_run_at=now(),
        update_status=CASE WHEN locked_until>now() THEN update_status ELSE 'scheduled' END
        WHERE project_id=$1 AND direction='push' AND enabled",
        project
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// A claimed run.
pub struct Claimed {
    pub id: i64,
    pub run: i64,
    pub project_id: i64,
    pub direction: String,
    pub url: String,
    pub auth_method: String,
    pub credentials_enc: Option<Vec<u8>>,
    pub only_protected_branches: bool,
    pub keep_divergent_refs: bool,
    pub overwrite_diverged_branches: bool,
    pub trigger_builds: bool,
    pub created_by: i64,
}

/// Claims one due mirror whose project has no other mirror running and no import.
pub async fn claim(pool: &PgPool, lease_seconds: i32) -> Result<Option<Claimed>> {
    let mut tx = pool.begin().await?;
    let candidates = sqlx::query!(
        "SELECT m.id,m.project_id FROM mirrors m
        WHERE m.enabled AND (m.next_run_at<=now() OR m.locked_until<now())
          AND (m.locked_until IS NULL OR m.locked_until<now())
          AND EXISTS (SELECT 1 FROM projects p WHERE p.id=m.project_id
                      AND p.deleted_at IS NULL AND p.archived_at IS NULL)
        ORDER BY m.next_run_at,m.id LIMIT 10 FOR UPDATE OF m SKIP LOCKED"
    )
    .fetch_all(&mut *tx)
    .await?;
    for c in candidates {
        let free = sqlx::query_scalar!(
            r#"SELECT pg_try_advisory_xact_lock($3,($1::bigint % 2147483647)::int)
            AND NOT EXISTS (SELECT 1 FROM mirrors WHERE project_id=$1::bigint AND id<>$2 AND locked_until>now())
            AND NOT EXISTS (SELECT 1 FROM imports WHERE project_id=$1 AND status IN ('scheduled','started'))
            AS "free!""#,
            c.project_id,
            c.id,
            LOCK_CLASS
        )
        .fetch_one(&mut *tx)
        .await?;
        if !free {
            continue;
        }
        let claimed = sqlx::query_as!(
            Claimed,
            "UPDATE mirrors SET locked_until=now()+make_interval(secs=>$2),run=run+1,
            update_status='started',last_update_started_at=now(),next_run_at='infinity',updated_at=now()
            WHERE id=$1
            RETURNING id,run,project_id,direction,url,auth_method,credentials_enc,only_protected_branches,
            keep_divergent_refs,overwrite_diverged_branches,trigger_builds,created_by",
            c.id,
            f64::from(lease_seconds)
        )
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(Some(claimed));
    }
    tx.commit().await?;
    Ok(None)
}

/// Records the result of the run `run`. A failure backs off exponentially (from the
/// interval, at most a day); a push or sync request during the run keeps its earlier
/// `next_run_at`. Returns false when the claim was lost.
pub async fn finish(
    pool: &PgPool,
    id: i64,
    run: i64,
    success: bool,
    error: Option<&str>,
) -> Result<bool> {
    Ok(sqlx::query!(
        "UPDATE mirrors SET locked_until=NULL,
        update_status=CASE WHEN $3 THEN 'finished' ELSE 'failed' END,
        last_error=CASE WHEN $3 THEN NULL ELSE left($4,1024) END,
        last_update_at=now(),
        last_successful_update_at=CASE WHEN $3 THEN now() ELSE last_successful_update_at END,
        failures=CASE WHEN $3 THEN 0 ELSE least(failures+1,30) END,
        next_run_at=CASE WHEN next_run_at<'infinity' THEN next_run_at
            WHEN $3 THEN now()+make_interval(mins=>interval_minutes)
            ELSE now()+make_interval(mins=>least(interval_minutes*(1<<least(failures,6)),1440)) END,
        updated_at=now()
        WHERE id=$1 AND run=$2",
        id,
        run,
        success,
        error
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}
