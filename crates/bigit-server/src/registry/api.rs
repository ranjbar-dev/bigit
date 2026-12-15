//! Registry pages of the UI (docs/API.md "Registry and packages"): repositories and tags
//! with scan and signature badges, findings, cleanup policies, settings, trusted signing
//! keys and on-demand GC. Project endpoints authorize through `namespaces::Authorized`
//! (hidden → 404, below the role → 403, archived writes → 409).
use super::Registry;
use crate::{
    identity::{AdminSudo, Authorized as Identity},
    namespaces::{Authorized, Bucket},
};
use axum::{
    Extension, Json, Router,
    extract::{FromRequestParts, OriginalUri, Path, Query},
    http::{HeaderMap, HeaderValue, StatusCode as Status, request::Parts},
    response::{IntoResponse, Response},
};
use bigit_db::{
    PgPool,
    registry::{self as regdb, api as db, api::KeyScope},
};
use bigit_registry::{cleanup, cosign::PublicKey, manifest::ConfigSummary, name, trivy::Severity};
use bigit_server::registry_api::{
    self as api, CleanupPolicy, CleanupPolicyInput, CleanupPreview, CleanupPreviewTag,
    CreateSigningKey, ImageConfig, ImageLayer, ImageManifestEntry, ImageSignature, PlatformScan,
    RegistryPlatform, RegistryRepository, RegistrySettings, RegistrySettingsInput, RegistryTag,
    RegistryTagDetail, RegistryUser, ScanSummary, SignatureBadge, SigningKey, TagScan,
    Vulnerability,
};
use serde::Deserialize;
use std::collections::HashMap;

type Result<T> = std::result::Result<T, Status>;
const BAD: Status = Status::BAD_REQUEST;
const HIDDEN: Status = Status::NOT_FOUND;
const DB: Status = Status::INTERNAL_SERVER_ERROR;

pub(crate) fn register(app: Router) -> Router {
    let app = api::registry_repositories(app, repositories);
    let app = api::registry_repository(app, repository);
    let app = api::delete_registry_repository(app, delete_repository);
    let app = api::registry_tags(app, tags);
    let app = api::registry_tag(app, tag);
    let app = api::delete_registry_tag(app, delete_tag);
    let app = api::registry_tag_scan(app, tag_scan);
    let app = api::rescan_registry_tag(app, rescan);
    let app = api::registry_tag_vulnerabilities(app, vulnerabilities);
    let app = api::registry_tag_signatures(app, signatures);
    let app = api::registry_cleanup_policy(app, policy);
    let app = api::update_registry_cleanup_policy(app, save_policy);
    let app = api::registry_cleanup_preview(app, dry_run);
    let app = api::registry_settings(app, settings);
    let app = api::update_registry_settings(app, save_settings);
    let app = api::project_signing_keys(app, project_keys);
    let app = api::create_project_signing_key(app, create_project_key);
    let app = api::delete_project_signing_key(app, delete_project_key);
    let app = api::group_signing_keys(app, group_keys);
    let app = api::create_group_signing_key(app, create_group_key);
    let app = api::delete_group_signing_key(app, delete_group_key);
    let app = api::instance_signing_keys(app, instance_keys);
    let app = api::create_instance_signing_key(app, create_instance_key);
    let app = api::delete_instance_signing_key(app, delete_instance_key);
    api::registry_gc(app, gc)
}

/// The caller's address for audit events.
pub(crate) struct ClientIp(String);
impl<S: Sync> FromRequestParts<S> for ClientIp {
    type Rejection = Status;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self> {
        Ok(Self(crate::identity::client_ip(parts).to_string()))
    }
}

const REPORTER: i16 = 20;
const DEVELOPER: i16 = 30;
const MAINTAINER: i16 = 40;

/// A project the viewer may use at `minimum`, with its registry flags.
struct Project {
    id: i64,
    full_path: String,
    registry_enabled: bool,
}

async fn project(a: &Authorized, id: &str, minimum: i16) -> Result<Project> {
    let p = a.repository(id, minimum).await?;
    let r = regdb::project(&a.pool, p.id)
        .await
        .map_err(|_| DB)?
        .ok_or(HIDDEN)?;
    Ok(Project {
        id: p.id,
        full_path: p.full_path,
        registry_enabled: r.registry_enabled,
    })
}

/// A project whose registry is on (the registry pages 404 otherwise, like GitLab).
async fn registry_project(a: &Authorized, id: &str, minimum: i16) -> Result<Project> {
    let p = project(a, id, minimum).await?;
    if !p.registry_enabled {
        return Err(HIDDEN);
    }
    Ok(p)
}

async fn repo_row(a: &Authorized, p: &Project, rid: i64) -> Result<db::Repository> {
    db::repository(&a.pool, p.id, rid)
        .await
        .map_err(|_| DB)?
        .ok_or(HIDDEN)
}

fn host() -> String {
    crate::ci::registry_host()
}

fn repository_json(p: &Project, r: db::Repository) -> RegistryRepository {
    let path = name::join(&p.full_path, &r.name);
    RegistryRepository {
        id: r.id,
        project_id: p.id,
        location: format!("{}/{path}", host()),
        path,
        name: r.name,
        tags_count: r.tags_count,
        created_at: r.created_at,
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct IdPage {
    cursor: Option<i64>,
    per_page: Option<i64>,
}

fn size(per_page: Option<i64>) -> Result<i64> {
    let n = per_page.unwrap_or(20);
    if !(1..=100).contains(&n) {
        return Err(BAD);
    }
    Ok(n)
}

fn paged<T: serde::Serialize>(
    mut rows: Vec<T>,
    n: i64,
    cursor: impl FnOnce(&T) -> String,
    uri: &OriginalUri,
) -> Result<Response> {
    let mut headers = HeaderMap::new();
    if rows.len() as i64 > n {
        rows.truncate(n as usize);
        let next = cursor(rows.last().ok_or(DB)?);
        let encoded: String = next
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect();
        headers.insert(
            "x-next-cursor",
            HeaderValue::from_str(&encoded).map_err(|_| BAD)?,
        );
        let link = format!(
            "<{}?per_page={n}&cursor={encoded}>; rel=\"next\"",
            uri.0.path()
        );
        headers.insert("link", HeaderValue::from_str(&link).map_err(|_| BAD)?);
    }
    Ok((headers, Json(rows)).into_response())
}

async fn repositories(
    a: Authorized,
    Path(id): Path<String>,
    Query(page): Query<IdPage>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = registry_project(&a, &id, REPORTER).await?;
    let n = size(page.per_page)?;
    let cursor = page.cursor.unwrap_or(0);
    if cursor < 0 {
        return Err(BAD);
    }
    let rows = db::repositories(&a.pool, p.id, cursor, n + 1)
        .await
        .map_err(|_| DB)?;
    let rows: Vec<RegistryRepository> = rows.into_iter().map(|r| repository_json(&p, r)).collect();
    paged(rows, n, |r| r.id.to_string(), &uri)
}

async fn repository(
    a: Authorized,
    Path((id, rid)): Path<(String, i64)>,
) -> Result<Json<RegistryRepository>> {
    let p = registry_project(&a, &id, REPORTER).await?;
    let r = repo_row(&a, &p, rid).await?;
    Ok(Json(repository_json(&p, r)))
}

async fn delete_repository(
    a: Authorized,
    ClientIp(ip): ClientIp,
    Path((id, rid)): Path<(String, i64)>,
) -> Result<Status> {
    let p = registry_project(&a, &id, MAINTAINER).await?;
    if !db::delete_repository(&a.pool, p.id, rid, a.viewer, &ip)
        .await
        .map_err(|_| DB)?
    {
        return Err(HIDDEN);
    }
    Ok(Status::NO_CONTENT)
}

// ---------------------------------------------------------------------------------------
// Tags.

fn platform(value: &serde_json::Value) -> Option<RegistryPlatform> {
    Some(RegistryPlatform {
        os: value.get("os")?.as_str()?.to_owned(),
        architecture: value.get("architecture")?.as_str()?.to_owned(),
        variant: value
            .get("variant")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        digest: None,
    })
}

fn config(value: Option<&serde_json::Value>) -> Option<ImageConfig> {
    let s: ConfigSummary = serde_json::from_value(value?.clone()).ok()?;
    Some(ImageConfig {
        architecture: s.architecture,
        os: s.os,
        variant: s.variant,
        created: s.created,
        labels: s.labels,
    })
}

fn summary(scan: Option<&db::Scan>) -> ScanSummary {
    match scan {
        Some(s) => ScanSummary {
            status: s.status.clone(),
            scanner_version: s.scanner_version.clone(),
            scanned_at: s.scanned_at.clone(),
            error: s.error.clone(),
            critical: s.critical,
            high: s.high,
            medium: s.medium,
            low: s.low,
            unknown: s.unknown,
        },
        None => ScanSummary {
            status: "not_scanned".into(),
            scanner_version: None,
            scanned_at: None,
            error: None,
            critical: 0,
            high: 0,
            medium: 0,
            low: 0,
            unknown: 0,
        },
    }
}

/// An index's summary: the least advanced platform state and the highest counts.
fn combined(children: &[ScanSummary]) -> ScanSummary {
    let mut out = summary(None);
    if children.is_empty() {
        return out;
    }
    let order = |s: &str| match s {
        "pending" => 0,
        "scanning" => 1,
        "failed" => 2,
        "not_scanned" => 3,
        "done" => 4,
        _ => 5, // unsupported
    };
    let worst = children
        .iter()
        .map(|c| c.status.as_str())
        .min_by_key(|s| order(s))
        .unwrap_or("not_scanned");
    out.status = worst.to_owned();
    for c in children {
        out.critical = out.critical.max(c.critical);
        out.high = out.high.max(c.high);
        out.medium = out.medium.max(c.medium);
        out.low = out.low.max(c.low);
        out.unknown = out.unknown.max(c.unknown);
        if out.scanned_at.is_none() {
            out.scanned_at = c.scanned_at.clone();
            out.scanner_version = c.scanner_version.clone();
        }
    }
    out
}

fn badge(checked: bool, signatures: &[&db::Signature]) -> SignatureBadge {
    if let Some(s) = signatures.iter().find(|s| s.verified) {
        return SignatureBadge {
            status: "verified".into(),
            key_id: s.key_id,
            key_name: s.key_name.clone(),
            checked_at: Some(s.checked_at.clone()),
        };
    }
    SignatureBadge {
        status: if !checked {
            "pending"
        } else if signatures.is_empty() {
            "unsigned"
        } else {
            "unknown_key"
        }
        .into(),
        key_id: None,
        key_name: None,
        checked_at: signatures.first().map(|s| s.checked_at.clone()),
    }
}

/// Everything the tag list and detail show, loaded in three batched queries.
struct Badges {
    children: HashMap<String, Vec<db::Reference>>,
    scans: HashMap<String, db::Scan>,
    signatures: Vec<db::Signature>,
}

async fn badges(pool: &PgPool, repository: i64, digests: &[String]) -> Result<Badges> {
    let refs = db::references(pool, repository, digests, Some("manifest"))
        .await
        .map_err(|_| DB)?;
    let mut all: Vec<String> = digests.to_vec();
    let mut children: HashMap<String, Vec<db::Reference>> = HashMap::new();
    for r in refs {
        all.push(r.digest.clone());
        children
            .entry(r.manifest_digest.clone())
            .or_default()
            .push(r);
    }
    let scans = db::scans(pool, repository, &all)
        .await
        .map_err(|_| DB)?
        .into_iter()
        .map(|s| (s.manifest_digest.clone(), s))
        .collect();
    let signatures = db::signatures(pool, repository, digests)
        .await
        .map_err(|_| DB)?;
    Ok(Badges {
        children,
        scans,
        signatures,
    })
}

/// An index entry for an attestation (BuildKit's provenance and SBOM manifests, which
/// `docker build` adds by default): its platform is `unknown/unknown`. It is no platform of
/// the image and is never scanned.
fn attestation(child: &db::Reference) -> bool {
    child
        .platform
        .as_ref()
        .and_then(platform)
        .is_some_and(|p| p.os == "unknown" && p.architecture == "unknown")
}

impl Badges {
    fn platforms(&self, t: &db::Tag) -> Vec<RegistryPlatform> {
        match self.children.get(&t.digest) {
            Some(children) => children
                .iter()
                .filter(|c| !attestation(c))
                .filter_map(|c| {
                    let mut p = platform(c.platform.as_ref()?)?;
                    p.digest = Some(c.digest.clone());
                    Some(p)
                })
                .collect(),
            None => t.config.as_ref().and_then(platform).into_iter().collect(),
        }
    }
    fn scan(&self, digest: &str) -> ScanSummary {
        match self.children.get(digest) {
            Some(children) => combined(
                &children
                    .iter()
                    .filter(|c| {
                        self.scans.contains_key(&c.digest)
                            || (c.platform.is_some() && !attestation(c))
                    })
                    .map(|c| summary(self.scans.get(&c.digest)))
                    .collect::<Vec<_>>(),
            ),
            None => summary(self.scans.get(digest)),
        }
    }
    fn signature(&self, t: &db::Tag) -> SignatureBadge {
        let own: Vec<&db::Signature> = self
            .signatures
            .iter()
            .filter(|s| s.manifest_digest == t.digest)
            .collect();
        badge(t.signatures_checked, &own)
    }
}

fn tag_json(path: &str, t: &db::Tag, b: &Badges) -> RegistryTag {
    RegistryTag {
        name: t.name.clone(),
        path: format!("{path}:{}", t.name),
        location: format!("{}/{path}:{}", host(), t.name),
        digest: t.digest.clone(),
        media_type: t.media_type.clone(),
        artifact_type: t.artifact_type.clone(),
        total_size: t.total_size,
        created_at: t.pushed_at.clone(),
        pushed_by: match (t.pushed_by, &t.pushed_by_username) {
            (Some(id), Some(username)) => Some(RegistryUser {
                id,
                username: username.clone(),
                name: t.pushed_by_name.clone().unwrap_or_default(),
                avatar_path: t.pushed_by_avatar_path.clone(),
            }),
            _ => None,
        },
        last_pulled_at: t.last_pulled_at.clone(),
        platforms: b.platforms(t),
        scan: b.scan(&t.digest),
        signature: b.signature(t),
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct NamePage {
    cursor: Option<String>,
    per_page: Option<i64>,
}

async fn tags(
    a: Authorized,
    Path((id, rid)): Path<(String, i64)>,
    Query(page): Query<NamePage>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = registry_project(&a, &id, REPORTER).await?;
    let r = repo_row(&a, &p, rid).await?;
    let n = size(page.per_page)?;
    let after = page.cursor.unwrap_or_default();
    if after.len() > 128 {
        return Err(BAD);
    }
    let rows = db::tags(&a.pool, r.id, &after, n + 1)
        .await
        .map_err(|_| DB)?;
    let digests: Vec<String> = rows.iter().map(|t| t.digest.clone()).collect();
    let b = badges(&a.pool, r.id, &digests).await?;
    let path = name::join(&p.full_path, &r.name);
    let out: Vec<RegistryTag> = rows.iter().map(|t| tag_json(&path, t, &b)).collect();
    paged(out, n, |t| t.name.clone(), &uri)
}

struct Found {
    repository: i64,
    path: String,
    tag: db::Tag,
}

async fn find_tag(
    a: &Authorized,
    id: &str,
    rid: i64,
    tag: &str,
    minimum: i16,
) -> Result<(Project, Found)> {
    let p = registry_project(a, id, minimum).await?;
    let r = repo_row(a, &p, rid).await?;
    if !name::valid_tag(tag) {
        return Err(HIDDEN);
    }
    let t = db::tag(&a.pool, r.id, tag)
        .await
        .map_err(|_| DB)?
        .ok_or(HIDDEN)?;
    let path = name::join(&p.full_path, &r.name);
    Ok((
        p,
        Found {
            repository: r.id,
            path,
            tag: t,
        },
    ))
}

async fn tag(
    a: Authorized,
    Path((id, rid, tag)): Path<(String, i64, String)>,
) -> Result<Json<RegistryTagDetail>> {
    let (_, f) = find_tag(&a, &id, rid, &tag, REPORTER).await?;
    let digests = vec![f.tag.digest.clone()];
    let b = badges(&a.pool, f.repository, &digests).await?;
    let refs = db::references(&a.pool, f.repository, &digests, None)
        .await
        .map_err(|_| DB)?;
    let mut layers = Vec::new();
    let mut manifests = Vec::new();
    for r in refs {
        if r.kind == "manifest" {
            manifests.push(ImageManifestEntry {
                scan: summary(b.scans.get(&r.digest)),
                platform: r.platform.as_ref().and_then(platform),
                config: config(r.config.as_ref()),
                digest: r.digest,
                media_type: r.media_type,
                size: r.size,
            });
        } else {
            layers.push(ImageLayer {
                digest: r.digest,
                media_type: r.media_type,
                size: r.size,
            });
        }
    }
    Ok(Json(RegistryTagDetail {
        tag: tag_json(&f.path, &f.tag, &b),
        config: config(f.tag.config.as_ref()),
        layers,
        manifests,
        subject_digest: f.tag.subject_digest.clone(),
        annotations: f.tag.annotations.clone(),
    }))
}

async fn delete_tag(
    a: Authorized,
    ClientIp(ip): ClientIp,
    Path((id, rid, tag)): Path<(String, i64, String)>,
) -> Result<Status> {
    let (p, f) = find_tag(&a, &id, rid, &tag, MAINTAINER).await?;
    if !regdb::delete_tag(
        &a.pool,
        f.repository,
        p.id,
        &f.tag.name,
        Some(a.viewer),
        Some(&ip),
    )
    .await
    .map_err(|_| DB)?
    {
        return Err(HIDDEN);
    }
    Ok(Status::NO_CONTENT)
}

async fn tag_scans(a: &Authorized, f: &Found) -> Result<TagScan> {
    let digests = vec![f.tag.digest.clone()];
    let b = badges(&a.pool, f.repository, &digests).await?;
    let platforms = b
        .children
        .get(&f.tag.digest)
        .map(|children| {
            children
                .iter()
                .filter(|c| !attestation(c))
                .map(|c| PlatformScan {
                    digest: c.digest.clone(),
                    platform: c.platform.as_ref().and_then(platform),
                    summary: summary(b.scans.get(&c.digest)),
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(TagScan {
        summary: b.scan(&f.tag.digest),
        platforms,
    })
}

async fn tag_scan(
    a: Authorized,
    Path((id, rid, tag)): Path<(String, i64, String)>,
) -> Result<Json<TagScan>> {
    let (_, f) = find_tag(&a, &id, rid, &tag, REPORTER).await?;
    Ok(Json(tag_scans(&a, &f).await?))
}

async fn rescan(
    a: Authorized,
    Path((id, rid, tag)): Path<(String, i64, String)>,
) -> Result<(Status, Json<TagScan>)> {
    let (_, f) = find_tag(&a, &id, rid, &tag, DEVELOPER).await?;
    a.limit(Bucket::Edit).await?;
    let mut digests = vec![f.tag.digest.clone()];
    for r in db::references(&a.pool, f.repository, &digests, Some("manifest"))
        .await
        .map_err(|_| DB)?
    {
        digests.push(r.digest);
    }
    db::rescan(&a.pool, f.repository, &digests)
        .await
        .map_err(|_| DB)?;
    Ok((Status::ACCEPTED, Json(tag_scans(&a, &f).await?)))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct FindingPage {
    digest: Option<String>,
    severity: Option<String>,
    cursor: Option<i32>,
    per_page: Option<i64>,
}

async fn vulnerabilities(
    a: Authorized,
    Path((id, rid, tag)): Path<(String, i64, String)>,
    Query(page): Query<FindingPage>,
    uri: OriginalUri,
) -> Result<Response> {
    let (_, f) = find_tag(&a, &id, rid, &tag, REPORTER).await?;
    let n = size(page.per_page)?;
    let after = page.cursor.unwrap_or(-1);
    if after < -1 {
        return Err(BAD);
    }
    let mut severities = Vec::new();
    if let Some(list) = page.severity.as_deref().filter(|s| !s.is_empty()) {
        for s in list.split(',') {
            let s = s.trim().to_ascii_uppercase();
            if !matches!(
                s.as_str(),
                "CRITICAL" | "HIGH" | "MEDIUM" | "LOW" | "UNKNOWN"
            ) {
                return Err(BAD);
            }
            severities.push(Severity::parse(&s).as_str().to_owned());
        }
    }
    // The tag's own manifest, or one platform of an index (the first by default).
    let children: Vec<String> = db::references(
        &a.pool,
        f.repository,
        std::slice::from_ref(&f.tag.digest),
        Some("manifest"),
    )
    .await
    .map_err(|_| DB)?
    .into_iter()
    .map(|r| r.digest)
    .collect();
    let digest = match page.digest {
        Some(d) if d == f.tag.digest || children.contains(&d) => d,
        Some(_) => return Err(HIDDEN),
        None => children
            .first()
            .cloned()
            .unwrap_or_else(|| f.tag.digest.clone()),
    };
    let scan = db::scans(&a.pool, f.repository, std::slice::from_ref(&digest))
        .await
        .map_err(|_| DB)?
        .into_iter()
        .find(|s| s.status == "done")
        .ok_or(HIDDEN)?;
    let rows = db::vulnerabilities(&a.pool, scan.id, &severities, after, n + 1)
        .await
        .map_err(|_| DB)?;
    let positions: Vec<i32> = rows.iter().map(|v| v.position).collect();
    let out: Vec<(i32, Vulnerability)> = rows
        .into_iter()
        .zip(positions)
        .map(|(v, pos)| {
            (
                pos,
                Vulnerability {
                    vulnerability_id: v.vulnerability_id,
                    package_name: v.package_name,
                    installed_version: v.installed_version,
                    fixed_version: v.fixed_version,
                    severity: v.severity,
                    title: v.title,
                    url: v.primary_url,
                    target: v.target,
                },
            )
        })
        .collect();
    let next = if out.len() as i64 > n {
        out.get(n as usize - 1).map(|(p, _)| *p)
    } else {
        None
    };
    let list: Vec<Vulnerability> = out.into_iter().map(|(_, v)| v).collect();
    paged(list, n, |_| next.unwrap_or_default().to_string(), &uri)
}

async fn signatures(
    a: Authorized,
    Path((id, rid, tag)): Path<(String, i64, String)>,
) -> Result<Json<Vec<ImageSignature>>> {
    let (_, f) = find_tag(&a, &id, rid, &tag, REPORTER).await?;
    let mut digests = vec![f.tag.digest.clone()];
    for r in db::references(&a.pool, f.repository, &digests, Some("manifest"))
        .await
        .map_err(|_| DB)?
    {
        digests.push(r.digest);
    }
    let rows = db::signatures(&a.pool, f.repository, &digests)
        .await
        .map_err(|_| DB)?;
    Ok(Json(
        rows.into_iter()
            .map(|s| ImageSignature {
                manifest_digest: s.manifest_digest,
                signature_digest: s.sig_digest,
                verified: s.verified,
                key_id: s.key_id,
                key_name: s.key_name,
                checked_at: s.checked_at,
            })
            .collect(),
    ))
}

// ---------------------------------------------------------------------------------------
// Cleanup policy.

fn older_than(days: Option<i32>) -> Option<String> {
    days.map(|d| format!("{d}d"))
}

fn policy_json(p: db::Policy) -> CleanupPolicy {
    CleanupPolicy {
        enabled: p.enabled,
        cadence: p.cadence,
        keep_n: p.keep_n,
        older_than: older_than(p.older_than_days),
        name_regex: p.name_regex_delete,
        name_regex_keep: p.name_regex_keep,
        next_run_at: p.next_run_at,
        last_run_at: p.last_run_at,
        last_run_deleted: p.last_run_deleted,
    }
}

/// Validate a policy (cadence, enumerated values and the regexes).
fn validate(input: &CleanupPolicyInput) -> Result<(db::PolicyInput, cleanup::Rules)> {
    let cadence_days = cleanup::cadence_days(&input.cadence).ok_or(BAD)?;
    let older_than_days = match input.older_than.as_deref() {
        None => None,
        Some(text) => Some(
            text.strip_suffix('d')
                .and_then(|d| d.parse::<i32>().ok())
                .ok_or(BAD)?,
        ),
    };
    let clean = |s: &Option<String>| s.clone().filter(|v| !v.is_empty());
    let rules = cleanup::Rules {
        keep_n: input.keep_n,
        older_than_days,
        name_regex_delete: clean(&input.name_regex),
        name_regex_keep: clean(&input.name_regex_keep),
    };
    cleanup::compile(&rules).map_err(|_| BAD)?;
    Ok((
        db::PolicyInput {
            enabled: input.enabled,
            cadence: input.cadence.clone(),
            cadence_days,
            keep_n: rules.keep_n,
            older_than_days: rules.older_than_days,
            name_regex_delete: rules.name_regex_delete.clone(),
            name_regex_keep: rules.name_regex_keep.clone(),
        },
        rules,
    ))
}

async fn policy(a: Authorized, Path(id): Path<String>) -> Result<Json<CleanupPolicy>> {
    let p = project(&a, &id, MAINTAINER).await?;
    Ok(Json(
        match db::policy(&a.pool, p.id).await.map_err(|_| DB)? {
            Some(row) => policy_json(row),
            // GitLab's defaults for a new policy (disabled, nothing matched).
            None => CleanupPolicy {
                enabled: false,
                cadence: "1d".into(),
                keep_n: Some(10),
                older_than: Some("90d".into()),
                name_regex: None,
                name_regex_keep: None,
                next_run_at: None,
                last_run_at: None,
                last_run_deleted: None,
            },
        },
    ))
}

async fn save_policy(
    a: Authorized,
    ClientIp(ip): ClientIp,
    Path(id): Path<String>,
    Json(input): Json<CleanupPolicyInput>,
) -> Result<Json<CleanupPolicy>> {
    let p = project(&a, &id, MAINTAINER).await?;
    let (row, _) = validate(&input)?;
    a.limit(Bucket::Edit).await?;
    let saved = db::save_policy(&a.pool, p.id, &row, a.viewer, &ip)
        .await
        .map_err(|_| DB)?;
    Ok(Json(policy_json(saved)))
}

async fn dry_run(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<CleanupPolicyInput>,
) -> Result<Json<CleanupPreview>> {
    let p = project(&a, &id, MAINTAINER).await?;
    let (_, rules) = validate(&input)?;
    a.limit(Bucket::Edit).await?;
    let tags = super::tasks::preview(&a.pool, p.id, &rules)
        .await
        .map_err(|_| DB)?;
    let total = tags.len() as i64;
    Ok(Json(CleanupPreview {
        total,
        tags: tags
            .into_iter()
            .take(1000)
            .map(|t| CleanupPreviewTag {
                repository_id: t.repository_id,
                repository_path: name::join(&p.full_path, &t.repository),
                name: t.name,
                created_at: time::OffsetDateTime::from_unix_timestamp(t.pushed_at)
                    .ok()
                    .and_then(|d| {
                        d.format(&time::format_description::well_known::Rfc3339)
                            .ok()
                    })
                    .unwrap_or_default(),
            })
            .collect(),
    }))
}

// ---------------------------------------------------------------------------------------
// Settings.

fn settings_json(
    p: &Project,
    s: db::Settings,
    registry: Option<Extension<Registry>>,
) -> RegistrySettings {
    RegistrySettings {
        registry_enabled: s.registry_enabled,
        require_signed_images: s.require_signed_images,
        storage_size: s.storage_size,
        quota_bytes: registry.map_or(0, |Extension(r)| r.project_quota),
        registry_host: host(),
        image_prefix: format!("{}/{}", host(), p.full_path),
    }
}

async fn settings(
    a: Authorized,
    registry: Option<Extension<Registry>>,
    Path(id): Path<String>,
) -> Result<Json<RegistrySettings>> {
    let p = project(&a, &id, REPORTER).await?;
    let s = db::settings(&a.pool, p.id).await.map_err(|_| DB)?;
    Ok(Json(settings_json(&p, s, registry)))
}

async fn save_settings(
    a: Authorized,
    registry: Option<Extension<Registry>>,
    ClientIp(ip): ClientIp,
    Path(id): Path<String>,
    Json(input): Json<RegistrySettingsInput>,
) -> Result<Json<RegistrySettings>> {
    let p = project(&a, &id, MAINTAINER).await?;
    a.limit(Bucket::Edit).await?;
    let s = db::update_settings(
        &a.pool,
        p.id,
        input.registry_enabled,
        input.require_signed_images,
        a.viewer,
        &ip,
    )
    .await
    .map_err(|_| DB)?;
    Ok(Json(settings_json(&p, s, registry)))
}

// ---------------------------------------------------------------------------------------
// Trusted signing keys.

fn key_json(k: db::SigningKey) -> SigningKey {
    let scope = if k.project_id.is_some() {
        "project"
    } else if k.group_id.is_some() {
        "group"
    } else {
        "instance"
    };
    SigningKey {
        id: k.id,
        name: k.name,
        algorithm: k.algorithm,
        fingerprint: k.fingerprint,
        public_key: k.public_key_pem,
        scope: scope.into(),
        created_at: k.created_at,
    }
}

async fn list_keys(
    pool: &PgPool,
    scope: KeyScope,
    page: IdPage,
    uri: &OriginalUri,
) -> Result<Response> {
    let n = size(page.per_page)?;
    let cursor = page.cursor.unwrap_or(0);
    if cursor < 0 {
        return Err(BAD);
    }
    let rows = db::keys(pool, scope, cursor, n + 1).await.map_err(|_| DB)?;
    let rows: Vec<SigningKey> = rows.into_iter().map(key_json).collect();
    paged(rows, n, |k| k.id.to_string(), uri)
}

async fn add_key(
    pool: &PgPool,
    scope: KeyScope,
    input: CreateSigningKey,
    actor: i64,
    ip: &str,
) -> Result<(Status, Json<SigningKey>)> {
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err(BAD);
    }
    let key = PublicKey::from_pem(&input.public_key).map_err(|_| BAD)?;
    let pem = key.to_pem();
    let fingerprint = key.fingerprint();
    let row = db::add_key(
        pool,
        scope,
        db::NewKey {
            name,
            algorithm: key.algorithm(),
            public_key_pem: &pem,
            fingerprint: &fingerprint,
        },
        actor,
        ip,
    )
    .await
    .map_err(|_| DB)?
    .ok_or(Status::CONFLICT)?;
    Ok((Status::CREATED, Json(key_json(row))))
}

async fn project_keys(
    a: Authorized,
    Path(id): Path<String>,
    Query(page): Query<IdPage>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = project(&a, &id, MAINTAINER).await?;
    list_keys(&a.pool, KeyScope::Project(p.id), page, &uri).await
}

async fn create_project_key(
    a: Authorized,
    ClientIp(ip): ClientIp,
    Path(id): Path<String>,
    Json(input): Json<CreateSigningKey>,
) -> Result<(Status, Json<SigningKey>)> {
    let p = project(&a, &id, MAINTAINER).await?;
    a.limit(Bucket::Edit).await?;
    add_key(&a.pool, KeyScope::Project(p.id), input, a.viewer, &ip).await
}

async fn delete_project_key(
    a: Authorized,
    ClientIp(ip): ClientIp,
    Path((id, key)): Path<(String, i64)>,
) -> Result<Status> {
    let p = project(&a, &id, MAINTAINER).await?;
    if !db::delete_key(&a.pool, KeyScope::Project(p.id), key, a.viewer, &ip)
        .await
        .map_err(|_| DB)?
    {
        return Err(HIDDEN);
    }
    Ok(Status::NO_CONTENT)
}

/// The group, if the viewer maintains it (hidden groups are 404).
async fn group(a: &Authorized, id: i64) -> Result<i64> {
    let (level, internal) = db::group_level(&a.pool, a.viewer, id)
        .await
        .map_err(|_| DB)?
        .ok_or(HIDDEN)?;
    if level < 10 && !internal {
        return Err(HIDDEN);
    }
    if level < MAINTAINER {
        return Err(Status::FORBIDDEN);
    }
    Ok(id)
}

async fn group_keys(
    a: Authorized,
    Path(id): Path<i64>,
    Query(page): Query<IdPage>,
    uri: OriginalUri,
) -> Result<Response> {
    let g = group(&a, id).await?;
    list_keys(&a.pool, KeyScope::Group(g), page, &uri).await
}

async fn create_group_key(
    a: Authorized,
    ClientIp(ip): ClientIp,
    Path(id): Path<i64>,
    Json(input): Json<CreateSigningKey>,
) -> Result<(Status, Json<SigningKey>)> {
    let g = group(&a, id).await?;
    a.limit(Bucket::Edit).await?;
    add_key(&a.pool, KeyScope::Group(g), input, a.viewer, &ip).await
}

async fn delete_group_key(
    a: Authorized,
    ClientIp(ip): ClientIp,
    Path((id, key)): Path<(i64, i64)>,
) -> Result<Status> {
    let g = group(&a, id).await?;
    if !db::delete_key(&a.pool, KeyScope::Group(g), key, a.viewer, &ip)
        .await
        .map_err(|_| DB)?
    {
        return Err(HIDDEN);
    }
    Ok(Status::NO_CONTENT)
}

type Admin = Identity<AdminSudo>;

async fn instance_keys(
    auth: Admin,
    Query(page): Query<IdPage>,
    uri: OriginalUri,
) -> Result<Response> {
    list_keys(&auth.pool, KeyScope::Instance, page, &uri).await
}

async fn create_instance_key(
    auth: Admin,
    Json(input): Json<CreateSigningKey>,
) -> Result<(Status, Json<SigningKey>)> {
    let actor = auth.principal()?.user_id;
    add_key(&auth.pool, KeyScope::Instance, input, actor, auth.ip()).await
}

async fn delete_instance_key(auth: Admin, Path(key): Path<i64>) -> Result<Status> {
    let actor = auth.principal()?.user_id;
    if !db::delete_key(&auth.pool, KeyScope::Instance, key, actor, auth.ip())
        .await
        .map_err(|_| DB)?
    {
        return Err(HIDDEN);
    }
    Ok(Status::NO_CONTENT)
}

async fn gc(auth: Admin, registry: Option<Extension<Registry>>) -> Result<Status> {
    let actor = auth.principal()?.user_id;
    let Some(Extension(registry)) = registry else {
        return Err(HIDDEN);
    };
    regdb::maintenance::audit_gc(&auth.pool, actor, auth.ip())
        .await
        .map_err(|_| DB)?;
    registry.gc_now.notify_one();
    Ok(Status::ACCEPTED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn child(index: &str, digest: &str, os: &str, architecture: &str) -> db::Reference {
        db::Reference {
            manifest_digest: index.into(),
            kind: "manifest".into(),
            digest: digest.into(),
            media_type: "application/vnd.oci.image.manifest.v1+json".into(),
            size: 500,
            platform: Some(json!({"os": os, "architecture": architecture})),
            config: None,
        }
    }

    fn scan(digest: &str, status: &str, high: i32) -> db::Scan {
        db::Scan {
            id: 1,
            manifest_digest: digest.into(),
            status: status.into(),
            scanner_version: Some("0.60.0".into()),
            error: None,
            scanned_at: Some("2026-12-14T11:00:00Z".into()),
            critical: 0,
            high,
            medium: 0,
            low: 0,
            unknown: 0,
        }
    }

    fn tag(digest: &str) -> db::Tag {
        db::Tag {
            name: "v1".into(),
            digest: digest.into(),
            media_type: "application/vnd.oci.image.index.v1+json".into(),
            size: 856,
            total_size: 1000,
            artifact_type: None,
            subject_digest: None,
            config: None,
            annotations: None,
            pushed_at: "2026-12-14T11:00:00Z".into(),
            pushed_by: None,
            pushed_by_username: None,
            pushed_by_name: None,
            pushed_by_avatar_path: None,
            last_pulled_at: None,
            signatures_checked: true,
        }
    }

    /// `docker build` (BuildKit) pushes an index with the image and an `unknown/unknown`
    /// provenance attestation, which is never scanned: the tag's scan is the image's.
    #[test]
    fn attestation_entries_are_neither_platforms_nor_scanned() {
        let b = Badges {
            children: HashMap::from([(
                "sha256:index".to_owned(),
                vec![
                    child("sha256:index", "sha256:image", "linux", "amd64"),
                    child("sha256:index", "sha256:attestation", "unknown", "unknown"),
                ],
            )]),
            scans: HashMap::from([("sha256:image".to_owned(), scan("sha256:image", "done", 2))]),
            signatures: Vec::new(),
        };
        let summary = b.scan("sha256:index");
        assert_eq!(summary.status, "done");
        assert_eq!(summary.high, 2);
        let platforms = b.platforms(&tag("sha256:index"));
        assert_eq!(platforms.len(), 1);
        assert_eq!(platforms[0].os, "linux");
        assert_eq!(platforms[0].digest.as_deref(), Some("sha256:image"));
    }

    /// A real platform without a scan still holds the index summary back.
    #[test]
    fn an_unscanned_platform_still_counts() {
        let b = Badges {
            children: HashMap::from([(
                "sha256:index".to_owned(),
                vec![
                    child("sha256:index", "sha256:amd64", "linux", "amd64"),
                    child("sha256:index", "sha256:arm64", "linux", "arm64"),
                ],
            )]),
            scans: HashMap::from([("sha256:amd64".to_owned(), scan("sha256:amd64", "done", 0))]),
            signatures: Vec::new(),
        };
        assert_eq!(b.scan("sha256:index").status, "not_scanned");
    }
}
