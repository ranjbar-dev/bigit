//! Generic packages (docs/REGISTRY.md §2 "Generic"): any file, addressed by package name,
//! version and file name. Part of the REST API (errors are problem+json), but outside its
//! body limit and timeout so uploads stream up to the generic cap.
//!
//! `PUT .../generic/:name/:version/:file[?status=hidden][&select=package_file]` stores a
//! file (Developer+); `GET`/`HEAD` downloads it (Reporter+), with `latest` as the version
//! resolving to the newest version by SemVer.
use super::{Fail, Record, Settings, auth::Principal};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Query, Request},
    http::{HeaderMap, StatusCode as Status, header, request::Parts},
    response::{IntoResponse, Response},
};
use bigit_db::{
    PgPool,
    packages::{self as db, Target},
};
use bigit_registry::packages::{
    PackageType,
    names::{generic_file, generic_name, generic_version},
    policy::Need,
};
use bigit_server::packages_api::{self as api, GenericUploaded};
use futures_util::TryStreamExt;
use serde::Deserialize;
use serde_json::json;
use tokio_util::io::StreamReader;

pub(crate) fn register(app: Router) -> Router {
    let app = api::download_generic_package(app, download);
    api::upload_generic_package(app, upload)
}

/// Query of an upload.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct UploadQuery {
    status: Option<String>,
    select: Option<String>,
}

fn refuse(fail: Fail) -> Response {
    fail.status().into_response()
}

async fn resolve(
    pool: &PgPool,
    principal: &Principal,
    id: &str,
    need: Need,
) -> Result<Target, Fail> {
    if !principal.scoped(need) {
        return Err(Fail::forbidden());
    }
    let target = match id.parse::<i64>() {
        Ok(n) if n > 0 => principal.target(pool, n).await?,
        Ok(_) => None,
        Err(_) => principal.target_by_path(pool, id).await?,
    }
    .ok_or(Fail::NotFound)?;
    super::allow(principal.decide(&target, need))?;
    Ok(target)
}

async fn authenticate(parts: &Parts) -> Result<(PgPool, Principal, String), Fail> {
    let pool = parts
        .extensions
        .get::<PgPool>()
        .cloned()
        .ok_or(Fail::Internal)?;
    let ip = super::client_ip(parts);
    let principal = super::auth::authenticate(&pool, &parts.headers, &ip).await?;
    Ok((pool, principal, ip))
}

fn valid(name: &str, version: &str, file: &str, latest: bool) -> Result<(), Fail> {
    if generic_name(name)
        && (generic_version(version) || (latest && version == "latest"))
        && generic_file(file)
    {
        Ok(())
    } else {
        Err(Fail::Bad(
            "invalid package name, version or file name".into(),
        ))
    }
}

/// The newest version by SemVer (versions that are not SemVer are ignored).
fn newest(versions: &[String]) -> Option<&String> {
    versions
        .iter()
        .filter_map(|v| semver::Version::parse(v).ok().map(|s| (s, v)))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, v)| v)
}

async fn download(
    Path((id, name, version, file)): Path<(String, String, String, String)>,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    match serve(&parts, &id, &name, &version, &file).await {
        Ok(r) => r,
        Err(f) => refuse(f),
    }
}

async fn serve(
    parts: &Parts,
    id: &str,
    name: &str,
    version: &str,
    file: &str,
) -> Result<Response, Fail> {
    valid(name, version, file, true)?;
    let (pool, principal, _) = authenticate(parts).await?;
    let target = resolve(&pool, &principal, id, Need::Read).await?;
    let version = if version == "latest" {
        let all = db::versions(&pool, target.id, "generic", name)
            .await
            .map_err(|_| Fail::Internal)?;
        newest(&all).cloned().ok_or(Fail::NotFound)?
    } else {
        version.to_owned()
    };
    let stored = db::file(&pool, target.id, "generic", name, &version, file)
        .await
        .map_err(|_| Fail::Internal)?
        .ok_or(Fail::NotFound)?;
    Ok(super::serve(
        &parts.headers,
        PackageType::Generic,
        target.id,
        &stored.file_name,
        stored.size,
        &stored.sha256,
        "application/octet-stream",
    )
    .await?)
}

async fn upload(
    Path((id, name, version, file)): Path<(String, String, String, String)>,
    Query(query): Query<UploadQuery>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    match store(&parts, body, &id, &name, &version, &file, query).await {
        Ok(r) => r,
        Err(f) => refuse(f),
    }
}

async fn store(
    parts: &Parts,
    body: Body,
    id: &str,
    name: &str,
    version: &str,
    file: &str,
    query: UploadQuery,
) -> Result<Response, Fail> {
    valid(name, version, file, false)?;
    let status = match query.status.as_deref() {
        None | Some("default") => "default",
        Some("hidden") => "hidden",
        Some(_) => return Err(Fail::Bad("status must be default or hidden".into())),
    };
    let select = match query.select.as_deref() {
        None => false,
        Some("package_file") => true,
        Some(_) => return Err(Fail::Bad("select must be package_file".into())),
    };
    let (pool, principal, _) = authenticate(parts).await?;
    let target = resolve(&pool, &principal, id, Need::Write).await?;
    let settings = Settings::of(parts);
    if declared(&parts.headers).is_some_and(|n| n > settings.generic_bytes) {
        return Err(Fail::TooLarge("the file is too large".into()));
    }
    if !principal.limit_publish(&pool).await? {
        return Err(Fail::Throttled);
    }
    let mut reader = StreamReader::new(body.into_data_stream().map_err(std::io::Error::other));
    let staged = match super::stage(&mut reader, settings.generic_bytes).await {
        Ok(s) => s,
        Err(super::StageError::TooLarge) => {
            return Err(Fail::TooLarge("the file is too large".into()));
        }
        Err(super::StageError::Body) => return Err(Fail::Bad("the upload was interrupted".into())),
        Err(super::StageError::Internal) => return Err(Fail::Internal),
    };
    let sha256 = staged.sha256();
    let size = i64::try_from(staged.object.size).map_err(|_| Fail::Internal)?;
    let pipeline = principal.pipeline(&pool).await;
    let (package, file_id) = super::commit(
        &pool,
        &settings,
        &target,
        staged,
        Record {
            kind: PackageType::Generic,
            name,
            normalized: name,
            version,
            status,
            set_status: true,
            metadata: json!({}),
            readme: None,
            file_name: file,
            sha1: None,
            sha512: None,
            creator: Some(principal.user),
            pipeline,
            new_version: false,
            unique_name: false,
            tags: &[],
        },
    )
    .await?;
    tracing::info!(project = target.id, "generic package file stored");
    let body = if select {
        let f = bigit_db::packages::api::file(&pool, package, file_id)
            .await
            .map_err(|_| Fail::Internal)?
            .ok_or(Fail::Internal)?;
        serde_json::to_value(super::api::file_json(f)).map_err(|_| Fail::Internal)?
    } else {
        serde_json::to_value(GenericUploaded {
            message: "201 Created".into(),
            package_id: package,
            package_file_id: file_id,
            file_name: file.to_owned(),
            size,
            file_sha256: sha256,
        })
        .map_err(|_| Fail::Internal)?
    };
    Ok((Status::CREATED, Json(body)).into_response())
}

fn declared(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_by_semver() {
        let v = |s: &[&str]| s.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            newest(&v(&["1.2.0", "1.10.0", "1.9.9", "nightly"])).map(String::as_str),
            Some("1.10.0")
        );
        assert_eq!(
            newest(&v(&["2.0.0-rc.1", "1.0.0"])).map(String::as_str),
            Some("2.0.0-rc.1")
        );
        assert_eq!(newest(&v(&["nightly"])), None);
    }
}
