//! CI/CD persistence: pipelines, stages, jobs and their processing state.
//!
//! Processing always runs in one transaction with the pipeline row locked
//! (`lock_pipeline`), so concurrent job updates of one pipeline are serialized.
use serde_json::Value;
use sqlx::{PgConnection, PgPool, Result};

pub mod admin;
pub mod files;
pub mod mail;
pub mod reports;
pub mod runners;
pub mod settings;

/// A project as CI sees it.
#[derive(Clone, Debug)]
pub struct ProjectCi {
    pub id: i64,
    pub namespace_id: i64,
    pub name: String,
    pub path: String,
    pub full_path: String,
    pub default_branch: String,
    pub visibility: String,
    pub ci_enabled: bool,
    pub ci_config_path: String,
    pub timeout_s: i32,
    pub auto_cancel: bool,
    pub archived: bool,
    pub only_merge_if_pipeline_succeeds: bool,
    pub allow_merge_on_skipped_pipeline: bool,
    /// The names of the project's deploy jobs (empty: jobs with an environment).
    pub ai_deploy_jobs: Vec<String>,
}

pub async fn project(pool: &PgPool, id: i64) -> Result<Option<ProjectCi>> {
    sqlx::query_as!(
        ProjectCi,
        r#"SELECT id,namespace_id,name,path::text AS "path!",full_path::text AS "full_path!",
 default_branch,visibility,ci_enabled,ci_config_path,ci_default_timeout_s AS timeout_s,
 ci_auto_cancel_pending AS auto_cancel,(archived_at IS NOT NULL) AS "archived!",
 only_merge_if_pipeline_succeeds,allow_merge_on_skipped_pipeline,ai_deploy_jobs
 FROM projects WHERE id=$1 AND deleted_at IS NULL"#,
        id
    )
    .fetch_optional(pool)
    .await
}

pub async fn update_settings(
    pool: &PgPool,
    project: i64,
    actor: i64,
    config_path: &str,
    timeout_s: i32,
    auto_cancel: bool,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "UPDATE projects SET ci_config_path=$2,ci_default_timeout_s=$3,ci_auto_cancel_pending=$4,updated_at=now() WHERE id=$1",
        project,
        config_path,
        timeout_s,
        auto_cancel
    )
    .execute(&mut *tx)
    .await?;
    audit(
        &mut tx,
        actor,
        "ci_settings.update",
        "project",
        project,
        serde_json::json!({}),
    )
    .await?;
    tx.commit().await
}

/// Records an audit event. `actor` is `None` for actions taken on the server host
/// (the `bigit-admin` CLI), which have no signed-in user.
pub async fn audit(
    conn: &mut PgConnection,
    actor: impl Into<Option<i64>>,
    action: &str,
    entity_type: &str,
    entity_id: i64,
    details: Value,
) -> Result<()> {
    let actor: Option<i64> = actor.into();
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details) VALUES($1,$2,$3,$4,$5)",
        actor,
        action,
        entity_type,
        entity_id,
        details
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Whether `viewer` may read the project's pipelines (Reporter+, or any active user on an
/// internal project); used for event delivery.
pub async fn readable(pool: &PgPool, viewer: i64, project: i64) -> Result<bool> {
    sqlx::query_scalar!(
        r#"SELECT ci_project_visible($1,$2) AS "v!""#,
        viewer,
        project
    )
    .fetch_one(pool)
    .await
}

/// Active users who may read the project's pipelines, among `candidates`.
pub async fn readers(pool: &PgPool, project: i64, candidates: &[i64]) -> Result<Vec<i64>> {
    sqlx::query_scalar!(
        r#"SELECT u AS "u!" FROM unnest($2::bigint[]) u WHERE ci_project_visible(u,$1)"#,
        project,
        candidates
    )
    .fetch_all(pool)
    .await
}

/// Subscribers among `users` who may still read the pipeline or job. An agent job or AI
/// pipeline is readable only by who may see its AI task.
pub async fn event_readers(
    pool: &PgPool,
    kind: &str,
    target: i64,
    users: &[i64],
) -> Result<Vec<i64>> {
    sqlx::query_scalar!(
        r#"SELECT x.u AS "u!" FROM unnest($3::bigint[]) AS x(u) WHERE ci_target_visible(x.u,$1,$2)"#,
        kind,
        target,
        users
    )
    .fetch_all(pool)
    .await
}

/// The pipelines or jobs among `targets` that `user` may read.
pub async fn event_readable(
    pool: &PgPool,
    user: i64,
    kind: &str,
    targets: &[i64],
) -> Result<Vec<i64>> {
    sqlx::query_scalar!(
        r#"SELECT x.id AS "id!" FROM unnest($3::bigint[]) AS x(id) WHERE ci_target_visible($1,$2,x.id)"#,
        user,
        kind,
        targets
    )
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------------------
// Pipelines.

#[derive(Clone, Copy)]
pub struct NewPipeline<'a> {
    pub project_id: i64,
    pub ref_name: &'a str,
    pub tag: bool,
    pub sha: &'a str,
    pub before_sha: Option<&'a str>,
    pub source: &'a str,
    pub mr_id: Option<i64>,
    pub schedule_id: Option<i64>,
    pub user_id: i64,
    pub protected: bool,
    pub name: Option<&'a str>,
}

pub struct Created {
    pub id: i64,
    pub iid: i64,
}

pub async fn insert_pipeline(
    conn: &mut PgConnection,
    p: &NewPipeline<'_>,
    status: &str,
    yaml_errors: Option<&str>,
) -> Result<Created> {
    sqlx::query_as!(
        Created,
        r#"INSERT INTO ci_pipelines(project_id,iid,ref,tag,sha,before_sha,source,mr_id,schedule_id,user_id,
 protected,name,info,status,yaml_errors,finished_at)
 VALUES($1,next_iid('ci_pipelines',$1,NULL),$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,'{}',$12,$13,
 CASE WHEN $12 IN ('failed','skipped') THEN now() END)
 RETURNING id,iid"#,
        p.project_id,
        p.ref_name,
        p.tag,
        p.sha,
        p.before_sha,
        p.source,
        p.mr_id,
        p.schedule_id,
        p.user_id,
        p.protected,
        p.name,
        status,
        yaml_errors
    )
    .fetch_one(conn)
    .await
}

pub async fn set_pipeline_info(conn: &mut PgConnection, id: i64, info: Value) -> Result<()> {
    sqlx::query!("UPDATE ci_pipelines SET info=$2 WHERE id=$1", id, info)
        .execute(conn)
        .await?;
    Ok(())
}

/// Cancels "merge when pipeline succeeds". Returns `(project_id, user who set it)`.
pub async fn cancel_auto_merge(
    conn: &mut PgConnection,
    mr: i64,
) -> Result<Option<(i64, Option<i64>)>> {
    Ok(sqlx::query!(
        r#"WITH old AS (SELECT id,merge_user_id FROM merge_requests WHERE id=$1 AND merge_when_pipeline_succeeds FOR UPDATE)
 UPDATE merge_requests m SET merge_when_pipeline_succeeds=false,merge_user_id=NULL,updated_at=now() FROM old
 WHERE m.id=old.id RETURNING m.project_id,old.merge_user_id AS "user_id?""#,
        mr
    )
    .fetch_optional(conn)
    .await?
    .map(|r| (r.project_id, r.user_id)))
}

/// Sets "merge when pipeline succeeds" on an open merge request at `head_sha`.
pub async fn set_auto_merge(
    conn: &mut PgConnection,
    mr: i64,
    user: i64,
    head_sha: &str,
) -> Result<bool> {
    Ok(sqlx::query!(
        "UPDATE merge_requests SET merge_when_pipeline_succeeds=true,merge_user_id=$2,updated_at=now()
 WHERE id=$1 AND state='opened' AND head_sha=$3",
        mr,
        user,
        head_sha
    )
    .execute(conn)
    .await?
    .rows_affected()
        == 1)
}

/// Open merge requests waiting for a pipeline of `sha` in `project`: `(mr id, iid, user)`.
pub async fn auto_merge_waiting(
    pool: &PgPool,
    project: i64,
    sha: &str,
) -> Result<Vec<(i64, i64, i64)>> {
    Ok(sqlx::query!(
        r#"SELECT id,iid,merge_user_id AS "user_id!" FROM merge_requests WHERE project_id=$1 AND head_sha=$2
 AND state='opened' AND merge_when_pipeline_succeeds AND merge_user_id IS NOT NULL"#,
        project,
        sha
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| (r.id, r.iid, r.user_id))
    .collect())
}

pub async fn set_pipeline_variables(conn: &mut PgConnection, id: i64, sealed: &[u8]) -> Result<()> {
    sqlx::query!(
        "UPDATE ci_pipelines SET variables_enc=$2 WHERE id=$1",
        id,
        sealed
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Stage rows by position.
pub async fn insert_stages(
    conn: &mut PgConnection,
    pipeline: i64,
    names: &[String],
    positions: &[i32],
) -> Result<Vec<(i32, i64)>> {
    let rows = sqlx::query!(
        "INSERT INTO ci_stages(pipeline_id,name,position,status)
 SELECT $1,n,p,'created' FROM unnest($2::text[],$3::int[]) AS s(n,p) RETURNING position,id",
        pipeline,
        names,
        positions
    )
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().map(|r| (r.position, r.id)).collect())
}

/// Inserts jobs from a JSON array of objects with the keys `name`, `stage_id`,
/// `stage_position`, `when`, `start_in_s`, `allow_failure`, `needs` (array or null), `tags`,
/// `resource_group`, `interruptible`, `executor_kind`, `spec`. Returns `(name, id)`.
pub async fn insert_jobs(
    conn: &mut PgConnection,
    pipeline: i64,
    project: i64,
    user: i64,
    protected: bool,
    jobs: Value,
) -> Result<Vec<(String, i64)>> {
    let rows = sqlx::query!(
        r#"INSERT INTO ci_jobs(pipeline_id,project_id,stage_id,stage_position,name,status,when_,start_in_s,
 allow_failure,needs,tags,resource_group,interruptible,executor_kind,spec,protected,user_id)
 SELECT $1,$2,x.stage_id,x.stage_position,x.name,'created',x."when",x.start_in_s,x.allow_failure,
 CASE WHEN jsonb_typeof(x.needs)='array' THEN ARRAY(SELECT jsonb_array_elements_text(x.needs)) END,
 ARRAY(SELECT jsonb_array_elements_text(x.tags)),x.resource_group,x.interruptible,x.executor_kind,x.spec,$3,$4
 FROM jsonb_to_recordset($5::jsonb) AS x(name text,stage_id bigint,stage_position int,"when" text,start_in_s int,
 allow_failure boolean,needs jsonb,tags jsonb,resource_group text,interruptible boolean,executor_kind text,spec jsonb)
 RETURNING name,id"#,
        pipeline,
        project,
        protected,
        user,
        jobs
    )
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().map(|r| (r.name, r.id)).collect())
}

/// The locked pipeline row.
pub struct Locked {
    pub id: i64,
    pub project_id: i64,
    pub status: String,
    pub ref_name: String,
    pub sha: String,
    pub source: String,
    pub mr_id: Option<i64>,
    pub user_id: Option<i64>,
}

pub async fn lock_pipeline(conn: &mut PgConnection, id: i64) -> Result<Option<Locked>> {
    sqlx::query_as!(
        Locked,
        r#"SELECT id,project_id,status,ref AS ref_name,sha,source,mr_id,user_id FROM ci_pipelines WHERE id=$1 FOR UPDATE"#,
        id
    )
    .fetch_optional(conn)
    .await
}

/// The scheduling state of a current (not retried) job.
#[derive(Clone, Debug)]
pub struct JobRow {
    pub id: i64,
    pub name: String,
    pub stage_position: i32,
    pub status: String,
    pub allow_failure: bool,
    pub when_: String,
    pub start_in_s: Option<i32>,
    pub needs: Option<Vec<String>>,
    pub interruptible: bool,
}

pub async fn current_jobs(conn: &mut PgConnection, pipeline: i64) -> Result<Vec<JobRow>> {
    sqlx::query_as!(
        JobRow,
        "SELECT id,name,stage_position,status,allow_failure,when_,start_in_s,needs,interruptible
 FROM ci_jobs WHERE pipeline_id=$1 AND NOT retried ORDER BY stage_position,id",
        pipeline
    )
    .fetch_all(conn)
    .await
}

/// Applies job status changes. `run_in` is the delay in seconds for `scheduled` jobs.
/// Leaving `running` ends the job (finished_at) and leaving any state for `pending`
/// records the queue time. Returns the ids that changed.
pub async fn apply(
    conn: &mut PgConnection,
    ids: &[i64],
    statuses: &[String],
    run_in: &[Option<i64>],
) -> Result<Vec<i64>> {
    sqlx::query_scalar!(
        r#"UPDATE ci_jobs j SET status=t.s,updated_at=now(),
 queued_at=CASE WHEN t.s='pending' THEN now() ELSE j.queued_at END,
 run_at=CASE WHEN t.s='scheduled' THEN now()+make_interval(secs=>coalesce(t.r,0)) ELSE NULL END,
 finished_at=CASE WHEN t.s IN ('success','failed','canceled','skipped') THEN coalesce(j.finished_at,now()) ELSE NULL END
 FROM unnest($1::bigint[],$2::text[],$3::bigint[]) AS t(i,s,r) WHERE j.id=t.i AND j.status<>t.s RETURNING j.id"#,
        ids,
        statuses,
        run_in as &[Option<i64>]
    )
    .fetch_all(conn)
    .await
}

pub async fn set_stages(
    conn: &mut PgConnection,
    pipeline: i64,
    positions: &[i32],
    statuses: &[String],
    warnings: &[bool],
) -> Result<()> {
    sqlx::query!(
        "UPDATE ci_stages s SET status=t.st,warnings=t.w,updated_at=now()
 FROM unnest($2::int[],$3::text[],$4::bool[]) AS t(p,st,w)
 WHERE s.pipeline_id=$1 AND s.position=t.p AND (s.status<>t.st OR s.warnings<>t.w)",
        pipeline,
        positions,
        statuses,
        warnings
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Sets the pipeline status and timing. Returns the previous status.
pub async fn set_pipeline_status(
    conn: &mut PgConnection,
    id: i64,
    status: &str,
    warnings: bool,
) -> Result<String> {
    sqlx::query_scalar!(
        r#"WITH old AS (SELECT status FROM ci_pipelines WHERE id=$1)
 UPDATE ci_pipelines p SET status=$2,warnings=$3,updated_at=now(),
 started_at=coalesce(p.started_at,(SELECT min(started_at) FROM ci_jobs WHERE pipeline_id=$1)),
 finished_at=CASE WHEN $2 IN ('success','failed','canceled','skipped') THEN coalesce(p.finished_at,now()) END,
 duration_s=CASE WHEN $2 IN ('success','failed','canceled','skipped') THEN
   (SELECT sum(extract(epoch FROM finished_at-started_at))::int FROM ci_jobs WHERE pipeline_id=$1 AND NOT retried AND started_at IS NOT NULL AND finished_at IS NOT NULL) END
 FROM old WHERE p.id=$1 RETURNING old.status AS "old!""#,
        id,
        status,
        warnings
    )
    .fetch_one(conn)
    .await
}

/// Clones a job for a retry (the original is flagged `retried`). Returns the new id.
pub async fn clone_job(conn: &mut PgConnection, id: i64, user: i64, auto: bool) -> Result<i64> {
    let new = sqlx::query_scalar!(
        "INSERT INTO ci_jobs(pipeline_id,project_id,stage_id,stage_position,name,status,when_,start_in_s,
 allow_failure,retried_from_id,auto_retries,needs,tags,resource_group,interruptible,executor_kind,spec,protected,user_id)
 SELECT pipeline_id,project_id,stage_id,stage_position,name,'created',when_,start_in_s,
 (spec->>'allow_failure')::boolean,id,CASE WHEN $3 THEN auto_retries+1 ELSE auto_retries END,needs,tags,resource_group,
 interruptible,executor_kind,spec,protected,$2 FROM ci_jobs WHERE id=$1 RETURNING id",
        id,
        user,
        auto
    )
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query!(
        "UPDATE ci_jobs SET retried=true,updated_at=now() WHERE id=$1",
        id
    )
    .execute(conn)
    .await?;
    Ok(new)
}

/// Resets jobs to `created` (dependents of a retried or played job).
pub async fn reset(conn: &mut PgConnection, ids: &[i64]) -> Result<()> {
    sqlx::query!(
        "UPDATE ci_jobs SET status='created',finished_at=NULL,updated_at=now() WHERE id=ANY($1) AND NOT retried",
        ids
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Ends a job: the job token is revoked and its resource-group lock released.
pub async fn release(conn: &mut PgConnection, job: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE repository_tokens SET revoked_at=now(),updated_at=now() WHERE job_id=$1 AND revoked_at IS NULL",
        job
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!("DELETE FROM ci_resource_locks WHERE job_id=$1", job)
        .execute(conn)
        .await?;
    Ok(())
}

/// Records how a job finished (status changes go through [`apply`]).
pub async fn set_result(
    conn: &mut PgConnection,
    job: i64,
    failure_reason: Option<&str>,
    exit_code: Option<i32>,
    allow_failure: bool,
    checksum: Option<&str>,
) -> Result<()> {
    sqlx::query!(
        "UPDATE ci_jobs SET failure_reason=$2,exit_code=$3,allow_failure=$4,trace_checksum=coalesce($5,trace_checksum) WHERE id=$1",
        job,
        failure_reason,
        exit_code,
        allow_failure,
        checksum
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// The job facts that runner-side updates and UI actions need, locked.
#[derive(Clone, Debug)]
pub struct JobLock {
    pub id: i64,
    pub pipeline_id: i64,
    pub project_id: i64,
    pub status: String,
    pub retried: bool,
    pub auto_retries: i16,
    pub spec: Value,
    pub protected: bool,
    pub user_id: Option<i64>,
    pub when_: String,
    pub trace_size: i64,
    pub cancel_reason: Option<String>,
    pub allow_failure: bool,
}

pub async fn job_for_update(conn: &mut PgConnection, id: i64) -> Result<Option<JobLock>> {
    sqlx::query_as!(
        JobLock,
        "SELECT id,pipeline_id,project_id,status,retried,auto_retries,spec,protected,user_id,when_,trace_size,
 cancel_reason,allow_failure FROM ci_jobs WHERE id=$1 FOR UPDATE",
        id
    )
    .fetch_optional(conn)
    .await
}

/// The user a played job runs as.
pub async fn set_job_user(conn: &mut PgConnection, job: i64, user: i64) -> Result<()> {
    sqlx::query!("UPDATE ci_jobs SET user_id=$2 WHERE id=$1", job, user)
        .execute(conn)
        .await?;
    Ok(())
}

pub struct Basics {
    pub project_id: i64,
    pub sha: String,
    pub ref_name: String,
    pub status: String,
    pub user_id: Option<i64>,
    pub mr_id: Option<i64>,
}

pub async fn pipeline_basics(pool: &PgPool, id: i64) -> Result<Option<Basics>> {
    sqlx::query_as!(
        Basics,
        "SELECT project_id,sha,ref AS ref_name,status,user_id,mr_id FROM ci_pipelines WHERE id=$1",
        id
    )
    .fetch_optional(pool)
    .await
}

/// The status of the newest pipeline before `before` that ended `success` or `failed` on
/// the same ref and merge request (GitLab's per-ref status, for "fixed pipeline").
pub async fn previous_finished(
    pool: &PgPool,
    project: i64,
    ref_name: &str,
    mr_id: Option<i64>,
    before: i64,
) -> Result<Option<String>> {
    sqlx::query_scalar!(
        "SELECT status FROM ci_pipelines WHERE project_id=$1 AND ref=$2 AND mr_id IS NOT DISTINCT FROM $3
 AND id<$4 AND status IN ('success','failed') AND source<>'ai' ORDER BY id DESC LIMIT 1",
        project,
        ref_name,
        mr_id,
        before
    )
    .fetch_optional(pool)
    .await
}

pub async fn job_pipeline(pool: &PgPool, job: i64) -> Result<Option<i64>> {
    sqlx::query_scalar!("SELECT pipeline_id FROM ci_jobs WHERE id=$1", job)
        .fetch_optional(pool)
        .await
}

/// Older active pipelines of the same ref and source (auto-cancel candidates).
pub async fn superseded(
    pool: &PgPool,
    project: i64,
    ref_name: &str,
    newer_than: i64,
) -> Result<Vec<i64>> {
    sqlx::query_scalar!(
        "SELECT id FROM ci_pipelines WHERE project_id=$1 AND ref=$2 AND id<$3 AND source IN ('push','merge_request_event')
 AND status IN ('created','pending','running','manual','scheduled') ORDER BY id LIMIT 20",
        project,
        ref_name,
        newer_than
    )
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------------------
// Reads for the UI.

#[derive(Clone, Debug)]
pub struct Pipeline {
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
    pub ref_name: String,
    pub tag: bool,
    pub sha: String,
    pub before_sha: Option<String>,
    pub source: String,
    pub status: String,
    pub warnings: bool,
    pub protected: bool,
    pub name: Option<String>,
    pub yaml_errors: Option<String>,
    pub mr_id: Option<i64>,
    pub mr_iid: Option<i64>,
    pub schedule_id: Option<i64>,
    pub user_id: Option<i64>,
    pub username: Option<String>,
    pub user_name: Option<String>,
    pub user_avatar_path: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub duration_s: Option<i32>,
    /// Seconds from creation to the first job starting.
    pub queued_duration_s: Option<i32>,
    /// Average coverage of the current jobs that report one.
    pub coverage: Option<f64>,
    pub info: Value,
    pub variables_enc: Option<Vec<u8>>,
}

pub async fn pipeline(pool: &PgPool, project: i64, id: i64) -> Result<Option<Pipeline>> {
    sqlx::query_as!(
        Pipeline,
        r#"SELECT p.id,p.iid,p.project_id,p.ref AS ref_name,p.tag,p.sha,p.before_sha,p.source,p.status,p.warnings,
 p.protected,p.name,p.yaml_errors,p.mr_id,(SELECT m.iid FROM merge_requests m WHERE m.id=p.mr_id) AS "mr_iid?",
 p.schedule_id,p.user_id,(SELECT u.username::text FROM users u WHERE u.id=p.user_id) AS "username?",
 (SELECT u.name FROM users u WHERE u.id=p.user_id) AS "user_name?",
 (SELECT u.avatar_path FROM users u WHERE u.id=p.user_id) AS "user_avatar_path?",
 to_char(p.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
 to_char(p.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
 to_char(p.started_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS started_at,
 to_char(p.finished_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS finished_at,
 p.duration_s,extract(epoch FROM p.started_at-p.created_at)::int AS queued_duration_s,
 (SELECT avg(c.coverage)::float8 FROM ci_jobs c WHERE c.pipeline_id=p.id AND NOT c.retried AND c.coverage IS NOT NULL) AS coverage,
 p.info,p.variables_enc
 FROM ci_pipelines p
 WHERE p.project_id=$1 AND p.id=$2 AND p.source<>'ai'"#,
        project,
        id
    )
    .fetch_optional(pool)
    .await
}

pub struct PipelineFilter<'a> {
    pub status: Option<&'a str>,
    pub ref_name: Option<&'a str>,
    pub sha: Option<&'a str>,
    pub source: Option<&'a str>,
    pub mr_id: Option<i64>,
    /// The triggering user's username (GitLab's `username` filter).
    pub username: Option<&'a str>,
    pub before: i64,
    pub limit: i64,
}

/// Newest first, keyset on id.
pub async fn pipelines(
    pool: &PgPool,
    project: i64,
    f: &PipelineFilter<'_>,
) -> Result<Vec<Pipeline>> {
    sqlx::query_as!(
        Pipeline,
        r#"SELECT p.id,p.iid,p.project_id,p.ref AS ref_name,p.tag,p.sha,p.before_sha,p.source,p.status,p.warnings,
 p.protected,p.name,p.yaml_errors,p.mr_id,(SELECT m.iid FROM merge_requests m WHERE m.id=p.mr_id) AS "mr_iid?",
 p.schedule_id,p.user_id,(SELECT u.username::text FROM users u WHERE u.id=p.user_id) AS "username?",
 (SELECT u.name FROM users u WHERE u.id=p.user_id) AS "user_name?",
 (SELECT u.avatar_path FROM users u WHERE u.id=p.user_id) AS "user_avatar_path?",
 to_char(p.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
 to_char(p.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
 to_char(p.started_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS started_at,
 to_char(p.finished_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS finished_at,
 p.duration_s,extract(epoch FROM p.started_at-p.created_at)::int AS queued_duration_s,
 (SELECT avg(c.coverage)::float8 FROM ci_jobs c WHERE c.pipeline_id=p.id AND NOT c.retried AND c.coverage IS NOT NULL) AS coverage,
 p.info,NULL::bytea AS variables_enc
 FROM ci_pipelines p
 WHERE p.project_id=$1 AND p.id<$2 AND p.source<>'ai' AND ($3::text IS NULL OR p.status=$3) AND ($4::text IS NULL OR p.ref=$4)
 AND ($5::text IS NULL OR p.sha=$5) AND ($6::text IS NULL OR p.source=$6) AND ($7::bigint IS NULL OR p.mr_id=$7)
 AND ($9::text IS NULL OR p.user_id=(SELECT u.id FROM users u WHERE u.username=$9::text::citext))
 ORDER BY p.id DESC LIMIT $8"#,
        project,
        f.before,
        f.status,
        f.ref_name,
        f.sha,
        f.source,
        f.mr_id,
        f.limit,
        f.username
    )
    .fetch_all(pool)
    .await
}

pub struct StageRow {
    pub name: String,
    pub position: i32,
    pub status: String,
    /// It passed, but an `allow_failure` job failed in it.
    pub warnings: bool,
}

pub async fn stages(pool: &PgPool, pipeline: i64) -> Result<Vec<StageRow>> {
    sqlx::query_as!(
        StageRow,
        "SELECT name,position,status,warnings FROM ci_stages WHERE pipeline_id=$1 ORDER BY position",
        pipeline
    )
    .fetch_all(pool)
    .await
}

/// The stages of several pipelines in one query (pipeline lists), by position.
pub async fn stages_of(pool: &PgPool, pipelines: &[i64]) -> Result<Vec<(i64, StageRow)>> {
    Ok(sqlx::query!(
        "SELECT pipeline_id,name,position,status,warnings FROM ci_stages WHERE pipeline_id=ANY($1)
         ORDER BY pipeline_id,position",
        pipelines
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| {
        (
            r.pipeline_id,
            StageRow {
                name: r.name,
                position: r.position,
                status: r.status,
                warnings: r.warnings,
            },
        )
    })
    .collect())
}

/// The newest pipeline of a ref (badges, branch status).
pub async fn latest_for_ref(
    pool: &PgPool,
    project: i64,
    ref_name: &str,
) -> Result<Option<(i64, String)>> {
    Ok(sqlx::query!(
        "SELECT id,status FROM ci_pipelines WHERE project_id=$1 AND ref=$2 AND source<>'ai' ORDER BY id DESC LIMIT 1",
        project,
        ref_name
    )
    .fetch_optional(pool)
    .await?
    .map(|r| (r.id, r.status)))
}

pub struct ProjectPipeline {
    pub project_id: i64,
    pub id: i64,
    pub status: String,
    pub warnings: bool,
}

/// The newest default-branch pipeline of each listed project (its status icon), one probe
/// of `ci_pipelines_by_ref` per project. Projects whose pipelines `viewer` cannot read, or
/// without a pipeline, are left out.
pub async fn latest_for_projects(
    pool: &PgPool,
    viewer: i64,
    projects: &[i64],
) -> Result<Vec<ProjectPipeline>> {
    sqlx::query_as!(
        ProjectPipeline,
        r#"SELECT p.id AS project_id,c.id,c.status,c.warnings FROM projects p
 CROSS JOIN LATERAL (SELECT x.id,x.status,x.warnings FROM ci_pipelines x
  WHERE x.project_id=p.id AND x.ref=p.default_branch AND NOT x.tag AND x.source<>'ai'
  ORDER BY x.id DESC LIMIT 1) c
 WHERE p.id=ANY($2) AND ci_project_visible($1,p.id)"#,
        viewer,
        projects
    )
    .fetch_all(pool)
    .await
}

/// The newest pipeline for a merge request's head commit.
pub async fn latest_for_sha(
    pool: &PgPool,
    project: i64,
    sha: &str,
    ref_name: &str,
    mr_id: i64,
) -> Result<Option<(i64, String)>> {
    Ok(sqlx::query!(
        "SELECT id,status FROM ci_pipelines WHERE project_id=$1 AND sha=$2 AND (ref=$3 OR mr_id=$4) AND source<>'ai'
 ORDER BY id DESC LIMIT 1",
        project,
        sha,
        ref_name,
        mr_id
    )
    .fetch_optional(pool)
    .await?
    .map(|r| (r.id, r.status)))
}

pub async fn delete_pipeline(pool: &PgPool, project: i64, id: i64, actor: i64) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let gone = sqlx::query!(
        "DELETE FROM ci_pipelines WHERE project_id=$1 AND id=$2 AND status NOT IN ('pending','running') AND source<>'ai'",
        project,
        id
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if gone {
        audit(
            &mut tx,
            actor,
            "pipeline.delete",
            "project",
            project,
            serde_json::json!({"pipeline_id":id}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(gone)
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: i64,
    pub pipeline_id: i64,
    pub project_id: i64,
    pub name: String,
    pub stage: String,
    pub stage_position: i32,
    pub status: String,
    pub when_: String,
    pub allow_failure: bool,
    pub retried: bool,
    pub retried_from_id: Option<i64>,
    pub needs: Option<Vec<String>>,
    pub tags: Vec<String>,
    pub protected: bool,
    pub runner_id: Option<i64>,
    pub runner_description: Option<String>,
    pub runner_tags: Option<Vec<String>>,
    pub user_id: Option<i64>,
    pub username: Option<String>,
    pub user_name: Option<String>,
    pub user_avatar_path: Option<String>,
    pub failure_reason: Option<String>,
    pub exit_code: Option<i32>,
    pub coverage: Option<f64>,
    pub trace_size: i64,
    pub erased: bool,
    pub created_at: String,
    pub queued_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub run_at: Option<String>,
    pub duration_s: Option<f64>,
    pub ref_name: String,
    pub sha: String,
    pub pipeline_iid: i64,
    pub artifact_size: Option<i64>,
    pub artifact_expire_at: Option<String>,
    pub timeout_s: Option<i32>,
    /// Seconds between queueing and starting.
    pub queued_duration_s: Option<f64>,
    /// Size and expiry of the job's JUnit report artifact.
    pub junit_size: Option<i64>,
    pub junit_expire_at: Option<String>,
}

pub async fn jobs(
    pool: &PgPool,
    project: i64,
    pipeline: i64,
    include_retried: bool,
) -> Result<Vec<Job>> {
    sqlx::query_as!(
        Job,
        r#"SELECT j.id,j.pipeline_id,j.project_id,j.name,s.name AS stage,j.stage_position,j.status,j.when_,j.allow_failure,
 j.retried,j.retried_from_id,j.needs,j.tags,j.protected,j.runner_id,
 (SELECT r.description FROM ci_runners r WHERE r.id=j.runner_id) AS "runner_description?",
 (SELECT r.tags FROM ci_runners r WHERE r.id=j.runner_id) AS "runner_tags?",j.user_id,
 (SELECT u.username::text FROM users u WHERE u.id=j.user_id) AS "username?",
 (SELECT u.name FROM users u WHERE u.id=j.user_id) AS "user_name?",
 (SELECT u.avatar_path FROM users u WHERE u.id=j.user_id) AS "user_avatar_path?",
 j.failure_reason,j.exit_code,j.coverage::float8 AS coverage,j.trace_size,(j.erased_at IS NOT NULL) AS "erased!",
 to_char(j.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
 to_char(j.queued_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS queued_at,
 to_char(j.started_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS started_at,
 to_char(j.finished_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS finished_at,
 to_char(j.run_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS run_at,
 extract(epoch FROM coalesce(j.finished_at,now())-j.started_at)::float8 AS duration_s,
 p.ref AS ref_name,p.sha,p.iid AS pipeline_iid,
 (SELECT a.size FROM ci_job_artifacts a WHERE a.job_id=j.id AND a.kind='archive') AS "artifact_size?",
 (SELECT to_char(a.expire_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') FROM ci_job_artifacts a
  WHERE a.job_id=j.id AND a.kind='archive') AS artifact_expire_at,j.timeout_s,
 extract(epoch FROM coalesce(j.started_at,now())-j.queued_at)::float8 AS queued_duration_s,
 (SELECT a.size FROM ci_job_artifacts a WHERE a.job_id=j.id AND a.kind='junit') AS "junit_size?",
 (SELECT to_char(a.expire_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') FROM ci_job_artifacts a
  WHERE a.job_id=j.id AND a.kind='junit') AS junit_expire_at
 FROM ci_jobs j JOIN ci_stages s ON s.id=j.stage_id JOIN ci_pipelines p ON p.id=j.pipeline_id
 WHERE j.project_id=$1 AND j.pipeline_id=$2 AND j.executor_kind<>'agent' AND ($3 OR NOT j.retried) ORDER BY j.stage_position,j.id"#,
        project,
        pipeline,
        include_retried
    )
    .fetch_all(pool)
    .await
}

/// A project's jobs, newest first (keyset on id): every pipeline except AI ones, retried
/// jobs included (GitLab's project jobs list). `statuses` empty means any status;
/// `artifacts_only` keeps the jobs whose artifact archive still exists.
pub async fn project_jobs(
    pool: &PgPool,
    project: i64,
    statuses: &[String],
    artifacts_only: bool,
    before: i64,
    limit: i64,
) -> Result<Vec<Job>> {
    sqlx::query_as!(
        Job,
        r#"SELECT j.id,j.pipeline_id,j.project_id,j.name,s.name AS stage,j.stage_position,j.status,j.when_,j.allow_failure,
 j.retried,j.retried_from_id,j.needs,j.tags,j.protected,j.runner_id,
 (SELECT r.description FROM ci_runners r WHERE r.id=j.runner_id) AS "runner_description?",
 (SELECT r.tags FROM ci_runners r WHERE r.id=j.runner_id) AS "runner_tags?",j.user_id,
 (SELECT u.username::text FROM users u WHERE u.id=j.user_id) AS "username?",
 (SELECT u.name FROM users u WHERE u.id=j.user_id) AS "user_name?",
 (SELECT u.avatar_path FROM users u WHERE u.id=j.user_id) AS "user_avatar_path?",
 j.failure_reason,j.exit_code,j.coverage::float8 AS coverage,j.trace_size,(j.erased_at IS NOT NULL) AS "erased!",
 to_char(j.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
 to_char(j.queued_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS queued_at,
 to_char(j.started_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS started_at,
 to_char(j.finished_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS finished_at,
 to_char(j.run_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS run_at,
 extract(epoch FROM coalesce(j.finished_at,now())-j.started_at)::float8 AS duration_s,
 p.ref AS ref_name,p.sha,p.iid AS pipeline_iid,
 (SELECT a.size FROM ci_job_artifacts a WHERE a.job_id=j.id AND a.kind='archive') AS "artifact_size?",
 (SELECT to_char(a.expire_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') FROM ci_job_artifacts a
  WHERE a.job_id=j.id AND a.kind='archive') AS artifact_expire_at,j.timeout_s,
 extract(epoch FROM coalesce(j.started_at,now())-j.queued_at)::float8 AS queued_duration_s,
 (SELECT a.size FROM ci_job_artifacts a WHERE a.job_id=j.id AND a.kind='junit') AS "junit_size?",
 (SELECT to_char(a.expire_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') FROM ci_job_artifacts a
  WHERE a.job_id=j.id AND a.kind='junit') AS junit_expire_at
 FROM ci_jobs j JOIN ci_stages s ON s.id=j.stage_id JOIN ci_pipelines p ON p.id=j.pipeline_id
 WHERE j.project_id=$1 AND j.id<$2 AND j.executor_kind<>'agent' AND p.source<>'ai'
 AND (cardinality($3::text[])=0 OR j.status=ANY($3))
 AND (NOT $4 OR EXISTS(SELECT 1 FROM ci_job_artifacts a WHERE a.job_id=j.id AND a.kind='archive'))
 ORDER BY j.id DESC LIMIT $5"#,
        project,
        before,
        statuses,
        artifacts_only,
        limit
    )
    .fetch_all(pool)
    .await
}

pub async fn job(pool: &PgPool, project: i64, id: i64) -> Result<Option<Job>> {
    sqlx::query_as!(
        Job,
        r#"SELECT j.id,j.pipeline_id,j.project_id,j.name,s.name AS stage,j.stage_position,j.status,j.when_,j.allow_failure,
 j.retried,j.retried_from_id,j.needs,j.tags,j.protected,j.runner_id,
 (SELECT r.description FROM ci_runners r WHERE r.id=j.runner_id) AS "runner_description?",
 (SELECT r.tags FROM ci_runners r WHERE r.id=j.runner_id) AS "runner_tags?",j.user_id,
 (SELECT u.username::text FROM users u WHERE u.id=j.user_id) AS "username?",
 (SELECT u.name FROM users u WHERE u.id=j.user_id) AS "user_name?",
 (SELECT u.avatar_path FROM users u WHERE u.id=j.user_id) AS "user_avatar_path?",
 j.failure_reason,j.exit_code,j.coverage::float8 AS coverage,j.trace_size,(j.erased_at IS NOT NULL) AS "erased!",
 to_char(j.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
 to_char(j.queued_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS queued_at,
 to_char(j.started_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS started_at,
 to_char(j.finished_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS finished_at,
 to_char(j.run_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS run_at,
 extract(epoch FROM coalesce(j.finished_at,now())-j.started_at)::float8 AS duration_s,
 p.ref AS ref_name,p.sha,p.iid AS pipeline_iid,
 (SELECT a.size FROM ci_job_artifacts a WHERE a.job_id=j.id AND a.kind='archive') AS "artifact_size?",
 (SELECT to_char(a.expire_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') FROM ci_job_artifacts a
  WHERE a.job_id=j.id AND a.kind='archive') AS artifact_expire_at,j.timeout_s,
 extract(epoch FROM coalesce(j.started_at,now())-j.queued_at)::float8 AS queued_duration_s,
 (SELECT a.size FROM ci_job_artifacts a WHERE a.job_id=j.id AND a.kind='junit') AS "junit_size?",
 (SELECT to_char(a.expire_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') FROM ci_job_artifacts a
  WHERE a.job_id=j.id AND a.kind='junit') AS junit_expire_at
 FROM ci_jobs j JOIN ci_stages s ON s.id=j.stage_id JOIN ci_pipelines p ON p.id=j.pipeline_id
 WHERE j.project_id=$1 AND j.id=$2 AND j.executor_kind<>'agent'"#,
        project,
        id
    )
    .fetch_optional(pool)
    .await
}

/// Stores the coverage parsed from a finished job's log (0–100).
pub async fn set_coverage(pool: &PgPool, job: i64, value: f64) -> Result<()> {
    sqlx::query!(
        "UPDATE ci_jobs SET coverage=round($2::float8::numeric,2) WHERE id=$1",
        job,
        value
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Erase a finished job's trace and artifacts. Returns false if the job is not finished.
pub async fn erase(pool: &PgPool, project: i64, job: i64, actor: i64) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query!(
        "UPDATE ci_jobs SET erased_at=now(),trace_size=0,updated_at=now() WHERE project_id=$1 AND id=$2
 AND executor_kind<>'agent' AND status IN ('success','failed','canceled','skipped') RETURNING id",
        project,
        job
    )
    .fetch_optional(&mut *tx)
    .await?
    .is_some();
    if done {
        sqlx::query!("DELETE FROM ci_job_trace_chunks WHERE job_id=$1", job)
            .execute(&mut *tx)
            .await?;
        sqlx::query!("DELETE FROM ci_job_artifacts WHERE job_id=$1", job)
            .execute(&mut *tx)
            .await?;
        audit(
            &mut tx,
            actor,
            "job.erase",
            "project",
            project,
            serde_json::json!({"job_id":job}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(done)
}

// ---------------------------------------------------------------------------------------
// Creation requests (outbox).

pub struct Request {
    pub id: i64,
    pub project_id: i64,
    pub ref_name: String,
    pub tag: bool,
    pub sha: String,
    pub before_sha: Option<String>,
    pub source: String,
    pub mr_id: i64,
    pub user_id: i64,
    /// `git push -o ci.skip`.
    pub skip: bool,
    /// The pipeline's deploy jobs wait for a person (an AI chat commit).
    pub hold_deploy: bool,
    /// Sealed `ci.variable` push options.
    pub variables_enc: Option<Vec<u8>>,
}

pub struct NewRequest<'a> {
    pub project_id: i64,
    pub ref_name: &'a str,
    pub tag: bool,
    pub sha: &'a str,
    pub before_sha: Option<&'a str>,
    pub source: &'a str,
    pub mr_id: i64,
    pub user_id: i64,
    pub skip: bool,
    /// The pipeline's deploy jobs wait for a person (an AI chat commit).
    pub hold_deploy: bool,
}

/// Queues creation requests; duplicates of (project, sha, ref, source, mr) are ignored.
/// Returns the ids of the requests queued now. Run it in a transaction when the requests
/// get variables ([`set_request_variables`]) so none is claimed without them.
pub async fn enqueue(conn: &mut PgConnection, reqs: &[NewRequest<'_>]) -> Result<Vec<i64>> {
    let mut queued = Vec::new();
    for r in reqs {
        if let Some(id) = sqlx::query_scalar!(
            "INSERT INTO ci_pipeline_requests(project_id,ref,tag,sha,before_sha,source,mr_id,user_id,skip,hold_deploy)
 VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) ON CONFLICT DO NOTHING RETURNING id",
            r.project_id,
            r.ref_name,
            r.tag,
            r.sha,
            r.before_sha,
            r.source,
            r.mr_id,
            r.user_id,
            r.skip,
            r.hold_deploy
        )
        .fetch_optional(&mut *conn)
        .await?
        {
            queued.push(id);
        }
    }
    Ok(queued)
}

/// Stores the sealed `ci.variable` push options of a queued request.
pub async fn set_request_variables(conn: &mut PgConnection, id: i64, sealed: &[u8]) -> Result<()> {
    sqlx::query!(
        "UPDATE ci_pipeline_requests SET variables_enc=$2 WHERE id=$1 AND state='queued'",
        id,
        sealed
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Claims due requests for five minutes.
pub async fn claim_requests(pool: &PgPool, limit: i64) -> Result<Vec<Request>> {
    sqlx::query_as!(
        Request,
        r#"UPDATE ci_pipeline_requests r SET locked_until=now()+interval '5 minutes',attempts=attempts+1,updated_at=now()
 WHERE r.id IN (SELECT id FROM ci_pipeline_requests WHERE state='queued' AND (locked_until IS NULL OR locked_until<now())
 ORDER BY id LIMIT $1 FOR UPDATE SKIP LOCKED)
 RETURNING r.id,r.project_id,r.ref AS ref_name,r.tag,r.sha,r.before_sha,r.source,r.mr_id,r.user_id,r.skip,r.hold_deploy,r.variables_enc"#,
        limit
    )
    .fetch_all(pool)
    .await
}

/// Marks a request done (also after too many attempts).
pub async fn finish_request(
    pool: &PgPool,
    id: i64,
    pipeline: Option<i64>,
    done: bool,
) -> Result<()> {
    sqlx::query!(
        "UPDATE ci_pipeline_requests SET state=CASE WHEN $3 OR attempts>=5 THEN 'done' ELSE 'queued' END,
 variables_enc=CASE WHEN $3 OR attempts>=5 THEN NULL ELSE variables_enc END,
 pipeline_id=$2,locked_until=CASE WHEN $3 THEN NULL ELSE now()+interval '1 minute' END,updated_at=now() WHERE id=$1",
        id,
        pipeline,
        done
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Requests older than a week are dropped.
pub async fn prune_requests(pool: &PgPool) -> Result<u64> {
    Ok(sqlx::query!(
        "DELETE FROM ci_pipeline_requests WHERE id IN (SELECT id FROM ci_pipeline_requests
 WHERE state='done' AND updated_at<now()-interval '7 days' LIMIT 1000)"
    )
    .execute(pool)
    .await?
    .rows_affected())
}

/// Open merge requests whose source branch is `branch` (for MR pipelines on push).
pub async fn open_mrs_for_branch(pool: &PgPool, project: i64, branch: &str) -> Result<Vec<i64>> {
    sqlx::query_scalar!(
        "SELECT id FROM merge_requests WHERE source_project_id=$1 AND project_id=$1 AND source_branch=$2 AND state='opened' LIMIT 20",
        project,
        branch
    )
    .fetch_all(pool)
    .await
}

pub struct MrInfo {
    pub id: i64,
    pub iid: i64,
    pub title: String,
    pub source_branch: String,
    pub target_branch: String,
    pub base_sha: String,
    pub head_sha: String,
    pub state: String,
    pub labels: Vec<String>,
}

pub async fn mr_info(pool: &PgPool, project: i64, id: i64) -> Result<Option<MrInfo>> {
    sqlx::query_as!(
        MrInfo,
        r#"SELECT m.id,m.iid,m.title,m.source_branch,m.target_branch,m.base_sha,m.head_sha,m.state,
 ARRAY(SELECT l.title FROM labels_links ll JOIN labels l ON l.id=ll.label_id
       WHERE ll.target_type='mr' AND ll.target_id=m.id ORDER BY l.title) AS "labels!"
 FROM merge_requests m WHERE m.project_id=$1 AND m.id=$2"#,
        project,
        id
    )
    .fetch_optional(pool)
    .await
}

// ---------------------------------------------------------------------------------------
// Periodic maintenance.

/// Delayed jobs whose time has come: their pipelines (ids) to process after the jobs
/// were made pending.
pub async fn due_delayed(pool: &PgPool, limit: i64) -> Result<Vec<i64>> {
    sqlx::query_scalar!(
        r#"WITH due AS (SELECT id FROM ci_jobs WHERE status='scheduled' AND run_at<=now() ORDER BY run_at LIMIT $1 FOR UPDATE SKIP LOCKED)
 UPDATE ci_jobs j SET status='pending',queued_at=now(),run_at=NULL,updated_at=now() FROM due WHERE j.id=due.id
 RETURNING j.pipeline_id"#,
        limit
    )
    .fetch_all(pool)
    .await
}

/// Asks the runner to stop a running job (`canceled` by a user, or `timeout`). The job
/// token loses git and API access at once; the runner keeps trace/state access until it
/// reports the final state.
pub async fn request_cancel(conn: &mut PgConnection, job: i64, reason: &str) -> Result<bool> {
    let changed = sqlx::query!(
        "UPDATE ci_jobs SET cancel_requested_at=now(),cancel_reason=$2,updated_at=now()
 WHERE id=$1 AND status='running' AND cancel_requested_at IS NULL",
        job,
        reason
    )
    .execute(&mut *conn)
    .await?
    .rows_affected()
        == 1;
    if changed {
        sqlx::query!(
            "UPDATE repository_tokens SET revoked_at=now(),updated_at=now() WHERE job_id=$1 AND revoked_at IS NULL",
            job
        )
        .execute(conn)
        .await?;
    }
    Ok(changed)
}

/// Why a running job was asked to stop, if it was.
pub async fn cancel_reason(conn: &mut PgConnection, job: i64) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar!("SELECT cancel_reason FROM ci_jobs WHERE id=$1", job)
            .fetch_optional(conn)
            .await?
            .flatten(),
    )
}

/// A job the periodic check acts on. `action`: `timeout` (ask the runner to stop),
/// `finish_canceled`, `finish_timeout` (the runner did not report within the after_script
/// grace), `abandoned` (no runner contact) or `stuck` (never picked up).
pub struct Overdue {
    pub id: i64,
    pub pipeline_id: i64,
    pub action: String,
}

pub async fn overdue(
    pool: &PgPool,
    abandoned_s: i64,
    grace_s: i64,
    limit: i64,
) -> Result<Vec<Overdue>> {
    sqlx::query_as!(
        Overdue,
        r#"(SELECT id AS "id!",pipeline_id AS "pipeline_id!",'timeout' AS "action!" FROM ci_jobs WHERE status='running'
   AND cancel_requested_at IS NULL AND started_at+make_interval(secs=>coalesce(timeout_s,3600))<now() LIMIT $3)
 UNION ALL
 (SELECT id,pipeline_id,CASE WHEN cancel_reason='timeout' THEN 'finish_timeout' ELSE 'finish_canceled' END
   FROM ci_jobs WHERE status='running' AND cancel_requested_at<now()-make_interval(secs=>$2::bigint) LIMIT $3)
 UNION ALL
 (SELECT id,pipeline_id,'abandoned' FROM ci_jobs WHERE status='running' AND cancel_requested_at IS NULL
   AND last_seen_at<now()-make_interval(secs=>$1::bigint) LIMIT $3)
 UNION ALL
 (SELECT id,pipeline_id,'stuck' FROM ci_jobs WHERE status='pending' AND queued_at<now()-interval '1 day' LIMIT $3)"#,
        abandoned_s,
        grace_s,
        limit
    )
    .fetch_all(pool)
    .await
}
