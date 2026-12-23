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
