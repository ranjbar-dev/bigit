//! Package pages of the UI (docs/API.md "Registry and packages"): the package list with
//! keyset pagination and filters, package details, deletes of versions and files
//! (Maintainer+, audited), downloads, and the project's package setting. Endpoints
//! authorize through `namespaces::Authorized` (hidden → 404, below the role → 403,
//! archived writes → 409); with packages turned off the package pages are not found.
use super::Settings;
use crate::namespaces::Authorized;
use axum::{
    Json, Router,
    extract::{FromRequestParts, OriginalUri, Path, Query},
    http::{HeaderMap, HeaderValue, StatusCode as Status, request::Parts},
    response::{IntoResponse, Response},
};
use bigit_db::packages::{self as pdb, api as db};
use bigit_registry::packages::PackageType;
use bigit_server::packages_api::{
    self as api, Package, PackageDetail, PackageFile, PackagePipeline, PackageSettings,
    PackageSettingsInput, PackageUser, PackageVersion,
};
use serde::Deserialize;

type Result<T> = std::result::Result<T, Status>;
const BAD: Status = Status::BAD_REQUEST;
const HIDDEN: Status = Status::NOT_FOUND;
const DB: Status = Status::INTERNAL_SERVER_ERROR;
const REPORTER: i16 = 20;
const MAINTAINER: i16 = 40;

pub(crate) fn register(app: Router) -> Router {
    let app = api::package_settings(app, settings);
    let app = api::update_package_settings(app, save_settings);
    let app = api::project_packages(app, list);
    let app = api::project_package(app, detail);
    let app = api::delete_project_package(app, remove);
    let app = api::delete_package_file(app, remove_file);
    api::download_package_file(app, download)
}

/// The caller's address and the request's package settings.
pub(crate) struct Caller {
    ip: String,
    settings: Settings,
}
impl<S: Sync> FromRequestParts<S> for Caller {
    type Rejection = Status;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self> {
        Ok(Self {
            ip: super::client_ip(parts),
            settings: Settings::of(parts),
        })
    }
}

/// A project the viewer may use at `minimum` whose packages are on.
async fn project(a: &Authorized, id: &str, minimum: i16) -> Result<bigit_db::namespaces::Project> {
    let p = a.repository(id, minimum).await?;
    if !db::enabled(&a.pool, p.id).await.map_err(|_| DB)? {
        return Err(HIDDEN);
    }
    Ok(p)
}

pub(crate) fn file_json(f: db::File) -> PackageFile {
    PackageFile {
        id: f.id,
        package_id: f.package_id,
        file_name: f.file_name,
        size: f.size,
        file_sha256: f.sha256,
        file_sha1: f.sha1,
        file_sha512: f.sha512,
        created_at: f.created_at,
    }
}

fn package_json(p: db::Package) -> Package {
    let creator = match (p.creator_id, p.creator_username, p.creator_name) {
        (Some(id), Some(username), Some(name)) => Some(PackageUser {
            id,
            username,
            name,
            avatar_path: p.creator_avatar_path,
        }),
        _ => None,
    };
    let pipeline = match (
        p.pipeline_id,
        p.pipeline_iid,
        p.pipeline_status,
        p.pipeline_ref,
        p.pipeline_sha,
    ) {
        (Some(id), Some(iid), Some(status), Some(ref_name), Some(sha)) => Some(PackagePipeline {
            id,
            iid,
            status,
            ref_name,
            sha,
        }),
        _ => None,
    };
    Package {
        id: p.id,
        project_id: p.project_id,
        package_type: p.package_type,
        name: p.name,
        version: p.version,
        status: p.status,
        created_at: p.created_at,
        updated_at: p.updated_at,
        files_count: p.files_count,
        size: p.size,
        creator,
        pipeline,
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ListQuery {
    package_type: Option<String>,
    package_name: Option<String>,
    status: Option<String>,
    cursor: Option<i64>,
    per_page: Option<i64>,
}

async fn list(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<ListQuery>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = project(&a, &id, REPORTER).await?;
    let n = q.per_page.unwrap_or(20);
    if !(1..=100).contains(&n) {
        return Err(BAD);
    }
    if q.package_type
        .as_deref()
        .is_some_and(|t| PackageType::parse(t).is_none())
        || q.status
            .as_deref()
            .is_some_and(|s| !matches!(s, "default" | "hidden" | "yanked"))
        || q.package_name
            .as_deref()
            .is_some_and(|s| s.is_empty() || s.len() > 255)
    {
        return Err(BAD);
    }
    let before = match q.cursor {
        None => i64::MAX,
        Some(c) if c > 0 => c,
        Some(_) => return Err(BAD),
    };
    let filter = db::Filter {
        kind: q.package_type.as_deref(),
        name: q.package_name.as_deref(),
        status: q.status.as_deref(),
    };
    let mut rows: Vec<Package> = db::list(&a.pool, p.id, &filter, before, n + 1)
        .await
        .map_err(|_| DB)?
        .into_iter()
        .map(package_json)
        .collect();
    let mut headers = HeaderMap::new();
    if rows.len() as i64 > n {
        rows.truncate(n as usize);
        let next = rows.last().ok_or(DB)?.id;
        headers.insert("x-next-cursor", HeaderValue::from(next));
        let mut query = format!("per_page={n}&cursor={next}");
        for (k, v) in [
            ("package_type", &q.package_type),
            ("package_name", &q.package_name),
            ("status", &q.status),
        ] {
            if let Some(v) = v {
                query.push_str(&format!("&{k}={}", encode(v)));
            }
        }
        let link = format!("<{}?{query}>; rel=\"next\"", uri.0.path());
        headers.insert("link", HeaderValue::from_str(&link).map_err(|_| BAD)?);
    }
    Ok((headers, Json(rows)).into_response())
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

async fn package_row(a: &Authorized, project: i64, package: i64) -> Result<db::Package> {
    db::get(&a.pool, project, package)
        .await
        .map_err(|_| DB)?
        .ok_or(HIDDEN)
}

async fn detail(
    a: Authorized,
    caller: Caller,
    Path((id, package)): Path<(String, i64)>,
) -> Result<Json<PackageDetail>> {
    let p = project(&a, &id, REPORTER).await?;
    let row = package_row(&a, p.id, package).await?;
    let (metadata, readme) = db::details(&a.pool, row.id)
        .await
        .map_err(|_| DB)?
        .ok_or(HIDDEN)?;
    let files = db::files(&a.pool, row.id, 1000).await.map_err(|_| DB)?;
    let versions = db::versions(&a.pool, p.id, &row.package_type, &row.normalized_name, 100)
        .await
        .map_err(|_| DB)?;
    let tags = if row.package_type == "npm" {
        db::tags(&a.pool, row.id).await.map_err(|_| DB)?
    } else {
        Vec::new()
    };
    let readme_html = match readme {
        Some(md) => Some(
            tokio::task::spawn_blocking(move || {
                let options = bigit_markdown::RenderOptions {
                    image_proxy: Some(crate::images::PROXY),
                    ..Default::default()
                };
                bigit_markdown::render(&md, &options)
            })
            .await
            .map_err(|_| DB)?,
        ),
        None => None,
    };
    let origin = &caller.settings.origin;
    let registry_url = match row.package_type.as_str() {
        "npm" => format!("{origin}/api/v1/packages/npm/"),
        "cargo" => {
            let target = pdb::target(&a.pool, p.id, a.viewer)
                .await
                .map_err(|_| DB)?
                .ok_or(HIDDEN)?;
            format!(
                "sparse+{origin}/api/v1/packages/cargo/{}/index/",
                target.root_path
            )
        }
        _ => format!("{origin}/api/v1/projects/{}/packages/generic", p.id),
    };
    Ok(Json(PackageDetail {
        package: package_json(row),
        metadata,
        readme_html,
        tags,
        files: files.into_iter().map(file_json).collect(),
        versions: versions
            .into_iter()
            .map(|v| PackageVersion {
                id: v.id,
                version: v.version,
                status: v.status,
                created_at: v.created_at,
            })
            .collect(),
        registry_url,
    }))
}

async fn remove(
    a: Authorized,
    caller: Caller,
    Path((id, package)): Path<(String, i64)>,
) -> Result<Status> {
    let p = project(&a, &id, MAINTAINER).await?;
    let n = db::delete(
        &a.pool,
        p.id,
        &[package],
        a.viewer,
        &caller.ip,
        "package.delete",
    )
    .await
    .map_err(|_| DB)?;
    if n == 0 {
        return Err(HIDDEN);
    }
    Ok(Status::NO_CONTENT)
}

async fn remove_file(
    a: Authorized,
    caller: Caller,
    Path((id, package, file)): Path<(String, i64, i64)>,
) -> Result<Status> {
    let p = project(&a, &id, MAINTAINER).await?;
    if !db::delete_file(&a.pool, p.id, package, file, a.viewer, &caller.ip)
        .await
        .map_err(|_| DB)?
    {
        return Err(HIDDEN);
    }
    Ok(Status::NO_CONTENT)
}

async fn download(
    a: Authorized,
    headers: HeaderMap,
    Path((id, package, file)): Path<(String, i64, i64)>,
) -> Result<Response> {
    let p = project(&a, &id, REPORTER).await?;
    let row = package_row(&a, p.id, package).await?;
    let kind = PackageType::parse(&row.package_type).ok_or(DB)?;
    let f = db::file(&a.pool, row.id, file)
        .await
        .map_err(|_| DB)?
        .ok_or(HIDDEN)?;
    super::serve(
        &headers,
        kind,
        p.id,
        &f.file_name,
        f.size,
        &f.sha256,
        "application/octet-stream",
    )
    .await
}

async fn settings_json(a: &Authorized, project: i64, caller: &Caller) -> Result<PackageSettings> {
    let packages_enabled = db::enabled(&a.pool, project).await.map_err(|_| DB)?;
    let (used_bytes, files_count) = db::usage(&a.pool, project).await.map_err(|_| DB)?;
    Ok(PackageSettings {
        packages_enabled,
        used_bytes,
        files_count,
        quota_bytes: caller.settings.quota,
    })
}

async fn settings(
    a: Authorized,
    caller: Caller,
    Path(id): Path<String>,
) -> Result<Json<PackageSettings>> {
    let p = a.repository(&id, REPORTER).await?;
    Ok(Json(settings_json(&a, p.id, &caller).await?))
}

async fn save_settings(
    a: Authorized,
    caller: Caller,
    Path(id): Path<String>,
    Json(input): Json<PackageSettingsInput>,
) -> Result<Json<PackageSettings>> {
    let p = a.repository(&id, MAINTAINER).await?;
    db::set_enabled(&a.pool, p.id, input.packages_enabled, a.viewer, &caller.ip)
        .await
        .map_err(|_| DB)?;
    Ok(Json(settings_json(&a, p.id, &caller).await?))
}
