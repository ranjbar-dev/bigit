//! JUnit test reports: the `junit` row of `ci_job_artifacts` (totals in `report`) and its
//! failed and errored cases in `ci_test_cases`.
use serde_json::Value;
use sqlx::{PgPool, Result};

pub struct NewCase<'a> {
    pub status: &'a str,
    pub suite: &'a str,
    pub name: &'a str,
    pub classname: &'a str,
    pub file: Option<&'a str>,
    pub execution_time: f64,
    pub message: Option<&'a str>,
    pub system_output: Option<&'a str>,
}

/// A parsed upload: the artifact row (`report` holds the totals) and its cases.
pub struct NewReport<'a> {
    pub job_id: i64,
    pub project_id: i64,
    /// Bytes as uploaded (compressed).
    pub size: i64,
    pub sha256: &'a str,
    pub report: &'a Value,
    pub expire_in_s: Option<i64>,
    pub cases: &'a [NewCase<'a>],
}

/// Stores a job's report, replacing an earlier upload and its cases.
pub async fn save_junit(pool: &PgPool, r: &NewReport<'_>) -> Result<()> {
    let (job, project, cases) = (r.job_id, r.project_id, r.cases);
    let mut tx = pool.begin().await?;
    let artifact = sqlx::query_scalar!(
        "INSERT INTO ci_job_artifacts(job_id,project_id,kind,file_format,size,sha256,report,expire_at)
 VALUES($1,$2,'junit','gzip',$3,$4,$5,CASE WHEN $6::bigint IS NULL THEN NULL ELSE now()+make_interval(secs=>$6::bigint) END)
 ON CONFLICT (job_id,kind) DO UPDATE SET size=EXCLUDED.size,sha256=EXCLUDED.sha256,report=EXCLUDED.report,
 expire_at=EXCLUDED.expire_at,created_at=now() RETURNING id",
        job,
        project,
        r.size,
        r.sha256,
        r.report,
        r.expire_in_s
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!("DELETE FROM ci_test_cases WHERE job_id=$1", job)
        .execute(&mut *tx)
        .await?;
    if !cases.is_empty() {
        let positions: Vec<i32> = (0..cases.len())
            .map(|i| i32::try_from(i).unwrap_or(i32::MAX))
            .collect();
        let status: Vec<&str> = cases.iter().map(|c| c.status).collect();
        let suite: Vec<&str> = cases.iter().map(|c| c.suite).collect();
        let name: Vec<&str> = cases.iter().map(|c| c.name).collect();
        let classname: Vec<&str> = cases.iter().map(|c| c.classname).collect();
        let file: Vec<Option<&str>> = cases.iter().map(|c| c.file).collect();
        let time: Vec<f64> = cases.iter().map(|c| c.execution_time).collect();
        let message: Vec<Option<&str>> = cases.iter().map(|c| c.message).collect();
        let output: Vec<Option<&str>> = cases.iter().map(|c| c.system_output).collect();
        sqlx::query!(
            "INSERT INTO ci_test_cases(artifact_id,job_id,position,status,suite,name,classname,file,
 execution_time,message,system_output)
 SELECT $1,$2,* FROM UNNEST($3::int[],$4::text[],$5::text[],$6::text[],$7::text[],$8::text[],
 $9::float8[],$10::text[],$11::text[])",
            artifact,
            job,
            &positions,
            &status as &[&str],
            &suite as &[&str],
            &name as &[&str],
            &classname as &[&str],
            &file as &[Option<&str>],
            &time,
            &message as &[Option<&str>],
            &output as &[Option<&str>]
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// The report of one current job (for the pipeline and job views).
pub struct JobReport {
    pub job_id: i64,
    pub job_name: String,
    pub stage: String,
    pub report: Value,
}

/// Reports of the pipeline's current (not retried) jobs, by job name.
pub async fn pipeline_reports(pool: &PgPool, pipeline: i64) -> Result<Vec<JobReport>> {
    sqlx::query_as!(
        JobReport,
        r#"SELECT j.id AS job_id,j.name AS job_name,s.name AS stage,a.report AS "report!"
 FROM ci_jobs j JOIN ci_stages s ON s.id=j.stage_id
 JOIN ci_job_artifacts a ON a.job_id=j.id AND a.kind='junit'
 WHERE j.pipeline_id=$1 AND NOT j.retried AND a.report IS NOT NULL ORDER BY j.name,j.id"#,
        pipeline
    )
    .fetch_all(pool)
    .await
}

#[derive(Clone)]
pub struct Case {
    pub job_id: i64,
    pub status: String,
    pub suite: String,
    pub name: String,
    pub classname: String,
    pub file: Option<String>,
    pub execution_time: f64,
    pub message: Option<String>,
    pub system_output: Option<String>,
}

/// Failed and errored cases of the given jobs, in report order, at most `limit`.
pub async fn cases(pool: &PgPool, jobs: &[i64], limit: i64) -> Result<Vec<Case>> {
    sqlx::query_as!(
        Case,
        "SELECT job_id,status,suite,name,classname,file,execution_time,message,system_output
 FROM ci_test_cases WHERE job_id=ANY($1) ORDER BY job_id,position LIMIT $2",
        jobs,
        limit
    )
    .fetch_all(pool)
    .await
}

/// `(job name, classname, name)` of the failed and errored cases of a pipeline's current
/// jobs: the base a merge request report compares with.
pub async fn failure_keys(pool: &PgPool, pipeline: i64) -> Result<Vec<(String, String, String)>> {
    Ok(sqlx::query!(
        "SELECT j.name AS job_name,c.classname,c.name FROM ci_test_cases c JOIN ci_jobs j ON j.id=c.job_id
 WHERE j.pipeline_id=$1 AND NOT j.retried",
        pipeline
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| (r.job_name, r.classname, r.name))
    .collect())
}

/// The newest finished pipeline of a branch that is not a merge request pipeline (the
/// target branch's pipeline a merge request report compares with).
pub async fn latest_branch_pipeline(
    pool: &PgPool,
    project: i64,
    branch: &str,
) -> Result<Option<i64>> {
    sqlx::query_scalar!(
        "SELECT id FROM ci_pipelines WHERE project_id=$1 AND ref=$2 AND NOT tag AND mr_id IS NULL
 AND status IN ('success','failed','canceled') ORDER BY id DESC LIMIT 1",
        project,
        branch
    )
    .fetch_optional(pool)
    .await
}
