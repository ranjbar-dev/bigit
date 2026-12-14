//! Job traces, artifacts and caches.
use sqlx::{PgPool, Result};

/// The outcome of a trace append.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Append {
    /// Accepted; the new logical size.
    Accepted(i64),
    /// The offset does not continue the trace; resend from this size.
    Mismatch(i64),
    /// The job is no longer running.
    Finished,
}

/// Appends `data` at `offset`. Bytes beyond `cap` are counted but not stored.
pub async fn append_trace(
    pool: &PgPool,
    job: i64,
    offset: i64,
    data: &[u8],
    cap: i64,
) -> Result<Append> {
    let mut tx = pool.begin().await?;
    let Some(row) = sqlx::query!(
        "SELECT trace_size,status FROM ci_jobs WHERE id=$1 FOR UPDATE",
        job
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(Append::Finished);
    };
    if row.status != "running" {
        return Ok(Append::Finished);
    }
    if offset != row.trace_size {
        return Ok(Append::Mismatch(row.trace_size));
    }
    let len = i64::try_from(data.len()).unwrap_or(i64::MAX);
    let keep = usize::try_from((cap - offset).clamp(0, len)).unwrap_or(0);
    if keep > 0 {
        sqlx::query!(
            r#"INSERT INTO ci_job_trace_chunks(job_id,"offset",data) VALUES($1,$2,$3)"#,
            job,
            offset,
            &data[..keep]
        )
        .execute(&mut *tx)
        .await?;
    }
    let size = offset + len;
    sqlx::query!(
        "UPDATE ci_jobs SET trace_size=$2,last_seen_at=now() WHERE id=$1",
        job,
        size
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Append::Accepted(size))
}

/// Stored trace bytes from `offset`, at most `limit` bytes.
pub async fn trace(pool: &PgPool, job: i64, offset: i64, limit: i64) -> Result<Vec<u8>> {
    let rows = sqlx::query!(
        r#"SELECT "offset" AS o,data FROM ci_job_trace_chunks WHERE job_id=$1 AND "offset"+octet_length(data)>$2
 AND "offset"<$2+$3 ORDER BY "offset""#,
        job,
        offset,
        limit
    )
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for r in rows {
        let start = usize::try_from((offset - r.o).max(0)).unwrap_or(0);
        if start >= r.data.len() {
            continue;
        }
        let room = usize::try_from(limit)
            .unwrap_or(0)
            .saturating_sub(out.len());
        let end = r.data.len().min(start + room);
        out.extend_from_slice(&r.data[start..end]);
        if out.len() as i64 >= limit {
            break;
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// Artifacts.

#[derive(Clone, Debug)]
pub struct Artifact {
    pub job_id: i64,
    pub project_id: i64,
    pub kind: String,
    pub file_format: String,
    pub size: i64,
    pub sha256: String,
    pub report: Option<serde_json::Value>,
    pub expire_at: Option<String>,
}

pub struct NewArtifact<'a> {
    pub job_id: i64,
    pub project_id: i64,
    pub kind: &'a str,
    pub file_format: &'a str,
    pub size: i64,
    pub sha256: &'a str,
    pub report: Option<serde_json::Value>,
    pub expire_in_s: Option<i64>,
}

pub async fn save_artifact(pool: &PgPool, a: &NewArtifact<'_>) -> Result<()> {
    sqlx::query!(
        "INSERT INTO ci_job_artifacts(job_id,project_id,kind,file_format,size,sha256,report,expire_at)
 VALUES($1,$2,$3,$4,$5,$6,$7,CASE WHEN $8::bigint IS NULL THEN NULL ELSE now()+make_interval(secs=>$8::bigint) END)
 ON CONFLICT (job_id,kind) DO UPDATE SET file_format=EXCLUDED.file_format,size=EXCLUDED.size,sha256=EXCLUDED.sha256,
 report=EXCLUDED.report,expire_at=EXCLUDED.expire_at,created_at=now()",
        a.job_id,
        a.project_id,
        a.kind,
        a.file_format,
        a.size,
        a.sha256,
        a.report,
        a.expire_in_s
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn artifact(pool: &PgPool, job: i64, kind: &str) -> Result<Option<Artifact>> {
    sqlx::query_as!(
        Artifact,
        r#"SELECT job_id,project_id,kind,file_format,size,sha256,report,
 to_char(expire_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS expire_at
 FROM ci_job_artifacts WHERE job_id=$1 AND kind=$2"#,
        job,
        kind
    )
    .fetch_optional(pool)
    .await
}

pub async fn pipeline_artifacts(pool: &PgPool, pipeline: i64) -> Result<Vec<Artifact>> {
    sqlx::query_as!(
        Artifact,
        r#"SELECT a.job_id,a.project_id,a.kind,a.file_format,a.size,a.sha256,a.report,
 to_char(a.expire_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS expire_at
 FROM ci_job_artifacts a JOIN ci_jobs j ON j.id=a.job_id WHERE j.pipeline_id=$1 AND NOT j.retried ORDER BY a.job_id,a.kind"#,
        pipeline
    )
    .fetch_all(pool)
    .await
}

/// GitLab's "keep": the job's artifacts no longer expire. False if it has none.
pub async fn keep_artifacts(pool: &PgPool, project: i64, job: i64, actor: i64) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let kept = sqlx::query!(
        "UPDATE ci_job_artifacts SET expire_at=NULL WHERE project_id=$1 AND job_id=$2",
        project,
        job
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    if kept {
        super::audit(
            &mut tx,
            actor,
            "job.artifacts_keep",
            "project",
            project,
            serde_json::json!({"job_id": job}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(kept)
}

/// Deletes the job's artifacts (archive and reports; the log stays). False if it has none.
pub async fn delete_artifacts(pool: &PgPool, project: i64, job: i64, actor: i64) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let gone = sqlx::query!(
        "DELETE FROM ci_job_artifacts WHERE project_id=$1 AND job_id=$2",
        project,
        job
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    if gone {
        super::audit(
            &mut tx,
            actor,
            "job.artifacts_delete",
            "project",
            project,
            serde_json::json!({"job_id": job}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(gone)
}

/// The job named `name` with an archive in the newest successful pipeline of `ref_name`
/// (GitLab's "latest artifacts for a ref").
pub async fn latest_ref_job(
    pool: &PgPool,
    project: i64,
    ref_name: &str,
    name: &str,
) -> Result<Option<i64>> {
    sqlx::query_scalar!(
        "SELECT j.id FROM ci_pipelines p
 JOIN ci_jobs j ON j.pipeline_id=p.id AND j.name=$3 AND NOT j.retried AND j.status='success'
 JOIN ci_job_artifacts a ON a.job_id=j.id AND a.kind='archive'
 WHERE p.project_id=$1 AND p.ref=$2 AND p.status='success'
 AND p.id=(SELECT max(id) FROM ci_pipelines WHERE project_id=$1 AND ref=$2 AND status='success' AND source<>'ai')
 LIMIT 1",
        project,
        ref_name,
        name
    )
    .fetch_optional(pool)
    .await
}

/// Deletes expired artifacts; returns `(project_id, job_id, kind)` of the removed rows so
/// their files can be deleted.
pub async fn expire_artifacts(pool: &PgPool, limit: i64) -> Result<Vec<(i64, i64, String)>> {
    Ok(sqlx::query!(
        "DELETE FROM ci_job_artifacts WHERE id IN (SELECT id FROM ci_job_artifacts WHERE expire_at<now() AND NOT locked
 ORDER BY expire_at LIMIT $1) RETURNING project_id,job_id,kind",
        limit
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| (r.project_id, r.job_id, r.kind))
    .collect())
}

/// Removes traces of jobs finished more than `days` ago, oldest first. Returns the count.
pub async fn expire_traces(pool: &PgPool, days: i32, limit: i64) -> Result<u64> {
    Ok(sqlx::query!(
        "DELETE FROM ci_job_trace_chunks c USING (SELECT id FROM ci_jobs WHERE finished_at<now()-make_interval(days=>$1)
 AND trace_size>0 AND erased_at IS NULL ORDER BY finished_at LIMIT $2) old WHERE c.job_id=old.id",
        days,
        limit
    )
    .execute(pool)
    .await?
    .rows_affected())
}

// ---------------------------------------------------------------------------------------
// Caches.

pub struct CacheEntry {
    pub secret: String,
    pub size: i64,
}

pub async fn cache(
    pool: &PgPool,
    project: i64,
    protected: bool,
    key: &str,
) -> Result<Option<CacheEntry>> {
    sqlx::query_as!(
        CacheEntry,
        "SELECT secret,size FROM ci_cache_entries WHERE project_id=$1 AND protected=$2 AND key=$3",
        project,
        protected,
        key
    )
    .fetch_optional(pool)
    .await
}

/// Records a cache object; returns the replaced object's secret.
pub async fn save_cache(
    pool: &PgPool,
    project: i64,
    protected: bool,
    key: &str,
    secret: &str,
    size: i64,
) -> Result<Option<String>> {
    let mut tx = pool.begin().await?;
    let old = sqlx::query_scalar!(
        "SELECT secret FROM ci_cache_entries WHERE project_id=$1 AND protected=$2 AND key=$3 FOR UPDATE",
        project,
        protected,
        key
    )
    .fetch_optional(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO ci_cache_entries(project_id,protected,key,secret,size) VALUES($1,$2,$3,$4,$5)
 ON CONFLICT (project_id,protected,key) DO UPDATE SET secret=EXCLUDED.secret,size=EXCLUDED.size,updated_at=now()",
        project,
        protected,
        key,
        secret,
        size
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(old)
}

/// Deletes caches not written for `days`; returns `(project_id, secret)`.
pub async fn expire_caches(pool: &PgPool, days: i32, limit: i64) -> Result<Vec<(i64, String)>> {
    Ok(sqlx::query!(
        "DELETE FROM ci_cache_entries WHERE id IN (SELECT id FROM ci_cache_entries WHERE updated_at<now()-make_interval(days=>$1)
 ORDER BY updated_at LIMIT $2) RETURNING project_id,secret",
        days,
        limit
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| (r.project_id, r.secret))
    .collect())
}

/// Removes every cache of a project (the "Clear runner caches" button); returns the secrets.
pub async fn clear_caches(pool: &PgPool, project: i64) -> Result<Vec<String>> {
    sqlx::query_scalar!(
        "DELETE FROM ci_cache_entries WHERE project_id=$1 RETURNING secret",
        project
    )
    .fetch_all(pool)
    .await
}
