//! CI variables, pipeline schedules, trigger tokens and commit statuses.
//!
//! Variable values are sealed by the caller (`MasterKey::seal_column` with the AD
//! `ci_variables:value_enc:<id>`), so a row is inserted first and sealed with its id.
use super::audit;
use sqlx::{PgConnection, PgPool, Result};

#[derive(Clone, Debug)]
pub struct VariableRow {
    pub id: i64,
    pub scope_type: String,
    pub scope_id: i64,
    pub key: String,
    pub value_enc: Vec<u8>,
    pub description: Option<String>,
    pub masked: bool,
    pub protected: bool,
    pub raw: bool,
    pub var_type: String,
    pub environment_scope: String,
}

/// Variables of one scope (`scope_id` 0 for the instance), keyset on id.
pub async fn variables(
    pool: &PgPool,
    scope_type: &str,
    scope_id: i64,
    after: i64,
    limit: i64,
) -> Result<Vec<VariableRow>> {
    sqlx::query_as!(
        VariableRow,
        "SELECT id,scope_type,scope_id,key,value_enc,description,masked,protected,raw,var_type,environment_scope
 FROM ci_variables WHERE scope_type=$1 AND scope_id=$2 AND id>$3 ORDER BY id LIMIT $4",
        scope_type,
        scope_id,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

/// A group variable as the projects below it see it: never its value.
#[derive(Clone, Debug)]
pub struct InheritedVariable {
    pub id: i64,
    pub key: String,
    pub description: Option<String>,
    pub masked: bool,
    pub protected: bool,
    pub raw: bool,
    pub var_type: String,
    pub environment_scope: String,
    pub group_path: String,
    /// The viewer is a Maintainer of the group.
    pub manageable: bool,
}

/// The variables `project` inherits from its groups, at any depth, keyset on id.
pub async fn inherited(
    pool: &PgPool,
    viewer: i64,
    project: i64,
    after: i64,
    limit: i64,
    groups: Option<&[i64]>,
) -> Result<Vec<InheritedVariable>> {
    sqlx::query_as!(
        InheritedVariable,
        r#"SELECT v.id,v.key,v.description,v.masked,v.protected,v.raw,v.var_type,v.environment_scope,
  n.full_path::text AS "group_path!",
  (g.id IN (SELECT a.group_id FROM group_grants($5) a WHERE a.level>=40)) AS "manageable!"
 FROM ci_variables v JOIN groups g ON g.id=v.scope_id JOIN namespaces n ON n.id=g.namespace_id
 WHERE v.scope_type='group' AND v.id>$2
  AND ($4::bigint[] IS NULL OR g.id=ANY($4))
  AND v.scope_id=ANY(ancestor_group_ids((SELECT p.namespace_id FROM projects p WHERE p.id=$1)))
 ORDER BY v.id LIMIT $3"#,
        project,
        after,
        limit,
        groups,
        viewer
    )
    .fetch_all(pool)
    .await
}

/// The variables a job of `project` sees, lowest precedence first: instance, groups (root
/// first), project.
pub async fn effective(pool: &PgPool, project: i64, namespace: i64) -> Result<Vec<VariableRow>> {
    sqlx::query_as!(
        VariableRow,
        r#"SELECT v.id,v.scope_type,v.scope_id,v.key,v.value_enc,v.description,v.masked,v.protected,v.raw,v.var_type,v.environment_scope
 FROM ci_variables v
 WHERE (v.scope_type='instance' AND v.scope_id=0)
    OR (v.scope_type='group' AND v.scope_id=ANY(ancestor_group_ids($2)))
    OR (v.scope_type='project' AND v.scope_id=$1)
 ORDER BY CASE v.scope_type WHEN 'instance' THEN 0 WHEN 'group' THEN 1 ELSE 2 END,
  (SELECT n.depth FROM groups g JOIN namespaces n ON n.id=g.namespace_id
   WHERE v.scope_type='group' AND g.id=v.scope_id),v.id"#,
        project,
        namespace
    )
    .fetch_all(pool)
    .await
}

pub struct NewVariable<'a> {
    pub key: &'a str,
    pub description: Option<&'a str>,
    pub masked: bool,
    pub protected: bool,
    pub raw: bool,
    pub var_type: &'a str,
    pub environment_scope: &'a str,
}

/// Inserts a variable with a placeholder value inside `tx`; the caller seals the value with
/// the returned id and calls [`set_value`] before committing. `None` on a duplicate key.
pub async fn insert_variable(
    conn: &mut PgConnection,
    scope_type: &str,
    scope_id: i64,
    v: &NewVariable<'_>,
) -> Result<Option<i64>> {
    sqlx::query_scalar!(
        "INSERT INTO ci_variables(scope_type,scope_id,key,value_enc,description,masked,protected,raw,var_type,environment_scope)
 VALUES($1,$2,$3,'\\x00',$4,$5,$6,$7,$8,$9) ON CONFLICT DO NOTHING RETURNING id",
        scope_type,
        scope_id,
        v.key,
        v.description,
        v.masked,
        v.protected,
        v.raw,
        v.var_type,
        v.environment_scope
    )
    .fetch_optional(conn)
    .await
}

pub async fn set_value(conn: &mut PgConnection, id: i64, sealed: &[u8]) -> Result<()> {
    sqlx::query!(
        "UPDATE ci_variables SET value_enc=$2,updated_at=now() WHERE id=$1",
        id,
        sealed
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Locks a variable of a scope by key and environment scope.
pub async fn variable_for_update(
    conn: &mut PgConnection,
    scope_type: &str,
    scope_id: i64,
    key: &str,
    environment_scope: &str,
) -> Result<Option<VariableRow>> {
    sqlx::query_as!(
        VariableRow,
        "SELECT id,scope_type,scope_id,key,value_enc,description,masked,protected,raw,var_type,environment_scope
 FROM ci_variables WHERE scope_type=$1 AND scope_id=$2 AND key=$3 AND environment_scope=$4 FOR UPDATE",
        scope_type,
        scope_id,
        key,
        environment_scope
    )
    .fetch_optional(conn)
    .await
}

pub async fn update_flags(conn: &mut PgConnection, id: i64, v: &NewVariable<'_>) -> Result<bool> {
    sqlx::query!(
        "UPDATE ci_variables SET description=$2,masked=$3,protected=$4,raw=$5,var_type=$6,environment_scope=$7,updated_at=now()
 WHERE id=$1",
        id,
        v.description,
        v.masked,
        v.protected,
        v.raw,
        v.var_type,
        v.environment_scope
    )
    .execute(conn)
    .await
    .map(|r| r.rows_affected() == 1)
    .or_else(|e| {
        if crate::namespaces::is_conflict(&e) {
            Ok(false)
        } else {
            Err(e)
        }
    })
}

pub async fn delete_variable(conn: &mut PgConnection, id: i64) -> Result<()> {
    sqlx::query!("DELETE FROM ci_variables WHERE id=$1", id)
        .execute(conn)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Schedules.

#[derive(Clone, Debug)]
pub struct Schedule {
    pub id: i64,
    pub project_id: i64,
    pub description: String,
    pub ref_name: String,
    pub cron: String,
    pub cron_timezone: String,
    pub active: bool,
    pub next_run_at: Option<String>,
    pub owner_id: Option<i64>,
    pub owner_username: Option<String>,
    pub owner_name: Option<String>,
    pub owner_avatar_path: Option<String>,
    pub last_pipeline_id: Option<i64>,
    pub last_pipeline_status: Option<String>,
    pub deactivated_reason: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

pub async fn schedules(
    pool: &PgPool,
    project: i64,
    after: i64,
    limit: i64,
) -> Result<Vec<Schedule>> {
    sqlx::query_as!(
        Schedule,
        r#"SELECT s.id,s.project_id,s.description,s.ref AS ref_name,s.cron,s.cron_timezone,s.active,
 to_char(s.next_run_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS next_run_at,s.owner_id,
 (SELECT u.username::text FROM users u WHERE u.id=s.owner_id) AS "owner_username?",
 (SELECT u.name FROM users u WHERE u.id=s.owner_id) AS "owner_name?",(SELECT u.avatar_path FROM users u WHERE u.id=s.owner_id) AS "owner_avatar_path?",s.last_pipeline_id,
 (SELECT p.status FROM ci_pipelines p WHERE p.id=s.last_pipeline_id) AS "last_pipeline_status?",s.deactivated_reason,
 to_char(s.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
 to_char(s.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!"
 FROM ci_pipeline_schedules s
 WHERE s.project_id=$1 AND s.id>$2 ORDER BY s.id LIMIT $3"#,
        project,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

pub async fn schedule(pool: &PgPool, project: i64, id: i64) -> Result<Option<Schedule>> {
    sqlx::query_as!(
        Schedule,
        r#"SELECT s.id,s.project_id,s.description,s.ref AS ref_name,s.cron,s.cron_timezone,s.active,
 to_char(s.next_run_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS next_run_at,s.owner_id,
 (SELECT u.username::text FROM users u WHERE u.id=s.owner_id) AS "owner_username?",
 (SELECT u.name FROM users u WHERE u.id=s.owner_id) AS "owner_name?",(SELECT u.avatar_path FROM users u WHERE u.id=s.owner_id) AS "owner_avatar_path?",s.last_pipeline_id,
 (SELECT p.status FROM ci_pipelines p WHERE p.id=s.last_pipeline_id) AS "last_pipeline_status?",s.deactivated_reason,
 to_char(s.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
 to_char(s.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!"
 FROM ci_pipeline_schedules s
 WHERE s.project_id=$1 AND s.id=$2"#,
        project,
        id
    )
    .fetch_optional(pool)
    .await
}

pub struct ScheduleInput<'a> {
    pub description: &'a str,
    pub ref_name: &'a str,
    pub cron: &'a str,
    pub cron_timezone: &'a str,
    pub active: bool,
    /// Seconds since the Unix epoch.
    pub next_run_at: Option<i64>,
}

pub async fn create_schedule(
    pool: &PgPool,
    project: i64,
    owner: i64,
    s: &ScheduleInput<'_>,
) -> Result<i64> {
    let mut tx = pool.begin().await?;
    let id = sqlx::query_scalar!(
        "INSERT INTO ci_pipeline_schedules(project_id,description,ref,cron,cron_timezone,active,next_run_at,owner_id)
 VALUES($1,$2,$3,$4,$5,$6,to_timestamp($7::bigint),$8) RETURNING id",
        project,
        s.description,
        s.ref_name,
        s.cron,
        s.cron_timezone,
        s.active,
        s.next_run_at,
        owner
    )
    .fetch_one(&mut *tx)
    .await?;
    audit(
        &mut tx,
        owner,
        "pipeline_schedule.create",
        "project",
        project,
        serde_json::json!({"schedule_id":id}),
    )
    .await?;
    tx.commit().await?;
    Ok(id)
}

pub async fn update_schedule(
    pool: &PgPool,
    project: i64,
    id: i64,
    actor: i64,
    s: &ScheduleInput<'_>,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query!(
        "UPDATE ci_pipeline_schedules SET description=$3,ref=$4,cron=$5,cron_timezone=$6,active=$7,
 next_run_at=to_timestamp($8::bigint),deactivated_reason=CASE WHEN $7 THEN NULL ELSE deactivated_reason END,updated_at=now()
 WHERE project_id=$1 AND id=$2",
        project,
        id,
        s.description,
        s.ref_name,
        s.cron,
        s.cron_timezone,
        s.active,
        s.next_run_at
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if done {
        audit(
            &mut tx,
            actor,
            "pipeline_schedule.update",
            "project",
            project,
            serde_json::json!({"schedule_id":id}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(done)
}

/// Makes `owner` the schedule's owner (GitLab's "Take ownership").
pub async fn take_ownership(pool: &PgPool, project: i64, id: i64, owner: i64) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query!(
        "UPDATE ci_pipeline_schedules SET owner_id=$3,updated_at=now() WHERE project_id=$1 AND id=$2",
        project,
        id,
        owner
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if done {
        audit(
            &mut tx,
            owner,
            "pipeline_schedule.take_ownership",
            "project",
            project,
            serde_json::json!({"schedule_id":id}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(done)
}

pub async fn delete_schedule(pool: &PgPool, project: i64, id: i64, actor: i64) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query!(
        "DELETE FROM ci_pipeline_schedules WHERE project_id=$1 AND id=$2",
        project,
        id
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if done {
        audit(
            &mut tx,
            actor,
            "pipeline_schedule.delete",
            "project",
            project,
            serde_json::json!({"schedule_id":id}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(done)
}

pub struct ScheduleVariable {
    pub id: i64,
    pub key: String,
    pub value_enc: Vec<u8>,
    pub var_type: String,
}

pub async fn schedule_variables(pool: &PgPool, schedule: i64) -> Result<Vec<ScheduleVariable>> {
    sqlx::query_as!(
        ScheduleVariable,
        "SELECT id,key,value_enc,var_type FROM ci_schedule_variables WHERE schedule_id=$1 ORDER BY id",
        schedule
    )
    .fetch_all(pool)
    .await
}

/// Inserts (or replaces) a schedule variable with a placeholder value; the caller seals
/// and stores it with [`set_schedule_value`] in the same transaction.
pub async fn upsert_schedule_variable(
    conn: &mut PgConnection,
    schedule: i64,
    key: &str,
    var_type: &str,
) -> Result<i64> {
    sqlx::query_scalar!(
        "INSERT INTO ci_schedule_variables(schedule_id,key,value_enc,var_type) VALUES($1,$2,'\\x00',$3)
 ON CONFLICT (schedule_id,key) DO UPDATE SET var_type=EXCLUDED.var_type RETURNING id",
        schedule,
        key,
        var_type
    )
    .fetch_one(conn)
    .await
}

pub async fn set_schedule_value(conn: &mut PgConnection, id: i64, sealed: &[u8]) -> Result<()> {
    sqlx::query!(
        "UPDATE ci_schedule_variables SET value_enc=$2 WHERE id=$1",
        id,
        sealed
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn delete_schedule_variable(pool: &PgPool, schedule: i64, key: &str) -> Result<bool> {
    Ok(sqlx::query!(
        "DELETE FROM ci_schedule_variables WHERE schedule_id=$1 AND key=$2",
        schedule,
        key
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// A due schedule, claimed: its `next_run_at` has been moved by the caller-provided
/// function before the pipeline is created, so it fires exactly once per slot.
pub struct DueSchedule {
    pub id: i64,
    pub project_id: i64,
    pub ref_name: String,
    pub cron: String,
    pub cron_timezone: String,
    pub owner_id: Option<i64>,
}

pub async fn lock_due_schedule(conn: &mut PgConnection) -> Result<Option<DueSchedule>> {
    sqlx::query_as!(
        DueSchedule,
        "SELECT id,project_id,ref AS ref_name,cron,cron_timezone,owner_id FROM ci_pipeline_schedules
 WHERE active AND next_run_at<=now() ORDER BY next_run_at LIMIT 1 FOR UPDATE SKIP LOCKED"
    )
    .fetch_optional(conn)
    .await
}

pub async fn advance_schedule(
    conn: &mut PgConnection,
    id: i64,
    next_run_at: Option<i64>,
) -> Result<()> {
    sqlx::query!(
        "UPDATE ci_pipeline_schedules SET next_run_at=to_timestamp($2::bigint),active=active AND $2::bigint IS NOT NULL,
 updated_at=now() WHERE id=$1",
        id,
        next_run_at
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn deactivate_schedule(conn: &mut PgConnection, id: i64, reason: &str) -> Result<()> {
    sqlx::query!(
        "UPDATE ci_pipeline_schedules SET active=false,deactivated_reason=$2,updated_at=now() WHERE id=$1",
        id,
        reason
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn schedule_fired(pool: &PgPool, id: i64, pipeline: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE ci_pipeline_schedules SET last_pipeline_id=$2 WHERE id=$1",
        id,
        pipeline
    )
    .execute(pool)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Trigger tokens.

#[derive(Clone, Debug)]
pub struct Trigger {
    pub id: i64,
    pub description: String,
    pub token_prefix: String,
    pub owner_id: i64,
    pub owner_username: String,
    pub owner_name: String,
    pub owner_avatar_path: Option<String>,
    pub last_used_at: Option<String>,
    pub created_at: String,
}

pub async fn triggers(pool: &PgPool, project: i64, after: i64, limit: i64) -> Result<Vec<Trigger>> {
    sqlx::query_as!(
        Trigger,
        r#"SELECT t.id,t.description,t.token_prefix,t.owner_id,u.username::text AS "owner_username!",u.name AS owner_name,u.avatar_path AS owner_avatar_path,
 to_char(t.last_used_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS last_used_at,
 to_char(t.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
 FROM ci_trigger_tokens t JOIN users u ON u.id=t.owner_id WHERE t.project_id=$1 AND t.id>$2 ORDER BY t.id LIMIT $3"#,
        project,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

pub async fn create_trigger(
    pool: &PgPool,
    project: i64,
    owner: i64,
    description: &str,
    hash: &[u8],
    prefix: &str,
) -> Result<i64> {
    let mut tx = pool.begin().await?;
    let id = sqlx::query_scalar!(
        "INSERT INTO ci_trigger_tokens(project_id,description,token_hash,token_prefix,owner_id) VALUES($1,$2,$3,$4,$5) RETURNING id",
        project,
        description,
        hash,
        prefix,
        owner
    )
    .fetch_one(&mut *tx)
    .await?;
    audit(
        &mut tx,
        owner,
        "trigger_token.create",
        "project",
        project,
        serde_json::json!({"trigger_id":id}),
    )
    .await?;
    tx.commit().await?;
    Ok(id)
}

pub async fn delete_trigger(pool: &PgPool, project: i64, id: i64, actor: i64) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query!(
        "DELETE FROM ci_trigger_tokens WHERE project_id=$1 AND id=$2",
        project,
        id
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if done {
        audit(
            &mut tx,
            actor,
            "trigger_token.delete",
            "project",
            project,
            serde_json::json!({"trigger_id":id}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(done)
}

/// The owner of a trigger token for `project`; records the use.
pub async fn use_trigger(pool: &PgPool, project: i64, hash: &[u8]) -> Result<Option<(i64, i64)>> {
    Ok(sqlx::query!(
        "UPDATE ci_trigger_tokens SET last_used_at=now() WHERE project_id=$1 AND token_hash=$2 RETURNING id,owner_id",
        project,
        hash
    )
    .fetch_optional(pool)
    .await?
    .map(|r| (r.id, r.owner_id)))
}

// ---------------------------------------------------------------------------------------
// Commit statuses.

#[derive(Clone, Debug)]
pub struct CommitStatus {
    pub id: i64,
    pub sha: String,
    pub ref_name: String,
    pub name: String,
    pub status: String,
    pub description: Option<String>,
    pub target_url: Option<String>,
    pub pipeline_id: Option<i64>,
    pub author_username: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

pub async fn statuses(
    pool: &PgPool,
    project: i64,
    sha: &str,
    after: i64,
    limit: i64,
) -> Result<Vec<CommitStatus>> {
    sqlx::query_as!(
        CommitStatus,
        r#"SELECT c.id,c.sha,c.ref AS ref_name,c.name,c.status,c.description,c.target_url,c.pipeline_id,
 (SELECT u.username::text FROM users u WHERE u.id=c.user_id) AS "author_username?",
 to_char(c.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
 to_char(c.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!"
 FROM commit_statuses c WHERE c.project_id=$1 AND c.sha=$2 AND c.id>$3
 ORDER BY c.id LIMIT $4"#,
        project,
        sha,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

pub struct NewStatus<'a> {
    pub sha: &'a str,
    pub ref_name: &'a str,
    pub name: &'a str,
    pub status: &'a str,
    pub description: Option<&'a str>,
    pub target_url: Option<&'a str>,
    pub pipeline_id: Option<i64>,
    pub user_id: Option<i64>,
}

pub async fn upsert_status(pool: &PgPool, project: i64, s: &NewStatus<'_>) -> Result<i64> {
    sqlx::query_scalar!(
        "INSERT INTO commit_statuses(project_id,sha,ref,name,status,description,target_url,pipeline_id,user_id)
 VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT (project_id,sha,ref,name) DO UPDATE SET status=EXCLUDED.status,
 description=EXCLUDED.description,target_url=EXCLUDED.target_url,pipeline_id=coalesce(EXCLUDED.pipeline_id,commit_statuses.pipeline_id),
 user_id=coalesce(EXCLUDED.user_id,commit_statuses.user_id),updated_at=now() RETURNING id",
        project,
        s.sha,
        s.ref_name,
        s.name,
        s.status,
        s.description,
        s.target_url,
        s.pipeline_id,
        s.user_id
    )
    .fetch_one(pool)
    .await
}
