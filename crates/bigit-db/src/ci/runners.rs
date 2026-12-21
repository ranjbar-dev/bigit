//! Runners, registration tokens, the job queue and job tokens.
use super::audit;
use sqlx::{PgConnection, PgPool, Result};

// ---------------------------------------------------------------------------------------
// Registration tokens.

/// Replaces the live registration token of a scope (`scope_id` is `None` for the instance).
/// `actor` is `None` when the token is minted with `bigit-admin` on the server host.
pub async fn rotate_registration(
    pool: &PgPool,
    scope_type: &str,
    scope_id: Option<i64>,
    hash: &[u8],
    prefix: &str,
    actor: impl Into<Option<i64>>,
    ttl_days: i32,
) -> Result<String> {
    let actor: Option<i64> = actor.into();
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "UPDATE ci_runner_registration_tokens SET revoked_at=now() WHERE scope_type=$1 AND scope_id IS NOT DISTINCT FROM $2 AND revoked_at IS NULL",
        scope_type,
        scope_id
    )
    .execute(&mut *tx)
    .await?;
    let expires = sqlx::query_scalar!(
        r#"INSERT INTO ci_runner_registration_tokens(scope_type,scope_id,token_hash,token_prefix,expires_at,created_by)
 VALUES($1,$2,$3,$4,now()+make_interval(days=>$6),$5)
 RETURNING to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "e!""#,
        scope_type,
        scope_id,
        hash,
        prefix,
        actor,
        ttl_days
    )
    .fetch_one(&mut *tx)
    .await?;
    audit(
        &mut tx,
        actor,
        "runner_registration_token.rotate",
        scope_type,
        scope_id.unwrap_or(0),
        serde_json::json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(expires)
}

pub struct Registration {
    pub scope_type: String,
    pub scope_id: Option<i64>,
}

pub async fn registration(pool: &PgPool, hash: &[u8]) -> Result<Option<Registration>> {
    sqlx::query_as!(
        Registration,
        "SELECT scope_type,scope_id FROM ci_runner_registration_tokens
 WHERE token_hash=$1 AND revoked_at IS NULL AND expires_at>now()",
        hash
    )
    .fetch_optional(pool)
    .await
}

// ---------------------------------------------------------------------------------------
// Runners.

pub struct NewRunner<'a> {
    pub scope_type: &'a str,
    pub scope_id: Option<i64>,
    pub description: &'a str,
    pub hash: &'a [u8],
    pub prefix: &'a str,
    pub tags: &'a [String],
    pub run_untagged: bool,
    pub executors: &'a [String],
    pub max_concurrent: i32,
    pub version: Option<&'a str>,
    pub platform: Option<&'a str>,
    pub architecture: Option<&'a str>,
    pub ip: Option<&'a str>,
}

pub async fn register(pool: &PgPool, r: &NewRunner<'_>) -> Result<i64> {
    let mut tx = pool.begin().await?;
    let id = sqlx::query_scalar!(
        "INSERT INTO ci_runners(runner_type,description,token_hash,token_prefix,tags,run_untagged,executors,
 max_concurrent,version,platform,architecture,ip_address,contacted_at)
 VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,now()) RETURNING id",
        r.scope_type,
        r.description,
        r.hash,
        r.prefix,
        r.tags,
        r.run_untagged,
        r.executors,
        r.max_concurrent,
        r.version,
        r.platform,
        r.architecture,
        r.ip
    )
    .fetch_one(&mut *tx)
    .await?;
    match r.scope_type {
        "group" => {
            sqlx::query!(
                "INSERT INTO ci_runner_scopes(runner_id,group_id) VALUES($1,$2)",
                id,
                r.scope_id
            )
            .execute(&mut *tx)
            .await?;
        }
        "project" => {
            sqlx::query!(
                "INSERT INTO ci_runner_scopes(runner_id,project_id) VALUES($1,$2)",
                id,
                r.scope_id
            )
            .execute(&mut *tx)
            .await?;
        }
        _ => {}
    }
    tx.commit().await?;
    Ok(id)
}

#[derive(Clone, Debug)]
pub struct Runner {
    pub id: i64,
    pub runner_type: String,
    pub tags: Vec<String>,
    pub run_untagged: bool,
    pub paused: bool,
    pub protected_only: bool,
    pub executors: Vec<String>,
    pub maximum_timeout_s: Option<i32>,
}

/// The runner owning `hash`; records the contact.
pub async fn authenticate(pool: &PgPool, hash: &[u8], ip: Option<&str>) -> Result<Option<Runner>> {
    sqlx::query_as!(
        Runner,
        "UPDATE ci_runners SET contacted_at=now(),ip_address=coalesce($2,ip_address) WHERE token_hash=$1
 RETURNING id,runner_type,tags,run_untagged,paused,protected_only,executors,maximum_timeout_s",
        hash,
        ip
    )
    .fetch_optional(pool)
    .await
}

pub async fn unregister(pool: &PgPool, id: i64) -> Result<()> {
    sqlx::query!("DELETE FROM ci_runners WHERE id=$1", id)
        .execute(pool)
        .await?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct RunnerView {
    pub id: i64,
    pub runner_type: String,
    pub description: String,
    pub token_prefix: String,
    pub tags: Vec<String>,
    pub run_untagged: bool,
    pub locked: bool,
    pub paused: bool,
    pub protected_only: bool,
    pub executors: Vec<String>,
    pub max_concurrent: i32,
    pub maximum_timeout_s: Option<i32>,
    pub version: Option<String>,
    pub platform: Option<String>,
    pub architecture: Option<String>,
    pub ip_address: Option<String>,
    pub contacted_at: Option<String>,
    pub created_at: String,
    pub online: bool,
    pub running_jobs: Option<i64>,
}

/// Runners available to a project (instance, its groups' and its own), or registered on
/// one scope when `exact` is set.
pub async fn list(
    pool: &PgPool,
    scope_type: &str,
    scope_id: Option<i64>,
    namespace: Option<i64>,
    after: i64,
    limit: i64,
) -> Result<Vec<RunnerView>> {
    sqlx::query_as!(
        RunnerView,
        r#"SELECT r.id,r.runner_type,r.description,r.token_prefix,r.tags,r.run_untagged,r.locked,r.paused,r.protected_only,
 r.executors,r.max_concurrent,r.maximum_timeout_s,r.version,r.platform,r.architecture,r.ip_address,
 to_char(r.contacted_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS contacted_at,
 to_char(r.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
 coalesce(r.contacted_at>now()-interval '2 hours',false) AS "online!", NULL::bigint AS running_jobs
 FROM ci_runners r WHERE r.id>$4 AND (
   ($1='instance' AND r.runner_type='instance')
   OR ($1='group' AND EXISTS (SELECT 1 FROM ci_runner_scopes s WHERE s.runner_id=r.id AND s.group_id=$2))
   OR ($1='project' AND (
        EXISTS (SELECT 1 FROM ci_runner_scopes s WHERE s.runner_id=r.id AND s.project_id=$2)
        OR r.runner_type='instance'
        OR EXISTS (SELECT 1 FROM ci_runner_scopes s WHERE s.runner_id=r.id AND s.group_id=ANY(ancestor_group_ids($3))))))
 ORDER BY r.id LIMIT $5"#,
        scope_type,
        scope_id,
        namespace,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

/// Filters of the administrator's list of every runner (GitLab `GET /runners/all`).
pub struct AllRunners<'a> {
    /// `instance`, `group` or `project`.
    pub runner_type: Option<&'a str>,
    /// `online`, `offline` or `never_contacted`.
    pub status: Option<&'a str>,
    pub paused: Option<bool>,
    /// Runners carrying every one of these tags.
    pub tags: &'a [String],
    pub after: i64,
    pub limit: i64,
}

pub async fn all(pool: &PgPool, f: &AllRunners<'_>) -> Result<Vec<RunnerView>> {
    sqlx::query_as!(
        RunnerView,
        r#"SELECT r.id,r.runner_type,r.description,r.token_prefix,r.tags,r.run_untagged,r.locked,r.paused,r.protected_only,
 r.executors,r.max_concurrent,r.maximum_timeout_s,r.version,r.platform,r.architecture,r.ip_address,
 to_char(r.contacted_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS contacted_at,
 to_char(r.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
 coalesce(r.contacted_at>now()-interval '2 hours',false) AS "online!",
 (SELECT count(*) FROM ci_jobs j WHERE j.runner_id=r.id AND j.status='running') AS "running_jobs?"
 FROM ci_runners r WHERE r.id>$1 AND ($2::text IS NULL OR r.runner_type=$2)
 AND ($3::text IS NULL
   OR ($3='online' AND r.contacted_at>now()-interval '2 hours')
   OR ($3='offline' AND r.contacted_at<=now()-interval '2 hours')
   OR ($3='never_contacted' AND r.contacted_at IS NULL))
 AND ($4::boolean IS NULL OR r.paused=$4) AND r.tags @> $5::text[]
 ORDER BY r.id LIMIT $6"#,
        f.after,
        f.runner_type,
        f.status,
        f.paused,
        f.tags,
        f.limit
    )
    .fetch_all(pool)
    .await
}

pub async fn get(pool: &PgPool, id: i64) -> Result<Option<RunnerView>> {
    sqlx::query_as!(
        RunnerView,
        r#"SELECT r.id,r.runner_type,r.description,r.token_prefix,r.tags,r.run_untagged,r.locked,r.paused,r.protected_only,
 r.executors,r.max_concurrent,r.maximum_timeout_s,r.version,r.platform,r.architecture,r.ip_address,
 to_char(r.contacted_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS contacted_at,
 to_char(r.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
 coalesce(r.contacted_at>now()-interval '2 hours',false) AS "online!", NULL::bigint AS running_jobs
 FROM ci_runners r WHERE r.id=$1"#,
        id
    )
    .fetch_optional(pool)
    .await
}

pub async fn is_admin(pool: &PgPool, user: i64) -> Result<bool> {
    Ok(sqlx::query_scalar!(
        "SELECT is_admin FROM users WHERE id=$1 AND state='active'",
        user
    )
    .fetch_optional(pool)
    .await?
    .unwrap_or(false))
}

/// Where a runner is registered: `(runner_type, group_id, project_id)`.
pub async fn owner(pool: &PgPool, id: i64) -> Result<Option<(String, Option<i64>, Option<i64>)>> {
    Ok(sqlx::query!(
        "SELECT r.runner_type,s.group_id AS \"group_id?\",s.project_id AS \"project_id?\" FROM ci_runners r
 CROSS JOIN LATERAL (SELECT s.group_id,s.project_id FROM ci_runner_scopes s WHERE s.runner_id=r.id
  UNION ALL SELECT NULL::bigint,NULL::bigint ORDER BY 2 NULLS LAST,1 NULLS LAST LIMIT 1) s WHERE r.id=$1",
        id
    )
    .fetch_optional(pool)
    .await?
    .map(|r| (r.runner_type, r.group_id, r.project_id)))
}

pub struct RunnerUpdate<'a> {
    pub description: Option<&'a str>,
    pub paused: Option<bool>,
    pub tags: Option<&'a [String]>,
    pub run_untagged: Option<bool>,
    pub protected_only: Option<bool>,
    pub maximum_timeout_s: Option<Option<i32>>,
}

pub async fn update(pool: &PgPool, id: i64, actor: i64, u: &RunnerUpdate<'_>) -> Result<()> {
    let mut tx = pool.begin().await?;
    let (set_timeout, timeout) = match u.maximum_timeout_s {
        Some(t) => (true, t),
        None => (false, None),
    };
    sqlx::query!(
        "UPDATE ci_runners SET description=coalesce($2,description),paused=coalesce($3,paused),tags=coalesce($4,tags),
 run_untagged=coalesce($5,run_untagged),protected_only=coalesce($6,protected_only),
 maximum_timeout_s=CASE WHEN $7 THEN $8 ELSE maximum_timeout_s END,updated_at=now() WHERE id=$1",
        id,
        u.description,
        u.paused,
        u.tags,
        u.run_untagged,
        u.protected_only,
        set_timeout,
        timeout
    )
    .execute(&mut *tx)
    .await?;
    audit(
        &mut tx,
        actor,
        "runner.update",
        "runner",
        id,
        serde_json::json!({}),
    )
    .await?;
    tx.commit().await
}

pub async fn delete(pool: &PgPool, id: i64, actor: i64) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query!("DELETE FROM ci_runners WHERE id=$1", id)
        .execute(&mut *tx)
        .await?;
    audit(
        &mut tx,
        actor,
        "runner.delete",
        "runner",
        id,
        serde_json::json!({}),
    )
    .await?;
    tx.commit().await
}

// ---------------------------------------------------------------------------------------
// The queue.

/// A job claimed by a runner.
#[derive(Clone, Debug)]
pub struct Picked {
    pub id: i64,
    pub pipeline_id: i64,
    pub project_id: i64,
    pub spec: serde_json::Value,
    pub protected: bool,
    pub user_id: i64,
    pub executor_kind: String,
    pub resource_group: Option<String>,
}

/// Claims the oldest pending job this runner may run (`FOR UPDATE SKIP LOCKED`): its tags
/// are a subset of the runner's (or it is untagged and the runner runs untagged jobs), its
/// project is served by the runner, its executor kind is offered, protected-only runners
/// take protected jobs only, and its resource group (if any) is free.
pub async fn pick(
    conn: &mut PgConnection,
    runner: &Runner,
    kinds: &[String],
) -> Result<Option<Picked>> {
    sqlx::query_as!(
        Picked,
        r#"SELECT j.id,j.pipeline_id,j.project_id,j.spec,j.protected,j.user_id AS "user_id!",j.executor_kind,j.resource_group
 FROM ci_jobs j JOIN projects p ON p.id=j.project_id
 WHERE j.status='pending' AND j.user_id IS NOT NULL AND p.deleted_at IS NULL AND (p.ci_enabled OR j.executor_kind='agent')
 AND j.tags <@ $2::text[] AND (cardinality(j.tags)>0 OR $3)
 AND (NOT $4 OR j.protected) AND j.executor_kind=ANY($5)
 AND ($6='instance'
   OR ($6='project' AND EXISTS (SELECT 1 FROM ci_runner_scopes s WHERE s.runner_id=$1 AND s.project_id=j.project_id))
   OR ($6='group' AND EXISTS (SELECT 1 FROM ci_runner_scopes s WHERE s.runner_id=$1 AND s.group_id=ANY(ancestor_group_ids(p.namespace_id)))))
 AND (j.resource_group IS NULL OR NOT EXISTS (SELECT 1 FROM ci_resource_locks l WHERE l.project_id=j.project_id AND l.name=j.resource_group))
 ORDER BY j.id LIMIT 1 FOR UPDATE OF j SKIP LOCKED"#,
        runner.id,
        &runner.tags,
        runner.run_untagged,
        runner.protected_only,
        kinds,
        runner.runner_type
    )
    .fetch_optional(conn)
    .await
}

/// Takes the job's resource-group lock; false if another job holds it.
pub async fn lock_resource(
    conn: &mut PgConnection,
    project: i64,
    name: &str,
    job: i64,
) -> Result<bool> {
    Ok(sqlx::query!(
        "INSERT INTO ci_resource_locks(project_id,name,job_id) VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
        project,
        name,
        job
    )
    .execute(conn)
    .await?
    .rows_affected()
        == 1)
}

/// Starts a claimed job on a runner. Returns the job's start time (RFC 3339).
pub async fn start(
    conn: &mut PgConnection,
    job: i64,
    runner: i64,
    timeout_s: i32,
) -> Result<String> {
    sqlx::query_scalar!(
        r#"UPDATE ci_jobs SET status='running',runner_id=$2,timeout_s=$3,started_at=now(),last_seen_at=now(),updated_at=now()
 WHERE id=$1 RETURNING to_char(started_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "s!""#,
        job,
        runner,
        timeout_s
    )
    .fetch_one(conn)
    .await
}

/// Issues the job token as a `repository_tokens` row of kind `job` (read-only scopes, plus
/// `write_registry` so the job can push images to its own project, PRD CI-9),
/// valid until the job's timeout plus an hour unless revoked earlier.
pub async fn issue_job_token(
    conn: &mut PgConnection,
    job: i64,
    project: i64,
    user: i64,
    hash: &[u8],
    prefix: &str,
    valid_s: i64,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO repository_tokens(project_id,user_id,kind,name,token_hash,token_prefix,scopes,job_id,expires_at)
 VALUES($1,$2,'job',$3,$4,$5,ARRAY['read_repository','read_registry','write_registry','read_package'],$6,now()+make_interval(secs=>$7::bigint))",
        project,
        user,
        format!("CI job {job}"),
        hash,
        prefix,
        job,
        valid_s
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// The job a job token belongs to. `active`: the job is still running and the token has
/// not expired, so the runner may send trace, state and artifacts, even after a cancel or
/// timeout revoked the token's git/API access (`canceling`) while after_script runs.
#[derive(Clone, Debug)]
pub struct TokenJob {
    pub job_id: i64,
    pub project_id: i64,
    pub pipeline_id: i64,
    pub status: String,
    pub protected: bool,
    pub active: bool,
    pub canceling: bool,
    pub user_id: i64,
    /// An AI job token (`ai_job`): accepted for the trace and job state only.
    pub ai: bool,
}

pub async fn job_for_token(pool: &PgPool, hash: &[u8]) -> Result<Option<TokenJob>> {
    sqlx::query_as!(
        TokenJob,
        r#"SELECT j.id AS job_id,j.project_id,j.pipeline_id,j.status,j.protected,
 (t.expires_at>now() AND j.status='running') AS "active!",(j.cancel_requested_at IS NOT NULL) AS "canceling!",t.user_id,
 (t.kind='ai_job') AS "ai!"
 FROM repository_tokens t JOIN ci_jobs j ON j.id=t.job_id
 WHERE t.token_hash=$1 AND t.kind IN ('job','ai_job')"#,
        hash
    )
    .fetch_optional(pool)
    .await
}

/// A runner heartbeat for a running job.
pub async fn seen(pool: &PgPool, job: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE ci_jobs SET last_seen_at=now() WHERE id=$1 AND status='running'",
        job
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The artifacts of a pipeline's latest jobs called `names` (dependencies).
pub struct Dependency {
    pub job_id: i64,
    pub name: String,
    pub size: Option<i64>,
}

pub async fn dependencies(
    pool: &PgPool,
    pipeline: i64,
    names: &[String],
) -> Result<Vec<Dependency>> {
    sqlx::query_as!(
        Dependency,
        r#"SELECT j.id AS job_id,j.name,
 (SELECT a.size FROM ci_job_artifacts a WHERE a.job_id=j.id AND a.kind='archive') AS "size?" FROM ci_jobs j
 WHERE j.pipeline_id=$1 AND NOT j.retried AND j.name=ANY($2) ORDER BY j.stage_position,j.id"#,
        pipeline,
        names
    )
    .fetch_all(pool)
    .await
}
