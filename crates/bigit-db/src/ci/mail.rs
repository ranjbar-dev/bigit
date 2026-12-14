//! Pipeline emails (GitLab's `pipeline_failed_email` / `pipeline_fixed_email`): what the
//! worker needs to render one, read when it sends so a revoked member or a disabled
//! account gets nothing.
use sqlx::{PgPool, Result};

pub struct PipelineMail {
    pub email: String,
    /// `notification_level(user, project)`.
    pub level: String,
    pub project_id: i64,
    pub project_name: String,
    pub project_path: String,
    pub pipeline_iid: i64,
    pub ref_name: String,
    pub tag: bool,
    pub sha: String,
    pub status: String,
    pub source: String,
    /// The first line of the commit message.
    pub commit_title: String,
    pub mr_iid: Option<i64>,
    pub user_name: Option<String>,
    pub username: Option<String>,
}

/// The pipeline email for `user` (who started the pipeline), if the user is an active,
/// verified human who can still see the project's pipelines.
pub async fn pipeline_mail(
    pool: &PgPool,
    pipeline: i64,
    user: i64,
) -> Result<Option<PipelineMail>> {
    sqlx::query_as!(
        PipelineMail,
        r#"SELECT u.email::text AS "email!",notification_level(u.id,p.id) AS "level!",
            p.id AS project_id,p.name AS project_name,p.full_path::text AS "project_path!",
            c.iid AS pipeline_iid,c.ref AS ref_name,c.tag,c.sha,c.status,c.source,
            split_part(coalesce(c.info->'commit'->>'message',''),E'\n',1) AS "commit_title!",
            (SELECT m.iid FROM merge_requests m WHERE m.id=c.mr_id) AS "mr_iid?",
            (SELECT a.name FROM users a WHERE a.id=c.user_id) AS "user_name?",
            (SELECT a.username::text FROM users a WHERE a.id=c.user_id) AS "username?"
        FROM ci_pipelines c
        JOIN projects p ON p.id=c.project_id AND p.deleted_at IS NULL
        JOIN users u ON u.id=$2
        WHERE c.id=$1 AND u.state='active' AND NOT u.is_bot AND u.email_verified_at IS NOT NULL
          AND ci_project_visible(u.id,p.id)"#,
        pipeline,
        user
    )
    .fetch_optional(pool)
    .await
}

pub struct FailedJob {
    pub id: i64,
    pub name: String,
    pub stage: String,
}

/// The current failed jobs of a pipeline (retried attempts and allowed failures left
/// out), in stage order, at most `limit`.
pub async fn failed_jobs(pool: &PgPool, pipeline: i64, limit: i64) -> Result<Vec<FailedJob>> {
    sqlx::query_as!(
        FailedJob,
        "SELECT j.id,j.name,s.name AS stage FROM ci_jobs j JOIN ci_stages s ON s.id=j.stage_id
         WHERE j.pipeline_id=$1 AND NOT j.retried AND j.status='failed' AND NOT j.allow_failure
         ORDER BY j.stage_position,j.name,j.id LIMIT $2",
        pipeline,
        limit
    )
    .fetch_all(pool)
    .await
}
