//! Background registry work: garbage collection, cleanup policies, vulnerability scans
//! and signature verification. Work items are claimed with `FOR UPDATE SKIP LOCKED` or
//! leases so several server processes can share them.
use sqlx::{PgConnection, PgPool, Result};

/// Only one process runs GC at a time (session-level advisory lock on a pooled
/// connection that the caller keeps until it is done).
pub async fn try_gc_lock(conn: &mut PgConnection) -> Result<bool> {
    Ok(sqlx::query!(
        r#"SELECT pg_try_advisory_lock(hashtextextended('registry-gc',0)) AS "locked!""#
    )
    .fetch_one(&mut *conn)
    .await?
    .locked)
}

pub async fn gc_unlock(conn: &mut PgConnection) -> Result<()> {
    sqlx::query!(r#"SELECT pg_advisory_unlock(hashtextextended('registry-gc',0)) AS "unlocked!""#)
        .fetch_one(conn)
        .await?;
    Ok(())
}

/// Upload sessions idle for longer than `grace_s` (not being appended to). Their files
/// are removed by the caller.
pub async fn expire_uploads(pool: &PgPool, grace_s: i64) -> Result<Vec<String>> {
    Ok(sqlx::query!(
        "DELETE FROM registry_uploads WHERE updated_at<now()-make_interval(secs=>$1::bigint)
 AND (busy_until IS NULL OR busy_until<now()) RETURNING id",
        grace_s
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| r.id)
    .collect())
}

/// Which of `ids` still have an upload session.
pub async fn live_uploads(pool: &PgPool, ids: &[String]) -> Result<Vec<String>> {
    Ok(
        sqlx::query!("SELECT id FROM registry_uploads WHERE id=ANY($1)", ids)
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|r| r.id)
            .collect(),
    )
}

/// Which of `digests` have a blob row.
pub async fn known_blobs(conn: &mut PgConnection, digests: &[String]) -> Result<Vec<String>> {
    Ok(sqlx::query!(
        "SELECT digest FROM registry_blobs WHERE digest=ANY($1)",
        digests
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(|r| r.digest)
    .collect())
}

/// Delete manifests that are unreachable (REGISTRY.md GC "Mark"): not tagged, not listed
/// by a reachable index, not a referrer of a reachable manifest, and not referenced
/// within the grace period. The `referenced_at` check is part of the DELETE itself, so a
/// concurrent push that touches the row keeps it.
pub async fn gc_manifests(pool: &PgPool, grace_s: i64) -> Result<u64> {
    Ok(sqlx::query!(
        "WITH RECURSIVE reach(repository_id,digest) AS (
   SELECT seed.repository_id,seed.digest FROM (
     SELECT repository_id,manifest_digest AS digest FROM registry_tags
     UNION
     SELECT repository_id,digest FROM registry_manifests
       WHERE referenced_at>=now()-make_interval(secs=>$1::bigint)) seed
   UNION
   SELECT x.repository_id,x.digest FROM reach CROSS JOIN LATERAL (
     SELECT r.repository_id,r.digest FROM registry_manifest_references r
       WHERE r.repository_id=reach.repository_id AND r.manifest_digest=reach.digest AND r.kind='manifest'
     UNION ALL
     SELECT m.repository_id,m.digest FROM registry_manifests m
       WHERE m.repository_id=reach.repository_id AND m.subject_digest=reach.digest) x)
 DELETE FROM registry_manifests m
 WHERE m.referenced_at<now()-make_interval(secs=>$1::bigint)
 AND NOT EXISTS (SELECT 1 FROM reach WHERE reach.repository_id=m.repository_id AND reach.digest=m.digest)",
        grace_s
    )
    .execute(pool)
    .await?
    .rows_affected())
}

/// Remove links no manifest of the repository uses, untouched for the grace period.
pub async fn gc_links(pool: &PgPool, grace_s: i64) -> Result<u64> {
    Ok(sqlx::query!(
        "DELETE FROM registry_blob_links l WHERE l.referenced_at<now()-make_interval(secs=>$1::bigint)
 AND NOT EXISTS (SELECT 1 FROM registry_manifests m WHERE m.repository_id=l.repository_id AND m.digest=l.digest)
 AND NOT EXISTS (SELECT 1 FROM registry_manifest_references r WHERE r.repository_id=l.repository_id AND r.digest=l.digest)",
        grace_s
    )
    .execute(pool)
    .await?
    .rows_affected())
}

/// Blobs that look unreferenced (checked again by [`gc_blob`]).
pub async fn gc_candidates(pool: &PgPool, grace_s: i64, limit: i64) -> Result<Vec<String>> {
    Ok(sqlx::query!(
        "SELECT b.digest FROM registry_blobs b WHERE b.last_referenced_at<now()-make_interval(secs=>$1::bigint)
 AND NOT EXISTS (SELECT 1 FROM registry_blob_links l WHERE l.digest=b.digest)
 AND NOT EXISTS (SELECT 1 FROM registry_manifest_references r WHERE r.digest=b.digest)
 ORDER BY b.last_referenced_at LIMIT $2",
        grace_s,
        limit
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| r.digest)
    .collect())
}

/// Delete one blob row if it is still unreferenced (call with the digest lock held, then
/// remove the file before committing). Returns its size.
pub async fn gc_blob(conn: &mut PgConnection, digest: &str, grace_s: i64) -> Result<Option<i64>> {
    Ok(sqlx::query!(
        "DELETE FROM registry_blobs b WHERE b.digest=$1
 AND b.last_referenced_at<now()-make_interval(secs=>$2::bigint)
 AND NOT EXISTS (SELECT 1 FROM registry_blob_links l WHERE l.digest=b.digest)
 AND NOT EXISTS (SELECT 1 FROM registry_manifest_references r WHERE r.digest=b.digest)
 RETURNING b.size",
        digest,
        grace_s
    )
    .fetch_optional(conn)
    .await?
    .map(|r| r.size))
}

/// Audit an administrator's on-demand GC request.
pub async fn audit_gc(pool: &PgPool, actor: i64, ip: &str) -> Result<()> {
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,actor_ip,action,entity_type) VALUES($1,$2::text::inet,'registry.gc','instance')",
        actor,
        ip
    )
    .execute(pool)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Cleanup policies.

/// A policy due to run.
#[derive(Debug, Clone)]
pub struct DuePolicy {
    pub project_id: i64,
    pub keep_n: Option<i32>,
    pub older_than_days: Option<i32>,
    pub name_regex_delete: Option<String>,
    pub name_regex_keep: Option<String>,
}

/// Claim one due policy and schedule its next run.
pub async fn claim_policy(pool: &PgPool) -> Result<Option<DuePolicy>> {
    sqlx::query_as!(
        DuePolicy,
        "UPDATE registry_cleanup_policies c SET next_run_at=now()+make_interval(days=>CASE c.cadence
   WHEN '1d' THEN 1 WHEN '7d' THEN 7 WHEN '14d' THEN 14 WHEN '1month' THEN 30 ELSE 90 END)
 WHERE c.project_id=(SELECT project_id FROM registry_cleanup_policies
   WHERE enabled AND next_run_at<=now() ORDER BY next_run_at LIMIT 1 FOR UPDATE SKIP LOCKED)
 RETURNING c.project_id,c.keep_n,c.older_than_days,c.name_regex_delete,c.name_regex_keep"
    )
    .fetch_optional(pool)
    .await
}

/// Delete the selected tags of a project, record the run and audit it.
pub async fn apply_cleanup(pool: &PgPool, project: i64, tag_ids: &[i64]) -> Result<u64> {
    let mut tx = pool.begin().await?;
    let deleted = sqlx::query!(
        r#"WITH d AS (DELETE FROM registry_tags t USING registry_repositories r
   WHERE t.id=ANY($2) AND r.id=t.repository_id AND r.project_id=$1
   RETURNING t.repository_id,t.manifest_digest,t.name)
 , touched AS (UPDATE registry_manifests m SET referenced_at=now() FROM d
   WHERE m.repository_id=d.repository_id AND m.digest=d.manifest_digest RETURNING 1)
 SELECT d.name AS "name!" FROM d"#,
        project,
        tag_ids
    )
    .fetch_all(&mut *tx)
    .await?;
    let n = deleted.len() as i32;
    sqlx::query!(
        "UPDATE registry_cleanup_policies SET last_run_at=now(),last_run_deleted=$2 WHERE project_id=$1",
        project,
        n
    )
    .execute(&mut *tx)
    .await?;
    if n > 0 {
        let names: Vec<String> = deleted.into_iter().take(100).map(|r| r.name).collect();
        sqlx::query!(
            "INSERT INTO audit_events(action,entity_type,entity_id,details)
 VALUES('registry.cleanup','project',$1,$2)",
            project,
            serde_json::json!({"deleted": n, "tags": names})
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(n as u64)
}

// ---------------------------------------------------------------------------------------
// Vulnerability scans.

/// A claimed scan.
#[derive(Debug, Clone)]
pub struct ScanJob {
    pub id: i64,
    pub repository_id: i64,
    pub project_id: i64,
    pub full_path: String,
    pub name: String,
    pub digest: String,
    pub attempts: i32,
}

/// Claim the oldest pending scan (or one whose lease expired) for `lease_s` seconds.
pub async fn claim_scan(pool: &PgPool, lease_s: i64) -> Result<Option<ScanJob>> {
    sqlx::query_as!(
        ScanJob,
        r#"WITH c AS (UPDATE image_scans s SET status='scanning',attempts=attempts+1,
   locked_until=now()+make_interval(secs=>$1::bigint)
 WHERE s.id=(SELECT id FROM image_scans WHERE requested_at<=now() AND attempts<3 AND
   (status='pending' OR (status='scanning' AND locked_until<now()))
   ORDER BY requested_at LIMIT 1 FOR UPDATE SKIP LOCKED)
 RETURNING s.id,s.repository_id,s.manifest_digest,s.attempts)
 SELECT c.id,c.repository_id,r.project_id,p.full_path::text AS "full_path!",r.name,c.manifest_digest AS digest,c.attempts
 FROM c JOIN registry_repositories r ON r.id=c.repository_id JOIN projects p ON p.id=r.project_id"#,
        lease_s
    )
    .fetch_optional(pool)
    .await
}

/// Scans whose lease ran out after the last attempt fail for good.
pub async fn expire_scans(pool: &PgPool) -> Result<u64> {
    Ok(sqlx::query!(
        "UPDATE image_scans SET status='failed',error='scanner did not finish',locked_until=NULL
 WHERE status='scanning' AND locked_until<now() AND attempts>=3"
    )
    .execute(pool)
    .await?
    .rows_affected())
}

/// One finding to store.
pub struct Finding {
    pub severity: String,
    pub severity_rank: i16,
    pub vulnerability_id: String,
    pub package_name: String,
    pub installed_version: Option<String>,
    pub fixed_version: Option<String>,
    pub title: Option<String>,
    pub primary_url: Option<String>,
    pub target: Option<String>,
}

/// Severity counts.
pub struct Counts {
    pub critical: i32,
    pub high: i32,
    pub medium: i32,
    pub low: i32,
    pub unknown: i32,
}

/// Store a finished scan (replacing earlier findings) in one batch insert.
pub async fn finish_scan(
    pool: &PgPool,
    id: i64,
    scanner_version: Option<&str>,
    counts: &Counts,
    findings: &[Finding],
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let updated = sqlx::query!(
        "UPDATE image_scans SET status='done',scanner_version=$2,error=NULL,locked_until=NULL,scanned_at=now(),
 critical=$3,high=$4,medium=$5,low=$6,unknown=$7 WHERE id=$1 AND status='scanning'",
        id,
        scanner_version,
        counts.critical,
        counts.high,
        counts.medium,
        counts.low,
        counts.unknown
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if !updated {
        return Ok(false);
    }
    sqlx::query!("DELETE FROM image_vulnerabilities WHERE scan_id=$1", id)
        .execute(&mut *tx)
        .await?;
    for (chunk_index, chunk) in findings.chunks(1000).enumerate() {
        let base = (chunk_index * 1000) as i32;
        let positions: Vec<i32> = (0..chunk.len() as i32).map(|i| base + i).collect();
        let col = |f: fn(&Finding) -> Option<String>| -> Vec<Option<String>> {
            chunk.iter().map(f).collect()
        };
        let severities: Vec<String> = chunk.iter().map(|f| f.severity.clone()).collect();
        let ranks: Vec<i16> = chunk.iter().map(|f| f.severity_rank).collect();
        let ids: Vec<String> = chunk.iter().map(|f| f.vulnerability_id.clone()).collect();
        let packages: Vec<String> = chunk.iter().map(|f| f.package_name.clone()).collect();
        let installed = col(|f| f.installed_version.clone());
        let fixed = col(|f| f.fixed_version.clone());
        let titles = col(|f| f.title.clone());
        let urls = col(|f| f.primary_url.clone());
        let targets = col(|f| f.target.clone());
        sqlx::query!(
            "INSERT INTO image_vulnerabilities(scan_id,position,severity,severity_rank,vulnerability_id,package_name,
   installed_version,fixed_version,title,primary_url,target)
 SELECT $1,* FROM UNNEST($2::int[],$3::text[],$4::smallint[],$5::text[],$6::text[],$7::text[],$8::text[],$9::text[],$10::text[],$11::text[])",
            id,
            &positions,
            &severities,
            &ranks,
            &ids,
            &packages,
            &installed as &[Option<String>],
            &fixed as &[Option<String>],
            &titles as &[Option<String>],
            &urls as &[Option<String>],
            &targets as &[Option<String>]
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// Record a failed attempt; it is retried with a delay until the third attempt.
pub async fn fail_scan(pool: &PgPool, id: i64, error: &str, unsupported: bool) -> Result<()> {
    sqlx::query!(
        "UPDATE image_scans SET status=CASE WHEN $3 THEN 'unsupported' WHEN attempts>=3 THEN 'failed' ELSE 'pending' END,
 error=left($2,512),locked_until=NULL,requested_at=now()+make_interval(mins=>attempts*5)
 WHERE id=$1 AND status='scanning'",
        id,
        error,
        unsupported
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Nightly rescan: images tagged, pushed or pulled in the last 30 days whose scan is
/// older than a day.
pub async fn queue_rescans(pool: &PgPool, limit: i64) -> Result<u64> {
    Ok(sqlx::query!(
        "UPDATE image_scans s SET status='pending',attempts=0,error=NULL,requested_at=now()
 WHERE s.id IN (SELECT s2.id FROM image_scans s2 WHERE s2.status IN ('done','failed')
   AND (s2.scanned_at IS NULL OR s2.scanned_at<now()-interval '1 day')
   AND EXISTS (SELECT 1 FROM registry_tags t WHERE t.repository_id=s2.repository_id
     AND (t.manifest_digest=s2.manifest_digest OR EXISTS (SELECT 1 FROM registry_manifest_references r
       WHERE r.repository_id=t.repository_id AND r.manifest_digest=t.manifest_digest AND r.digest=s2.manifest_digest))
     AND (t.pushed_at>now()-interval '30 days' OR t.last_pulled_at>now()-interval '30 days'))
   ORDER BY s2.scanned_at NULLS FIRST LIMIT $1)",
        limit
    )
    .execute(pool)
    .await?
    .rows_affected())
}

// ---------------------------------------------------------------------------------------
// Signatures.

/// A manifest whose signatures need verifying.
#[derive(Debug, Clone)]
pub struct SignatureCheck {
    pub repository_id: i64,
    pub project_id: i64,
    pub digest: String,
}

pub async fn pending_signature_checks(pool: &PgPool, limit: i64) -> Result<Vec<SignatureCheck>> {
    sqlx::query_as!(
        SignatureCheck,
        "SELECT m.repository_id,r.project_id,m.digest FROM registry_manifests m
 JOIN registry_repositories r ON r.id=m.repository_id
 WHERE m.signatures_checked_at IS NULL ORDER BY m.created_at LIMIT $1",
        limit
    )
    .fetch_all(pool)
    .await
}

/// The signature manifests of `digest`: the legacy `sha256-<hex>.sig` tag and OCI 1.1
/// referrers of the cosign signature artifact type.
pub async fn signature_manifests(
    pool: &PgPool,
    repository: i64,
    digest: &str,
    legacy_tag: &str,
    artifact_type: &str,
    limit: i64,
) -> Result<Vec<String>> {
    Ok(sqlx::query!(
        r#"SELECT d AS "digest!" FROM (
   SELECT manifest_digest AS d FROM registry_tags WHERE repository_id=$1 AND name=$3
   UNION SELECT digest FROM registry_manifests WHERE repository_id=$1 AND subject_digest=$2 AND artifact_type=$4
 ) s ORDER BY d LIMIT $5"#,
        repository,
        digest,
        legacy_tag,
        artifact_type,
        limit
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| r.digest)
    .collect())
}

/// A trusted key.
#[derive(Debug, Clone)]
pub struct TrustedKey {
    pub id: i64,
    pub public_key_pem: String,
}

/// Keys trusted for a project: its own, those of every ancestor group and the instance's.
pub async fn trusted_keys(pool: &PgPool, project: i64) -> Result<Vec<TrustedKey>> {
    sqlx::query_as!(
        TrustedKey,
        "WITH RECURSIVE anc(id,parent_id) AS (
   SELECT n.id,n.parent_id FROM namespaces n JOIN projects p ON p.namespace_id=n.id WHERE p.id=$1
   UNION ALL SELECT n.id,n.parent_id FROM anc JOIN namespaces n ON n.id=anc.parent_id)
 SELECT k.id,k.public_key_pem FROM trusted_signing_keys k
 WHERE k.project_id=$1 OR (k.project_id IS NULL AND k.group_id IS NULL)
   OR k.group_id IN (SELECT g.id FROM groups g JOIN anc ON g.namespace_id=anc.id WHERE g.deleted_at IS NULL)
 ORDER BY k.id LIMIT 100",
        project
    )
    .fetch_all(pool)
    .await
}

/// One verification result.
pub struct SignatureResult {
    pub sig_digest: String,
    pub verified: bool,
    pub key_id: Option<i64>,
}

/// Replace the verification results of a manifest and mark it checked.
pub async fn record_signatures(
    pool: &PgPool,
    repository: i64,
    digest: &str,
    results: &[SignatureResult],
) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "DELETE FROM image_signatures WHERE repository_id=$1 AND manifest_digest=$2",
        repository,
        digest
    )
    .execute(&mut *tx)
    .await?;
    let sigs: Vec<String> = results.iter().map(|r| r.sig_digest.clone()).collect();
    let verified: Vec<bool> = results.iter().map(|r| r.verified).collect();
    let keys: Vec<Option<i64>> = results.iter().map(|r| r.key_id).collect();
    sqlx::query!(
        "INSERT INTO image_signatures(repository_id,manifest_digest,sig_digest,verified,key_id)
 SELECT $1,$2,s,v,k FROM UNNEST($3::text[],$4::bool[],$5::bigint[]) AS x(s,v,k)
 WHERE EXISTS (SELECT 1 FROM registry_manifests WHERE repository_id=$1 AND digest=$2)
 AND (k IS NULL OR EXISTS (SELECT 1 FROM trusted_signing_keys WHERE id=k))",
        repository,
        digest,
        &sigs,
        &verified,
        &keys as &[Option<i64>]
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE registry_manifests SET signatures_checked_at=now() WHERE repository_id=$1 AND digest=$2",
        repository,
        digest
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}
