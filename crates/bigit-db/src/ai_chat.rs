//! AI chats (docs/AI_AGENTS.md §6). A chat's turns are `ai_tasks` rows of kind `chat`
//! (`crate::ai`); this module holds the conversations and what became of their commits.
use sqlx::{PgConnection, PgPool, Result};

pub struct Chat {
    pub id: i64,
    pub project_id: i64,
    pub created_by: i64,
    pub title: String,
    /// The status of the newest turn.
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

pub async fn create(conn: &mut PgConnection, project: i64, user: i64, title: &str) -> Result<i64> {
    sqlx::query_scalar!(
        "INSERT INTO ai_chats(project_id,created_by,title) VALUES($1,$2,$3) RETURNING id",
        project,
        user,
        title
    )
    .fetch_one(conn)
    .await
}

/// Marks a chat as used now; `false` when the project has no such chat.
pub async fn touch(conn: &mut PgConnection, project: i64, chat: i64) -> Result<bool> {
    Ok(sqlx::query!(
        "UPDATE ai_chats SET updated_at=now() WHERE id=$2 AND project_id=$1",
        project,
        chat
    )
    .execute(conn)
    .await?
    .rows_affected()
        == 1)
}

/// A project's chats, newest first (keyset on id); `only` narrows to one.
pub async fn chats(
    pool: &PgPool,
    project: i64,
    only: Option<i64>,
    before: Option<i64>,
    limit: i64,
) -> Result<Vec<Chat>> {
    sqlx::query_as!(
        Chat,
        r#"SELECT c.id,c.project_id,c.created_by,c.title,
 coalesce((SELECT t.status FROM ai_tasks t WHERE t.chat_id=c.id ORDER BY t.id DESC LIMIT 1),'queued') AS "status!",
 to_char(c.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS "created_at!",
 to_char(c.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS "updated_at!"
 FROM ai_chats c WHERE c.project_id=$1 AND ($2::bigint IS NULL OR c.id=$2)
 AND ($3::bigint IS NULL OR c.id<$3) ORDER BY c.id DESC LIMIT $4"#,
        project,
        only,
        before,
        limit
    )
    .fetch_all(pool)
    .await
}

/// Records the commit a turn put on the default branch.
pub async fn set_pushed(conn: &mut PgConnection, task: i64, sha: &str) -> Result<()> {
    sqlx::query!(
        "UPDATE ai_tasks SET pushed_sha=$2,updated_at=now() WHERE id=$1",
        task,
        sha
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// The turn that pushed `sha`, when it is still its chat's newest turn (nobody wrote
/// after it and no repair started).
pub async fn newest_turn_for_push(pool: &PgPool, project: i64, sha: &str) -> Result<Option<i64>> {
    sqlx::query_scalar!(
        "SELECT t.id FROM ai_tasks t WHERE t.project_id=$1 AND t.pushed_sha=$2
 AND NOT EXISTS(SELECT 1 FROM ai_tasks n WHERE n.chat_id=t.chat_id AND n.id>t.id)
 ORDER BY t.id DESC LIMIT 1",
        project,
        sha
    )
    .fetch_optional(pool)
    .await
}

pub struct Pipeline {
    pub id: i64,
    pub sha: String,
    pub ref_name: String,
    pub status: String,
    pub yaml_errors: Option<String>,
}

/// The newest branch pipeline of each commit (never an AI or merge request pipeline).
pub async fn pipelines(pool: &PgPool, project: i64, shas: &[String]) -> Result<Vec<Pipeline>> {
    sqlx::query_as!(
        Pipeline,
        "SELECT DISTINCT ON (sha) id,sha,ref AS ref_name,status,yaml_errors FROM ci_pipelines
 WHERE project_id=$1 AND sha=ANY($2) AND source<>'ai' AND mr_id IS NULL AND NOT tag
 ORDER BY sha,id DESC",
        project,
        shas
    )
    .fetch_all(pool)
    .await
}

pub struct Job {
    pub id: i64,
    pub pipeline_id: i64,
    pub name: String,
    pub stage: String,
    pub status: String,
    pub manual: bool,
    pub allow_failure: bool,
    pub failure_reason: Option<String>,
}

/// The current manual jobs and failed jobs of `pipelines`, in pipeline order.
pub async fn jobs(pool: &PgPool, pipelines: &[i64]) -> Result<Vec<Job>> {
    sqlx::query_as!(
        Job,
        r#"SELECT j.id,j.pipeline_id,j.name,s.name AS stage,j.status,(j.when_='manual') AS "manual!",
 j.allow_failure,j.failure_reason
 FROM ci_jobs j JOIN ci_stages s ON s.id=j.stage_id
 WHERE j.pipeline_id=ANY($1) AND NOT j.retried AND (j.when_='manual' OR j.status='failed')
 ORDER BY j.pipeline_id,j.stage_position,j.id"#,
        pipelines
    )
    .fetch_all(pool)
    .await
}

/// A file attached to a chat message.
pub struct Attachment {
    pub task_id: i64,
    pub upload_id: i64,
    pub secret: String,
    pub file_name: String,
    pub size: i64,
    pub kind: String,
}

/// Attaches uploads of the task's project by secret; returns how many were found.
pub async fn attach_files(
    conn: &mut PgConnection,
    project: i64,
    task: i64,
    secrets: &[String],
) -> Result<u64> {
    Ok(sqlx::query!(
        "INSERT INTO ai_task_attachments(task_id,upload_id,position)
 SELECT $2,u.id,s.n FROM unnest($3::text[]) WITH ORDINALITY AS s(secret,n)
 JOIN uploads u ON u.secret=s.secret AND u.project_id=$1",
        project,
        task,
        secrets
    )
    .execute(conn)
    .await?
    .rows_affected())
}

/// The files of a chat's messages up to turn `last`: the newest `limit`, oldest first.
pub async fn files(pool: &PgPool, chat: i64, last: i64, limit: i64) -> Result<Vec<Attachment>> {
    let mut rows = sqlx::query_as!(
        Attachment,
        "SELECT f.task_id,f.upload_id,u.secret,u.file_name,u.size,u.kind
 FROM ai_tasks t JOIN ai_task_attachments f ON f.task_id=t.id JOIN uploads u ON u.id=f.upload_id
 WHERE t.chat_id=$1 AND t.id<=$2 ORDER BY f.task_id DESC,f.position DESC LIMIT $3",
        chat,
        last,
        limit
    )
    .fetch_all(pool)
    .await?;
    rows.reverse();
    Ok(rows)
}

/// Records the model that answered a job's task and the context it used.
pub async fn set_run(
    pool: &PgPool,
    job: i64,
    model: Option<&str>,
    context_tokens: Option<i64>,
    context_window: Option<i64>,
) -> Result<()> {
    sqlx::query!(
        "UPDATE ai_tasks SET model_used=coalesce($2,model_used),context_tokens=coalesce($3,context_tokens),
 context_window=coalesce($4,context_window),updated_at=now() WHERE ci_job_id=$1",
        job,
        model,
        context_tokens,
        context_window
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Usage limits of a provider plan. Times are seconds since the Unix epoch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Limits {
    pub status: String,
    pub five_hour_used: Option<f64>,
    pub five_hour_resets_at: Option<i64>,
    pub seven_day_used: Option<f64>,
    pub seven_day_resets_at: Option<i64>,
    /// When the provider reported them.
    pub updated_at: i64,
}

/// Stores what the provider last told the runner of `job`.
pub async fn set_limits(pool: &PgPool, job: i64, l: &Limits) -> Result<()> {
    sqlx::query!(
        "INSERT INTO ai_runner_limits(runner_id,status,five_hour_used,five_hour_resets_at,seven_day_used,
 seven_day_resets_at,updated_at)
 SELECT j.runner_id,$2,$3,to_timestamp($4::bigint),$5,to_timestamp($6::bigint),now() FROM ci_jobs j
 WHERE j.id=$1 AND j.runner_id IS NOT NULL
 ON CONFLICT(runner_id) DO UPDATE SET status=excluded.status,five_hour_used=excluded.five_hour_used,
 five_hour_resets_at=excluded.five_hour_resets_at,seven_day_used=excluded.seven_day_used,
 seven_day_resets_at=excluded.seven_day_resets_at,updated_at=now()",
        job,
        l.status,
        l.five_hour_used,
        l.five_hour_resets_at,
        l.seven_day_used,
        l.seven_day_resets_at
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The newest limits any agent runner reported.
pub async fn limits(pool: &PgPool) -> Result<Option<Limits>> {
    sqlx::query_as!(
        Limits,
        r#"SELECT status,five_hour_used,extract(epoch FROM five_hour_resets_at)::bigint AS five_hour_resets_at,
 seven_day_used,extract(epoch FROM seven_day_resets_at)::bigint AS seven_day_resets_at,
 extract(epoch FROM updated_at)::bigint AS "updated_at!"
 FROM ai_runner_limits ORDER BY updated_at DESC LIMIT 1"#
    )
    .fetch_optional(pool)
    .await
}

/// Whether an agent runner that takes jobs with `tag` contacted the server just now.
pub async fn runner_online(pool: &PgPool, project: i64, tag: Option<&str>) -> Result<bool> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS(SELECT 1 FROM ci_runners r WHERE 'agent'=ANY(r.executors) AND NOT r.paused
 AND r.contacted_at>now()-interval '5 minutes'
 AND CASE WHEN $2::text IS NULL THEN r.run_untagged ELSE $2=ANY(r.tags) END
 AND (r.runner_type='instance' OR EXISTS(SELECT 1 FROM ci_runner_scopes s WHERE s.runner_id=r.id
   AND (s.project_id=$1 OR s.group_id=ANY((SELECT ancestor_group_ids(p.namespace_id) FROM projects p
     WHERE p.id=$1)::bigint[]))))) AS "online!""#,
        project,
        tag
    )
    .fetch_one(pool)
    .await
}
