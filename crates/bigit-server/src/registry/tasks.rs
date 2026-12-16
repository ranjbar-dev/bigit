//! Background registry work run by the server: signature checks, vulnerability scans,
//! cleanup policies, upload expiry and garbage collection.
//!
//! GC is mark-and-sweep over the database with fencing timestamps instead of a stop-the-
//! world lock: pushes touch `referenced_at`/`last_referenced_at` of everything they use in
//! the same transaction that records the manifest, and every GC delete re-checks those
//! timestamps (older than the grace period) in its own `WHERE`, so a row a concurrent push
//! touched survives. Blob files are created and removed only under the per-digest advisory
//! lock, inside the transaction that inserts or deletes the blob row.
use super::{Registry, Scanner, signing};
use crate::uploads::storage;
use bigit_db::{
    PgPool,
    registry::{api as apidb, maintenance as db},
};
use bigit_registry::{
    Digest, cleanup, name,
    token::{Access, Action, Principal},
    trivy,
};
use bigit_storage::{RegistryUploadId, Sha256Digest, Storage, StorageKey};
use secrecy::{ExposeSecret, SecretString};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    pin::Pin,
    time::Duration,
};
use tokio::io::AsyncReadExt;

/// Unreferenced data younger than this is never collected (in-flight pushes).
pub(crate) const GRACE_S: i64 = 24 * 3600;
/// A scan lease; a scan running longer is retried.
const SCAN_LEASE_S: i64 = 20 * 60;
const SCAN_TIMEOUT_S: u32 = 15 * 60;
const TICK: Duration = Duration::from_secs(30);
/// Most tags evaluated by one cleanup run.
pub(crate) const MAX_CLEANUP_TAGS: i64 = 100_000;

pub(crate) fn spawn(pool: PgPool, registry: Registry) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut n: u64 = 0;
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                _ = registry.gc_now.notified() => {
                    if let Err(e) = gc(&pool, GRACE_S).await {
                        tracing::warn!(error = %e, "registry gc failed");
                    }
                    continue;
                }
            }
            signatures(&pool).await;
            scans(&pool, &registry).await;
            if n.is_multiple_of(10) {
                cleanup_due(&pool).await;
                if let Err(e) = db::expire_scans(&pool).await {
                    tracing::warn!(error = %e, "scan expiry failed");
                }
            }
            // Daily: GC, upload expiry and rescans of recently used images.
            if n.is_multiple_of(2880) {
                if let Err(e) = gc(&pool, GRACE_S).await {
                    tracing::warn!(error = %e, "registry gc failed");
                }
                if let Err(e) = db::queue_rescans(&pool, 1000).await {
                    tracing::warn!(error = %e, "rescan queue failed");
                }
            }
            n = n.wrapping_add(1);
        }
    });
}

/// Verify signatures of manifests not checked since their last change.
pub(crate) async fn signatures(pool: &PgPool) {
    let pending = match db::pending_signature_checks(pool, 100).await {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "signature checks unavailable");
            return;
        }
    };
    for check in pending {
        let Ok(digest) = check.digest.parse::<Digest>() else {
            continue;
        };
        if let Err(e) = signing::verify(pool, check.repository_id, check.project_id, &digest).await
        {
            tracing::warn!(error = %e, "signature check failed");
        }
    }
}

/// Run queued scans (a few per tick).
pub(crate) async fn scans(pool: &PgPool, registry: &Registry) {
    let Some(scanner) = registry.scanner.as_deref() else {
        return;
    };
    for _ in 0..4 {
        match scan_one(pool, registry, scanner).await {
            Ok(true) => {}
            Ok(false) => break,
            Err(e) => {
                tracing::warn!(error = %e, "scan failed");
                break;
            }
        }
    }
}

/// Claim and run one scan. `false` when nothing was queued.
pub(crate) async fn scan_one(
    pool: &PgPool,
    registry: &Registry,
    scanner: &dyn Scanner,
) -> anyhow::Result<bool> {
    let Some(job) = db::claim_scan(pool, SCAN_LEASE_S).await? else {
        return Ok(false);
    };
    let repository = name::join(&job.full_path, &job.name);
    let actions = BTreeSet::from([Action::Pull]);
    let principal = Principal {
        user_id: None,
        job_id: None,
        scanner: true,
    };
    let (token, _) = super::token::sign(
        registry,
        "bigit-scanner",
        vec![Access::repository(&repository, job.project_id, &actions)],
        principal,
        SCAN_LEASE_S,
    )
    .map_err(|_| anyhow::anyhow!("cannot sign the scanner token"))?;
    let token = SecretString::from(token);
    let image = format!("{}/{}@{}", registry.scan_address, repository, job.digest);
    match scanner.scan(&image, &token).await {
        Ok(bytes) => match trivy::parse_report(&bytes) {
            Ok(report) => {
                store(pool, job.id, &report).await?;
            }
            Err(_) => {
                db::fail_scan(
                    pool,
                    job.id,
                    "the scanner returned an invalid report",
                    false,
                )
                .await?
            }
        },
        Err(error) => db::fail_scan(pool, job.id, &error, false).await?,
    }
    Ok(true)
}

async fn store(pool: &PgPool, id: i64, report: &trivy::Report) -> anyhow::Result<()> {
    let findings: Vec<db::Finding> = report
        .findings
        .iter()
        .map(|f| db::Finding {
            severity: f.severity.as_str().to_owned(),
            severity_rank: f.severity.rank(),
            vulnerability_id: f.vulnerability_id.clone(),
            package_name: f.package_name.clone(),
            installed_version: f.installed_version.clone(),
            fixed_version: f.fixed_version.clone(),
            title: f.title.clone(),
            primary_url: f.primary_url.clone(),
            target: f.target.clone(),
        })
        .collect();
    let c = report.counts;
    db::finish_scan(
        pool,
        id,
        report.scanner_version.as_deref(),
        &db::Counts {
            critical: c.critical,
            high: c.high,
            medium: c.medium,
            low: c.low,
            unknown: c.unknown,
        },
        &findings,
    )
    .await?;
    Ok(())
}

/// Trivy in client mode against the Trivy server sidecar (REGISTRY.md "Scanning").
pub(crate) struct TrivyCli {
    binary: String,
    server: String,
}

impl TrivyCli {
    pub(crate) fn new(binary: String, server: String) -> Self {
        Self { binary, server }
    }

    async fn run(&self, image: &str, token: &SecretString) -> Result<Vec<u8>, String> {
        let cache = std::env::temp_dir().join("bigit-trivy");
        tokio::fs::create_dir_all(&cache)
            .await
            .map_err(|_| "cannot create the scanner cache".to_owned())?;
        let cache = cache.to_string_lossy().into_owned();
        let mut command = tokio::process::Command::new(&self.binary);
        command
            .args(trivy::arguments(
                &self.server,
                image,
                &cache,
                SCAN_TIMEOUT_S,
            ))
            .env_clear()
            .env("TRIVY_REGISTRY_TOKEN", token.expose_secret())
            .env("HOME", &cache)
            .env("TMPDIR", &cache)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        if let Some(path) = std::env::var_os("PATH") {
            command.env("PATH", path);
        }
        let mut child = command
            .spawn()
            .map_err(|_| "the scanner is not installed".to_owned())?;
        let mut stdout = child.stdout.take().ok_or("no scanner output")?;
        let mut stderr = child.stderr.take().ok_or("no scanner output")?;
        let work = async {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let limit = trivy::MAX_REPORT_BYTES as u64 + 1;
            let mut stdout = (&mut stdout).take(limit);
            let mut stderr = (&mut stderr).take(64 * 1024);
            let (a, b) = tokio::join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err));
            a.map_err(|_| "cannot read the scanner output".to_owned())?;
            let _ = b;
            let status = child
                .wait()
                .await
                .map_err(|_| "the scanner did not finish".to_owned())?;
            Ok::<_, String>((status, out, err))
        };
        let (status, out, err) =
            tokio::time::timeout(Duration::from_secs(u64::from(SCAN_TIMEOUT_S) + 60), work)
                .await
                .map_err(|_| "the scan timed out".to_owned())??;
        if out.len() > trivy::MAX_REPORT_BYTES {
            return Err("the scanner report is too large".into());
        }
        if !status.success() {
            // Trivy's last log line says why; it never contains the token.
            let text = String::from_utf8_lossy(&err);
            let line: String = text
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("the scanner failed")
                .chars()
                .filter(|c| !c.is_control())
                .take(300)
                .collect();
            return Err(line);
        }
        Ok(out)
    }
}

impl Scanner for TrivyCli {
    fn scan<'a>(
        &'a self,
        image: &'a str,
        token: &'a SecretString,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, String>> + Send + 'a>> {
        Box::pin(self.run(image, token))
    }
}

/// Run every due cleanup policy.
pub(crate) async fn cleanup_due(pool: &PgPool) {
    for _ in 0..100 {
        match db::claim_policy(pool).await {
            Ok(Some(policy)) => {
                let rules = cleanup::Rules {
                    keep_n: policy.keep_n,
                    older_than_days: policy.older_than_days,
                    name_regex_delete: policy.name_regex_delete,
                    name_regex_keep: policy.name_regex_keep,
                };
                match preview(pool, policy.project_id, &rules).await {
                    Ok(tags) => {
                        let ids: Vec<i64> = tags.iter().map(|t| t.id).collect();
                        if let Err(e) = db::apply_cleanup(pool, policy.project_id, &ids).await {
                            tracing::warn!(error = %e, "cleanup failed");
                        }
                    }
                    Err(e) => tracing::warn!(error = %e, "cleanup failed"),
                }
            }
            Ok(None) => break,
            Err(e) => {
                tracing::warn!(error = %e, "cleanup unavailable");
                break;
            }
        }
    }
}

/// The tags `rules` would delete now, per repository (keep-N counts per image).
pub(crate) async fn preview(
    pool: &PgPool,
    project: i64,
    rules: &cleanup::Rules,
) -> anyhow::Result<Vec<apidb::CleanupTag>> {
    let compiled = cleanup::compile(rules)?;
    let tags = apidb::cleanup_tags(pool, project, MAX_CLEANUP_TAGS).await?;
    let mut by_repo: BTreeMap<i64, Vec<apidb::CleanupTag>> = BTreeMap::new();
    for t in tags {
        by_repo.entry(t.repository_id).or_default().push(t);
    }
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let mut out = Vec::new();
    for (_, tags) in by_repo {
        let plain: Vec<cleanup::Tag> = tags
            .iter()
            .map(|t| cleanup::Tag {
                name: t.name.clone(),
                pushed_at: t.pushed_at,
            })
            .collect();
        for i in cleanup::select(&compiled, &plain, now) {
            out.push(tags[i].clone());
        }
    }
    Ok(out)
}

/// What one GC run removed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Collected {
    pub(crate) manifests: u64,
    pub(crate) links: u64,
    pub(crate) blobs: u64,
    pub(crate) bytes: u64,
    pub(crate) uploads: u64,
    /// Blob files without a row, left by a push whose transaction failed.
    pub(crate) orphans: u64,
}

fn sha(digest: &str) -> Option<Sha256Digest> {
    digest.parse::<Digest>().ok().map(|d| d.sha256())
}

/// One garbage collection run (skipped while another process runs one).
pub(crate) async fn gc(pool: &PgPool, grace_s: i64) -> anyhow::Result<Option<Collected>> {
    let mut lock = pool.acquire().await?;
    if !db::try_gc_lock(&mut lock).await? {
        return Ok(None);
    }
    let result = sweep(pool, grace_s).await;
    db::gc_unlock(&mut lock).await?;
    let collected = result?;
    tracing::info!(
        manifests = collected.manifests,
        links = collected.links,
        blobs = collected.blobs,
        bytes = collected.bytes,
        uploads = collected.uploads,
        orphans = collected.orphans,
        "registry gc finished"
    );
    Ok(Some(collected))
}

async fn sweep(pool: &PgPool, grace_s: i64) -> anyhow::Result<Collected> {
    let disk = storage()
        .await
        .map_err(|_| anyhow::anyhow!("storage unavailable"))?;
    let mut out = Collected {
        manifests: db::gc_manifests(pool, grace_s).await?,
        links: db::gc_links(pool, grace_s).await?,
        ..Collected::default()
    };
    loop {
        let candidates = db::gc_candidates(pool, grace_s, 500).await?;
        if candidates.is_empty() {
            break;
        }
        let mut removed_any = false;
        for digest in candidates {
            let mut tx = pool.begin().await?;
            bigit_db::registry::lock_digest(&mut tx, &digest).await?;
            if let Some(size) = db::gc_blob(&mut tx, &digest, grace_s).await? {
                if let Some(sha) = sha(&digest) {
                    disk.delete(&StorageKey::registry_blob(&sha)).await?;
                }
                out.blobs += 1;
                out.bytes += size.max(0) as u64;
                removed_any = true;
            }
            tx.commit().await?;
        }
        if !removed_any {
            break;
        }
    }
    // Abandoned upload sessions, then files no session owns (crashes mid-create).
    for id in db::expire_uploads(pool, grace_s).await? {
        if let Some(id) = RegistryUploadId::parse(&id) {
            disk.delete(&StorageKey::registry_upload(&id)).await?;
            out.uploads += 1;
        }
    }
    let stale = disk
        .stale_registry_uploads(Duration::from_secs(grace_s.max(0) as u64))
        .await?;
    for chunk in stale.chunks(500) {
        let ids: Vec<String> = chunk.iter().map(|i| i.to_string()).collect();
        let live = db::live_uploads(pool, &ids).await?;
        for id in chunk {
            if !live.contains(&id.to_string()) {
                disk.delete(&StorageKey::registry_upload(id)).await?;
                out.uploads += 1;
            }
        }
    }
    out.orphans = orphans(pool, disk, grace_s).await?;
    Ok(out)
}

/// Deletes blob files that have no row: a push puts the file in place before its
/// transaction commits. The push holds the digest lock until then, so checking again under
/// that lock never removes a file that is being published.
async fn orphans(
    pool: &PgPool,
    disk: &bigit_storage::LocalDisk,
    grace_s: i64,
) -> anyhow::Result<u64> {
    let grace = Duration::from_secs(grace_s.max(0) as u64);
    let mut removed = 0;
    for shard in 0..=u8::MAX {
        for chunk in disk.stale_registry_blobs(shard, grace).await?.chunks(500) {
            let digests: Vec<String> = chunk
                .iter()
                .map(|d| format!("sha256:{}", d.to_hex()))
                .collect();
            let mut conn = pool.acquire().await?;
            let known = db::known_blobs(&mut conn, &digests).await?;
            drop(conn);
            for (sha, digest) in chunk.iter().zip(&digests) {
                if known.contains(digest) {
                    continue;
                }
                let mut tx = pool.begin().await?;
                bigit_db::registry::lock_digest(&mut tx, digest).await?;
                if db::known_blobs(&mut tx, std::slice::from_ref(digest))
                    .await?
                    .is_empty()
                {
                    disk.delete(&StorageKey::registry_blob(sha)).await?;
                    removed += 1;
                }
                tx.commit().await?;
            }
        }
    }
    Ok(removed)
}
