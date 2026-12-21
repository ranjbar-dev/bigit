//! Instance-wide CI summaries. Detail links still require project CI access.
use sqlx::{PgPool, Result};

pub struct Pipeline {
    pub id: i64,
    pub project_path: String,
    pub can_read: bool,
    pub ref_name: String,
    pub sha: String,
    pub status: String,
    pub warnings: bool,
    pub source: String,
    pub created_at: String,
    pub duration: Option<i32>,
}

pub async fn pipelines(
    pool: &PgPool,
    viewer: i64,
    before: i64,
    status: Option<&str>,
    limit: i64,
) -> Result<Vec<Pipeline>> {
    sqlx::query_as!(
        Pipeline,
        r#"SELECT p.id, pr.full_path::text AS "project_path!", ci_project_visible($1,pr.id) AS "can_read!",
 p.ref AS ref_name,p.sha,p.status,p.warnings,p.source,
 to_char(p.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
 p.duration_s AS duration
 FROM ci_pipelines p JOIN projects pr ON pr.id=p.project_id AND pr.deleted_at IS NULL
 WHERE p.id<$2 AND p.source<>'ai' AND ($3::text IS NULL OR p.status=$3)
 ORDER BY p.id DESC LIMIT $4"#,
        viewer, before, status, limit
    )
    .fetch_all(pool)
    .await
}

pub struct Job {
    pub id: i64,
    pub pipeline_id: i64,
    pub project_path: String,
    pub can_read: bool,
    pub ref_name: String,
    pub sha: String,
    pub status: String,
    pub allow_failure: bool,
    pub name: String,
    pub stage: String,
    pub runner_id: Option<i64>,
    pub runner_description: Option<String>,
    pub created_at: String,
    pub duration: Option<f64>,
}

pub async fn jobs(
    pool: &PgPool,
    viewer: i64,
    before: i64,
    status: Option<&str>,
    limit: i64,
) -> Result<Vec<Job>> {
    sqlx::query_as!(
        Job,
        r#"SELECT j.id,j.pipeline_id,pr.full_path::text AS "project_path!",ci_project_visible($1,pr.id) AS "can_read!",
 p.ref AS ref_name,p.sha,j.status,j.allow_failure,j.name,s.name AS stage,j.runner_id,r.description AS "runner_description?",
 to_char(j.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
 extract(epoch FROM coalesce(j.finished_at,now())-j.started_at)::float8 AS duration
 FROM ci_jobs j JOIN projects pr ON pr.id=j.project_id AND pr.deleted_at IS NULL
 JOIN ci_pipelines p ON p.id=j.pipeline_id JOIN ci_stages s ON s.id=j.stage_id
 LEFT JOIN ci_runners r ON r.id=j.runner_id
 WHERE j.id<$2 AND j.executor_kind<>'agent' AND p.source<>'ai' AND ($3::text IS NULL OR j.status=$3)
 ORDER BY j.id DESC LIMIT $4"#,
        viewer, before, status, limit
    )
    .fetch_all(pool)
    .await
}
