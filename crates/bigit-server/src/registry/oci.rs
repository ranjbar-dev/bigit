//! The OCI distribution API (distribution-spec v1.1) on the registry listener.
//!
//! Every request carries a registry JWT (`Authorization: Bearer`) from the token endpoint;
//! its `access` entries decide what the request may do. A repository the token does not
//! grant answers `401` with the challenge for the needed scope, whether it exists or not,
//! so hidden repositories look exactly like missing ones. Blob reads need a link from the
//! repository (`registry_blob_links`), so knowing a digest grants nothing. Bodies stream
//! to disk and are hashed on the way; nothing larger than a manifest is held in memory.
use super::{Registry, signing};
use crate::uploads::storage;
use axum::{
    Router,
    body::Body,
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use bigit_db::{PgPool, registry as db};
use bigit_registry::{
    Code, Digest, OciError, cosign,
    manifest::{self, Kind},
    name,
    token::{Action, Claims},
};
use bigit_storage::{LocalDisk, PutOptions, RegistryUploadId, Storage, StorageKey};
use futures_util::TryStreamExt;
use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio_util::io::{ReaderStream, StreamReader};

/// Most tags in one page of `/tags/list`.
const MAX_TAGS_PAGE: i64 = 1000;
/// Most referrers listed.
const MAX_REFERRERS: i64 = 1000;

/// The registry listener's router.
pub(crate) fn router(registry: Registry, pool: PgPool) -> Router {
    Router::new()
        .fallback(dispatch)
        .layer(axum::Extension(registry))
        .layer(axum::Extension(pool))
        .layer(tower::limit::GlobalConcurrencyLimitLayer::new(512))
}

/// Why a request failed.
pub(crate) enum Fail {
    Oci(OciError),
    /// 401 with a Bearer challenge for this scope (or none for `/v2/`).
    Challenge(Option<String>),
    Internal,
}

impl From<Code> for Fail {
    fn from(code: Code) -> Self {
        Self::Oci(OciError::new(code))
    }
}
impl From<OciError> for Fail {
    fn from(e: OciError) -> Self {
        Self::Oci(e)
    }
}
fn internal<E: std::fmt::Display>(e: E) -> Fail {
    tracing::error!(error = %e, "registry request failed");
    Fail::Internal
}
type Result<T> = std::result::Result<T, Fail>;

fn common(response: &mut Response) {
    let h = response.headers_mut();
    h.insert(
        "docker-distribution-api-version",
        HeaderValue::from_static("registry/2.0"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if !h.contains_key(header::CACHE_CONTROL) {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
}

fn error_response(registry: &Registry, fail: Fail) -> Response {
    let (status, error, challenge) = match fail {
        Fail::Oci(e) => (e.status, e, None),
        Fail::Challenge(scope) => (401, OciError::new(Code::Unauthorized), Some(scope)),
        Fail::Internal => (
            500,
            OciError::new(Code::Unsupported).with_message("internal error"),
            None,
        ),
    };
    let mut response = (
        StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        [(header::CONTENT_TYPE, "application/json")],
        error.body().to_string(),
    )
        .into_response();
    if let Some(scope) = challenge {
        let mut value = format!(
            "Bearer realm=\"{}\",service=\"{}\"",
            registry.realm, registry.service
        );
        if let Some(scope) = scope {
            value.push_str(&format!(",scope=\"{scope}\""));
        }
        if let Ok(v) = HeaderValue::from_str(&value) {
            response.headers_mut().insert(header::WWW_AUTHENTICATE, v);
        }
    }
    response
}

async fn dispatch(request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let (Some(registry), Some(pool)) = (
        parts.extensions.get::<Registry>().cloned(),
        parts.extensions.get::<PgPool>().cloned(),
    ) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut response = match handle(&registry, &pool, &parts, body).await {
        Ok(r) => r,
        Err(fail) => error_response(&registry, fail),
    };
    common(&mut response);
    tracing::info!(
        status = response.status().as_u16(),
        method = %parts.method,
        "registry request"
    );
    response
}

/// A parsed distribution API path.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    Base,
    Catalog,
    Tags(String),
    Manifest(String, String),
    Blob(String, String),
    UploadStart(String),
    Upload(String, String),
    Referrers(String, String),
}

/// Decode `%XX` escapes of a single path segment (clients may escape `:` in digests).
fn unescape(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            let b = u8::from_str_radix(hex, 16).ok()?;
            if !b.is_ascii_graphic() || b == b'/' {
                return None;
            }
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn route(path: &str) -> Option<Route> {
    let rest = path.strip_prefix("/v2/")?;
    if rest.is_empty() {
        return Some(Route::Base);
    }
    if rest == "_catalog" {
        return Some(Route::Catalog);
    }
    if let Some(name) = rest.strip_suffix("/tags/list") {
        return Some(Route::Tags(name.to_owned()));
    }
    if let Some(name) = rest.strip_suffix("/blobs/uploads/") {
        return Some(Route::UploadStart(name.to_owned()));
    }
    if let Some(name) = rest.strip_suffix("/blobs/uploads") {
        return Some(Route::UploadStart(name.to_owned()));
    }
    let (head, last) = rest.rsplit_once('/')?;
    let last = unescape(last)?;
    let (name, kind) = head.rsplit_once('/')?;
    match kind {
        "manifests" => Some(Route::Manifest(name.to_owned(), last)),
        "blobs" => Some(Route::Blob(name.to_owned(), last)),
        "referrers" => Some(Route::Referrers(name.to_owned(), last)),
        "uploads" => {
            let name = name.strip_suffix("/blobs")?;
            Some(Route::Upload(name.to_owned(), last))
        }
        _ => None,
    }
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let (scheme, token) = value.to_str().ok()?.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("Bearer")
        .then_some(token.trim())
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The verified token, or a challenge.
fn claims(registry: &Registry, parts: &Parts, scope: Option<String>) -> Result<Claims> {
    let token = bearer(&parts.headers).ok_or(Fail::Challenge(scope.clone()))?;
    registry
        .verifier
        .verify(token, now())
        .map_err(|_| Fail::Challenge(scope))
}

/// A repository the request may use.
pub(crate) struct Repo {
    pub(crate) project: db::Target,
    /// The image part below the project path.
    pub(crate) image: String,
    /// The full repository name.
    pub(crate) name: String,
    pub(crate) claims: Claims,
}

fn scope(name: &str, action: Action) -> String {
    let actions = match action {
        Action::Pull => "pull",
        Action::Push => "pull,push",
        Action::Delete => "delete",
    };
    format!("repository:{name}:{actions}")
}

/// Authorize `action` on `name`: token first (a missing grant is a challenge whether or
/// not the repository exists), then the project's registry switch.
async fn authorize(
    registry: &Registry,
    pool: &PgPool,
    parts: &Parts,
    name: &str,
    action: Action,
) -> Result<Repo> {
    authorize_with(registry, pool, parts, name, action, None).await
}

/// [`authorize`], naming `also` in the challenge as well (the source of a mount, like
/// Docker's distribution), so a client that follows the challenge gets both grants.
async fn authorize_with(
    registry: &Registry,
    pool: &PgPool,
    parts: &Parts,
    name: &str,
    action: Action,
    also: Option<String>,
) -> Result<Repo> {
    if !name::valid(name) {
        return Err(Code::NameInvalid.into());
    }
    let mut wanted = scope(name, action);
    if let Some(extra) = also {
        wanted.push(' ');
        wanted.push_str(&extra);
    }
    let claims = claims(registry, parts, Some(wanted.clone()))?;
    let candidates: Vec<String> = name::candidates(name)
        .into_iter()
        .map(|(p, _)| p.to_owned())
        .collect();
    let project = db::resolve(pool, &candidates, 0).await.map_err(internal)?;
    let Some(project) = project else {
        return Err(if claims.mentions(name) {
            Code::NameUnknown.into()
        } else {
            Fail::Challenge(Some(wanted))
        });
    };
    if !claims.allows(name, project.id, action) {
        return Err(Fail::Challenge(Some(wanted)));
    }
    if !project.registry_enabled {
        return Err(Code::NameUnknown.into());
    }
    let image = name
        .get(project.full_path.len()..)
        .map(|s| s.trim_start_matches('/').to_owned())
        .unwrap_or_default();
    Ok(Repo {
        project,
        image,
        name: name.to_owned(),
        claims,
    })
}

fn actor(claims: &Claims) -> Option<i64> {
    claims.bigit.user_id
}

async fn handle(registry: &Registry, pool: &PgPool, parts: &Parts, body: Body) -> Result<Response> {
    let route = route(parts.uri.path()).ok_or(Fail::Oci(
        OciError::new(Code::NameUnknown).with_message("unknown endpoint"),
    ))?;
    let method = &parts.method;
    match route {
        Route::Base => {
            if !matches!(*method, Method::GET | Method::HEAD) {
                return Err(Code::Unsupported.into());
            }
            claims(registry, parts, None)?;
            Ok((
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                "{}",
            )
                .into_response())
        }
        Route::Catalog => Err(OciError::new(Code::Unsupported)
            .with_status(404)
            .with_message("the catalog is disabled; use the BiGit API")
            .into()),
        Route::Tags(name) => {
            if *method != Method::GET {
                return Err(Code::Unsupported.into());
            }
            let repo = authorize(registry, pool, parts, &name, Action::Pull).await?;
            tags(pool, &repo, parts).await
        }
        Route::Referrers(name, digest) => {
            if *method != Method::GET {
                return Err(Code::Unsupported.into());
            }
            let repo = authorize(registry, pool, parts, &name, Action::Pull).await?;
            referrers(pool, &repo, &digest, parts).await
        }
        Route::Blob(name, digest) => match *method {
            Method::GET | Method::HEAD => {
                let repo = authorize(registry, pool, parts, &name, Action::Pull).await?;
                blob(pool, &repo, &digest, parts).await
            }
            Method::DELETE => {
                let repo = authorize(registry, pool, parts, &name, Action::Delete).await?;
                delete_blob(pool, &repo, &digest).await
            }
            _ => Err(Code::Unsupported.into()),
        },
        Route::UploadStart(name) => {
            if *method != Method::POST {
                return Err(Code::Unsupported.into());
            }
            let source = query(parts, "from")
                .filter(|from| {
                    query(parts, "mount").is_some() && name::valid(from) && *from != name
                })
                .map(|from| scope(&from, Action::Pull));
            let repo = authorize_with(registry, pool, parts, &name, Action::Push, source).await?;
            start_upload(registry, pool, &repo, parts, body).await
        }
        Route::Upload(name, id) => {
            let repo = authorize(registry, pool, parts, &name, Action::Push).await?;
            let id = RegistryUploadId::parse(&id).ok_or(Code::BlobUploadUnknown)?;
            match *method {
                Method::GET => upload_status(pool, &repo, &id).await,
                Method::PATCH => patch_upload(registry, pool, &repo, &id, parts, body).await,
                Method::PUT => put_upload(registry, pool, &repo, &id, parts, body).await,
                Method::DELETE => cancel_upload(pool, &repo, &id).await,
                _ => Err(Code::Unsupported.into()),
            }
        }
        Route::Manifest(name, reference) => match *method {
            Method::GET | Method::HEAD => {
                let repo = authorize(registry, pool, parts, &name, Action::Pull).await?;
                get_manifest(pool, &repo, &reference, parts).await
            }
            Method::PUT => {
                let repo = authorize(registry, pool, parts, &name, Action::Push).await?;
                put_manifest(pool, &repo, &reference, parts, body).await
            }
            Method::DELETE => {
                let repo = authorize(registry, pool, parts, &name, Action::Delete).await?;
                delete_manifest(pool, &repo, &reference, parts).await
            }
            _ => Err(Code::Unsupported.into()),
        },
    }
}

fn digest_of(text: &str) -> Result<Digest> {
    text.parse::<Digest>()
        .map_err(|_| Fail::Oci(OciError::new(Code::DigestInvalid).with_message("invalid digest")))
}

async fn repository_id(pool: &PgPool, repo: &Repo) -> Result<Option<i64>> {
    db::repository_id(pool, repo.project.id, &repo.image)
        .await
        .map_err(internal)
}

async fn disk() -> Result<&'static LocalDisk> {
    storage().await.map_err(|_| Fail::Internal)
}

fn header(response: &mut Response, name: &'static str, value: &str) {
    if let Ok(v) = HeaderValue::from_str(value) {
        response.headers_mut().insert(name, v);
    }
}

// ---------------------------------------------------------------------------------------
// Blobs.

/// A single `bytes=` range, resolved against `size` (inclusive bounds).
fn byte_range(headers: &HeaderMap, size: u64) -> std::result::Result<Option<(u64, u64)>, ()> {
    let Some(raw) = headers.get(header::RANGE) else {
        return Ok(None);
    };
    let spec = raw
        .to_str()
        .map_err(|_| ())?
        .strip_prefix("bytes=")
        .ok_or(())?;
    if spec.contains(',') {
        // Multiple ranges: answer with the whole blob.
        return Ok(None);
    }
    let (start, end) = spec.split_once('-').ok_or(())?;
    let (start, end) = match (start.trim(), end.trim()) {
        ("", suffix) => {
            let n: u64 = suffix.parse().map_err(|_| ())?;
            if n == 0 || size == 0 {
                return Err(());
            }
            (size.saturating_sub(n), size - 1)
        }
        (s, "") => (s.parse().map_err(|_| ())?, size.saturating_sub(1)),
        (s, e) => (
            s.parse().map_err(|_| ())?,
            e.parse::<u64>()
                .map_err(|_| ())?
                .min(size.saturating_sub(1)),
        ),
    };
    if start >= size || start > end {
        return Err(());
    }
    Ok(Some((start, end)))
}

async fn blob(pool: &PgPool, repo: &Repo, digest: &str, parts: &Parts) -> Result<Response> {
    let digest = digest_of(digest)?;
    let Some(id) = repository_id(pool, repo).await? else {
        return Err(Code::BlobUnknown.into());
    };
    if db::linked_blob(pool, id, &digest.to_string())
        .await
        .map_err(internal)?
        .is_none()
    {
        return Err(Code::BlobUnknown.into());
    }
    // Manifests are stored as blobs: fetching one through this endpoint is a pull of the
    // manifest and must pass the same signed-image policy, audit included (REG-3).
    if repo.project.require_signed_images
        && let Some(m) = db::manifest_by_digest(pool, id, &digest.to_string())
            .await
            .map_err(internal)?
    {
        enforce_signed_pull(pool, repo, id, &m, parts).await?;
    }
    let disk = disk().await?;
    let Some(object) = disk
        .open(&StorageKey::registry_blob(&digest.sha256()))
        .await
        .map_err(internal)?
    else {
        return Err(Code::BlobUnknown.into());
    };
    let size = object.size;
    let range = byte_range(&parts.headers, size).map_err(|()| {
        OciError::new(Code::BlobUnknown)
            .with_status(416)
            .with_message("invalid range")
    });
    let mut response = match range {
        Err(e) => {
            let mut r = error_like(e);
            header(&mut r, "content-range", &format!("bytes */{size}"));
            return Ok(r);
        }
        Ok(Some((start, end))) => {
            use tokio::io::AsyncSeekExt;
            let mut file = object.reader;
            file.seek(std::io::SeekFrom::Start(start))
                .await
                .map_err(internal)?;
            let len = end - start + 1;
            let body = if parts.method == Method::HEAD {
                Body::empty()
            } else {
                Body::from_stream(ReaderStream::new(file.take(len)))
            };
            let mut r = (StatusCode::PARTIAL_CONTENT, body).into_response();
            header(
                &mut r,
                "content-range",
                &format!("bytes {start}-{end}/{size}"),
            );
            header(&mut r, "content-length", &len.to_string());
            r
        }
        Ok(None) => {
            let body = if parts.method == Method::HEAD {
                Body::empty()
            } else {
                Body::from_stream(ReaderStream::new(object.reader))
            };
            let mut r = (StatusCode::OK, body).into_response();
            header(&mut r, "content-length", &size.to_string());
            r
        }
    };
    let d = digest.to_string();
    header(&mut response, "docker-content-digest", &d);
    header(&mut response, "etag", &format!("\"{d}\""));
    header(&mut response, "content-type", "application/octet-stream");
    header(&mut response, "accept-ranges", "bytes");
    header(
        &mut response,
        "cache-control",
        "private, max-age=31536000, immutable",
    );
    Ok(response)
}

fn error_like(e: OciError) -> Response {
    (
        StatusCode::from_u16(e.status).unwrap_or(StatusCode::BAD_REQUEST),
        [(header::CONTENT_TYPE, "application/json")],
        e.body().to_string(),
    )
        .into_response()
}

async fn delete_blob(pool: &PgPool, repo: &Repo, digest: &str) -> Result<Response> {
    let digest = digest_of(digest)?;
    let Some(id) = repository_id(pool, repo).await? else {
        return Err(Code::BlobUnknown.into());
    };
    match db::unlink(pool, id, &digest.to_string())
        .await
        .map_err(internal)?
    {
        db::Unlink::Deleted => Ok(StatusCode::ACCEPTED.into_response()),
        db::Unlink::Unknown => Err(Code::BlobUnknown.into()),
        db::Unlink::InUse => Err(OciError::new(Code::Denied)
            .with_message("the blob is referenced by a manifest of this repository")
            .into()),
    }
}

// ---------------------------------------------------------------------------------------
// Uploads.

fn reader(body: Body) -> impl tokio::io::AsyncRead + Send + Unpin {
    StreamReader::new(body.into_data_stream().map_err(std::io::Error::other))
}

fn query(parts: &Parts, key: &str) -> Option<String> {
    parts.uri.query()?.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (k == key).then(|| unescape(v).unwrap_or_default())
    })
}

fn upload_location(repo: &Repo, id: &RegistryUploadId) -> String {
    format!("/v2/{}/blobs/uploads/{id}", repo.name)
}

fn upload_response(status: StatusCode, repo: &Repo, id: &RegistryUploadId, size: i64) -> Response {
    let mut r = status.into_response();
    header(&mut r, "location", &upload_location(repo, id));
    header(&mut r, "docker-upload-uuid", &id.to_string());
    let end = if size == 0 { 0 } else { size - 1 };
    header(&mut r, "range", &format!("0-{end}"));
    header(&mut r, "content-length", "0");
    r
}

fn blob_created(repo: &Repo, digest: &Digest) -> Response {
    let mut r = StatusCode::CREATED.into_response();
    let d = digest.to_string();
    header(&mut r, "location", &format!("/v2/{}/blobs/{d}", repo.name));
    header(&mut r, "docker-content-digest", &d);
    header(&mut r, "content-length", "0");
    r
}

fn too_large() -> Fail {
    OciError::new(Code::SizeInvalid)
        .with_status(413)
        .with_message("blob exceeds the size limit")
        .into()
}

fn over_quota() -> Fail {
    OciError::new(Code::Denied)
        .with_message("the project's registry storage quota is used up")
        .into()
}

/// The user an upload session belongs to. Every push token names one (only the scanner's
/// pull-only tokens do not).
fn uploader(repo: &Repo) -> Result<i64> {
    actor(&repo.claims).ok_or(Fail::Oci(OciError::new(Code::Denied)))
}

async fn start_upload(
    registry: &Registry,
    pool: &PgPool,
    repo: &Repo,
    parts: &Parts,
    body: Body,
) -> Result<Response> {
    let user = uploader(repo)?;
    let repository = db::ensure_repository(pool, repo.project.id, &repo.image)
        .await
        .map_err(internal)?;
    // Cross-repository mount: only from a repository the token may pull.
    if let (Some(mount), Some(from)) = (query(parts, "mount"), query(parts, "from")) {
        let digest = digest_of(&mount)?;
        // A token that never asked for the source is challenged for both repositories
        // (as Docker's distribution does). One that asked and was refused falls back to
        // a plain upload, so clients without access to the source never loop.
        if name::valid(&from) && from != repo.name && !repo.claims.mentions(&from) {
            return Err(Fail::Challenge(Some(format!(
                "{} {}",
                scope(&repo.name, Action::Push),
                scope(&from, Action::Pull)
            ))));
        }
        if name::valid(&from) {
            let candidates: Vec<String> = name::candidates(&from)
                .into_iter()
                .map(|(p, _)| p.to_owned())
                .collect();
            if let Some(source) = db::resolve(pool, &candidates, 0).await.map_err(internal)?
                && source.registry_enabled
                && repo.claims.allows(&from, source.id, Action::Pull)
            {
                let image = from
                    .get(source.full_path.len()..)
                    .map(|s| s.trim_start_matches('/'))
                    .unwrap_or_default();
                if let Some(source_repo) = db::repository_id(pool, source.id, image)
                    .await
                    .map_err(internal)?
                {
                    match db::mount(
                        pool,
                        source_repo,
                        repository,
                        repo.project.id,
                        &digest.to_string(),
                        registry.project_quota,
                    )
                    .await
                    .map_err(internal)?
                    {
                        db::Mount::Mounted => return Ok(blob_created(repo, &digest)),
                        db::Mount::OverQuota => return Err(over_quota()),
                        db::Mount::Missing => {}
                    }
                }
            }
        }
        // Not mountable: fall back to a regular upload session (distribution-spec).
    }
    let id = RegistryUploadId::generate();
    let disk = disk().await?;
    disk.create_empty(&StorageKey::registry_upload(&id))
        .await
        .map_err(internal)?;
    db::create_upload(pool, &id.to_string(), repository, Some(user))
        .await
        .map_err(internal)?;
    if let Some(expected) = query(parts, "digest") {
        // Monolithic upload in the POST body.
        let expected = digest_of(&expected)?;
        let written = append(registry, pool, repository, user, &id, parts, body).await?;
        finish(
            registry, pool, repo, repository, user, &id, written, expected,
        )
        .await?;
        return Ok(blob_created(repo, &expected));
    }
    Ok(upload_response(StatusCode::ACCEPTED, repo, &id, 0))
}

async fn upload_status(pool: &PgPool, repo: &Repo, id: &RegistryUploadId) -> Result<Response> {
    let user = uploader(repo)?;
    let repository = repository_id(pool, repo)
        .await?
        .ok_or(Code::BlobUploadUnknown)?;
    let upload = db::upload(pool, &id.to_string(), repository, user)
        .await
        .map_err(internal)?
        .ok_or(Code::BlobUploadUnknown)?;
    Ok(upload_response(
        StatusCode::NO_CONTENT,
        repo,
        id,
        upload.size,
    ))
}

/// `Content-Range: <start>-<end>` (inclusive), as chunked uploads send it.
fn content_range(headers: &HeaderMap) -> std::result::Result<Option<(u64, u64)>, ()> {
    let Some(raw) = headers.get(header::CONTENT_RANGE) else {
        return Ok(None);
    };
    let text = raw.to_str().map_err(|_| ())?;
    let text = text.strip_prefix("bytes ").unwrap_or(text);
    let text = text.split('/').next().unwrap_or_default();
    let (a, b) = text.split_once('-').ok_or(())?;
    let (a, b): (u64, u64) = (
        a.trim().parse().map_err(|_| ())?,
        b.trim().parse().map_err(|_| ())?,
    );
    if b < a {
        return Err(());
    }
    Ok(Some((a, b)))
}

fn range_error() -> Fail {
    OciError::new(Code::BlobUploadInvalid)
        .with_status(416)
        .with_message("chunk out of order")
        .into()
}

/// How often a lease holder extends its lease.
const LEASE_HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(120);
/// How long after its last confirmed extension a holder may still write: two minutes
/// short of the lease, so a holder that lost its lease (the database was unreachable, the
/// process stalled) has stopped writing before anyone else can take the upload.
const LEASE_WRITE_WINDOW: std::time::Duration =
    std::time::Duration::from_secs(db::UPLOAD_LEASE_SECS as u64 - 120);

/// A held upload lease (`registry_uploads.lease_id`), extended by a heartbeat while the
/// request works on the upload. Only its holder can record a size or finish the upload,
/// and it writes only while [`Lease::deadline`] has not passed.
struct Lease {
    id: String,
    deadline: tokio::sync::watch::Receiver<std::time::Instant>,
    heartbeat: tokio::task::JoinHandle<()>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.heartbeat.abort();
    }
}

impl Lease {
    /// Take the upload's lease. `None`: unknown, someone else's, or held by another request.
    async fn take(
        pool: &PgPool,
        key: &str,
        repository: i64,
        user: i64,
    ) -> Result<Option<(Self, db::Upload)>> {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let sent = std::time::Instant::now();
        let Some(upload) = db::lease_upload(pool, key, repository, user, &id)
            .await
            .map_err(internal)?
        else {
            return Ok(None);
        };
        let (tx, deadline) = tokio::sync::watch::channel(sent + LEASE_WRITE_WINDOW);
        let heartbeat = tokio::spawn({
            let (pool, key, id) = (pool.clone(), key.to_owned(), id.clone());
            async move {
                loop {
                    tokio::time::sleep(LEASE_HEARTBEAT).await;
                    let sent = std::time::Instant::now();
                    match db::extend_lease(&pool, &key, &id).await {
                        Ok(true) => {
                            let _ = tx.send(sent + LEASE_WRITE_WINDOW);
                        }
                        // Lost or unreachable: the deadline stays and writing stops.
                        _ => break,
                    }
                }
            }
        });
        Ok(Some((
            Self {
                id,
                deadline,
                heartbeat,
            },
            upload,
        )))
    }

    fn expired(&self) -> bool {
        std::time::Instant::now() >= *self.deadline.borrow()
    }
}

/// The request body, cut off with an error once the lease's write window has passed.
struct Leased<R> {
    inner: R,
    deadline: tokio::sync::watch::Receiver<std::time::Instant>,
}

impl<R: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for Leased<R> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if std::time::Instant::now() >= *self.deadline.borrow() {
            return std::task::Poll::Ready(Err(std::io::Error::other("upload lease expired")));
        }
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

/// An append that holds the upload's lease: [`release`] it, or [`finish`] the upload.
struct Written {
    size: i64,
    /// The digest of the whole upload when it arrived in one piece.
    single: Option<String>,
    lease: Lease,
}

fn lease_lost() -> Fail {
    OciError::new(Code::BlobUploadInvalid)
        .with_message("the upload was interrupted")
        .into()
}

/// Record the size and release the lease.
async fn release(pool: &PgPool, id: &RegistryUploadId, w: Written) -> Result<i64> {
    if !db::release_upload(
        pool,
        &id.to_string(),
        &w.lease.id,
        w.size,
        w.single.as_deref(),
    )
    .await
    .map_err(internal)?
    {
        return Err(lease_lost());
    }
    Ok(w.size)
}

/// Append the request body to the upload, holding its lease (taken here).
async fn append(
    registry: &Registry,
    pool: &PgPool,
    repository: i64,
    user: i64,
    id: &RegistryUploadId,
    parts: &Parts,
    body: Body,
) -> Result<Written> {
    let key = id.to_string();
    let Some((lease, upload)) = Lease::take(pool, &key, repository, user).await? else {
        let exists = db::upload(pool, &key, repository, user)
            .await
            .map_err(internal)?
            .is_some();
        return Err(if exists {
            OciError::new(Code::BlobUploadInvalid)
                .with_status(416)
                .with_message("another request is writing this upload")
                .into()
        } else {
            Code::BlobUploadUnknown.into()
        });
    };
    let unchanged = |lease: Lease| Written {
        size: upload.size,
        single: upload.single_chunk_digest.clone(),
        lease,
    };
    let offset = upload.size as u64;
    let range = content_range(&parts.headers);
    let declared_len = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    match range {
        Err(()) => {
            release(pool, id, unchanged(lease)).await?;
            return Err(range_error());
        }
        Ok(Some((start, end))) => {
            let len = end - start + 1;
            if start != offset || declared_len.is_some_and(|n| n != len) {
                release(pool, id, unchanged(lease)).await?;
                return Err(range_error());
            }
        }
        Ok(None) => {}
    }
    if declared_len.is_some_and(|n| offset.saturating_add(n) > registry.max_blob) {
        release(pool, id, unchanged(lease)).await?;
        return Err(too_large());
    }
    let disk = disk().await?;
    let appended = disk
        .append(
            &StorageKey::registry_upload(id),
            offset,
            Leased {
                inner: reader(body),
                deadline: lease.deadline.clone(),
            },
            registry.max_blob,
        )
        .await;
    let appended = match appended {
        Ok(a) if !lease.expired() => a,
        Ok(_) => return Err(lease_lost()),
        Err(e) => {
            // A holder past its window must not touch the session any more.
            if !lease.expired() {
                release(pool, id, unchanged(lease)).await?;
            }
            return Err(match e {
                bigit_storage::StorageError::TooLarge { .. } => too_large(),
                _ => OciError::new(Code::BlobUploadInvalid)
                    .with_message("the upload was interrupted")
                    .into(),
            });
        }
    };
    let size = appended.size as i64;
    if let Ok(Some((_, end))) = range
        && appended.size != end + 1
    {
        release(pool, id, unchanged(lease)).await?;
        return Err(OciError::new(Code::SizeInvalid)
            .with_message("chunk length does not match Content-Range")
            .into());
    }
    // The hash of the whole upload is known only if it arrived in one piece.
    let single = if offset == 0 {
        Some(Digest::from_sha256(appended.chunk_sha256).to_string())
    } else if appended.size == offset {
        upload.single_chunk_digest.clone()
    } else {
        None
    };
    Ok(Written {
        size,
        single,
        lease,
    })
}

async fn patch_upload(
    registry: &Registry,
    pool: &PgPool,
    repo: &Repo,
    id: &RegistryUploadId,
    parts: &Parts,
    body: Body,
) -> Result<Response> {
    let user = uploader(repo)?;
    let repository = repository_id(pool, repo)
        .await?
        .ok_or(Code::BlobUploadUnknown)?;
    let written = append(registry, pool, repository, user, id, parts, body).await?;
    let size = release(pool, id, written).await?;
    Ok(upload_response(StatusCode::ACCEPTED, repo, id, size))
}

async fn put_upload(
    registry: &Registry,
    pool: &PgPool,
    repo: &Repo,
    id: &RegistryUploadId,
    parts: &Parts,
    body: Body,
) -> Result<Response> {
    let user = uploader(repo)?;
    let expected = digest_of(&query(parts, "digest").ok_or(Code::DigestInvalid)?)?;
    let repository = repository_id(pool, repo)
        .await?
        .ok_or(Code::BlobUploadUnknown)?;
    let written = append(registry, pool, repository, user, id, parts, body).await?;
    finish(
        registry, pool, repo, repository, user, id, written, expected,
    )
    .await?;
    Ok(blob_created(repo, &expected))
}

/// Verify the finished upload against `expected` and move it to its content address.
///
/// The lease taken by the final append is held throughout, and the upload is first sealed
/// (moved away from its key), so no other request can append between the hash and the
/// promotion: the bytes verified are exactly the bytes stored under the digest (REG-2).
#[allow(clippy::too_many_arguments)]
async fn finish(
    registry: &Registry,
    pool: &PgPool,
    repo: &Repo,
    repository: i64,
    user: i64,
    id: &RegistryUploadId,
    written: Written,
    expected: Digest,
) -> Result<()> {
    let key = id.to_string();
    let disk = disk().await?;
    let abandon = || async {
        let _ = db::delete_upload(pool, &key, repository, user).await;
    };
    let Some(sealed) = disk
        .seal(&StorageKey::registry_upload(id))
        .await
        .map_err(internal)?
    else {
        abandon().await;
        return Err(Code::BlobUploadUnknown.into());
    };
    if sealed.size() != written.size as u64 {
        abandon().await;
        return Err(lease_lost());
    }
    let actual = match written.single.as_deref() {
        Some(d) => d.parse::<Digest>().map_err(|_| Fail::Internal)?,
        None => Digest::from_sha256(disk.sealed_digest(&sealed).await.map_err(internal)?.sha256),
    };
    if actual != expected {
        abandon().await;
        return Err(Code::DigestInvalid.into());
    }
    let digest = expected.to_string();
    let mut tx = pool.begin().await.map_err(internal)?;
    db::lock_digest(&mut tx, &digest).await.map_err(internal)?;
    if !db::within_quota(
        &mut tx,
        repo.project.id,
        &digest,
        written.size,
        registry.project_quota,
    )
    .await
    .map_err(internal)?
    {
        drop(tx);
        abandon().await;
        return Err(over_quota());
    }
    if !db::finish_upload(&mut tx, &key, &written.lease.id)
        .await
        .map_err(internal)?
    {
        return Err(lease_lost());
    }
    disk.promote_sealed(sealed, &StorageKey::registry_blob(&expected.sha256()))
        .await
        .map_err(internal)?;
    db::store_blob(&mut tx, repository, &digest, written.size)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(())
}

async fn cancel_upload(pool: &PgPool, repo: &Repo, id: &RegistryUploadId) -> Result<Response> {
    let user = uploader(repo)?;
    let repository = repository_id(pool, repo)
        .await?
        .ok_or(Code::BlobUploadUnknown)?;
    if !db::delete_upload(pool, &id.to_string(), repository, user)
        .await
        .map_err(internal)?
    {
        return Err(Code::BlobUploadUnknown.into());
    }
    let disk = disk().await?;
    let _ = disk.delete(&StorageKey::registry_upload(id)).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---------------------------------------------------------------------------------------
// Manifests.

enum Reference {
    Tag(String),
    Digest(Digest),
}

fn reference(text: &str) -> Result<Reference> {
    if text.contains(':') {
        return digest_of(text).map(Reference::Digest);
    }
    if !name::valid_tag(text) {
        return Err(OciError::new(Code::ManifestInvalid)
            .with_message("invalid tag")
            .into());
    }
    Ok(Reference::Tag(text.to_owned()))
}

async fn read_limited(body: Body, limit: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.try_next().await.map_err(|_| {
        Fail::Oci(OciError::new(Code::ManifestInvalid).with_message("request body was interrupted"))
    })? {
        if out.len() + chunk.len() > limit {
            return Err(OciError::new(Code::ManifestInvalid)
                .with_status(413)
                .with_message("manifest is too large")
                .into());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Read a small stored blob in full (configs, signature payloads, manifests).
pub(crate) async fn read_blob(digest: &Digest, limit: u64) -> anyhow::Result<Option<Vec<u8>>> {
    let disk = storage()
        .await
        .map_err(|_| anyhow::anyhow!("storage unavailable"))?;
    let Some(object) = disk
        .open(&StorageKey::registry_blob(&digest.sha256()))
        .await?
    else {
        return Ok(None);
    };
    if object.size > limit {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(object.size as usize);
    object.reader.take(limit).read_to_end(&mut out).await?;
    Ok(Some(out))
}

fn manifest_error(e: manifest::ManifestError) -> Fail {
    match e {
        manifest::ManifestError::Unsupported => OciError::new(Code::ManifestInvalid)
            .with_message("unsupported manifest media type (Docker schema 1 is not accepted)")
            .into(),
        manifest::ManifestError::Invalid(why) => OciError::new(Code::ManifestInvalid)
            .with_message(why)
            .into(),
    }
}

fn platform_json(p: &manifest::Platform) -> serde_json::Value {
    serde_json::to_value(p).unwrap_or_default()
}

async fn put_manifest(
    pool: &PgPool,
    repo: &Repo,
    reference_text: &str,
    parts: &Parts,
    body: Body,
) -> Result<Response> {
    let reference = reference(reference_text)?;
    if parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .is_some_and(|n| n > manifest::MAX_MANIFEST_BYTES)
    {
        return Err(OciError::new(Code::ManifestInvalid)
            .with_status(413)
            .with_message("manifest is too large")
            .into());
    }
    let bytes = read_limited(body, manifest::MAX_MANIFEST_BYTES).await?;
    let digest = Digest::of(&bytes);
    if let Reference::Digest(d) = &reference
        && *d != digest
    {
        return Err(Code::DigestInvalid.into());
    }
    let content_type = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok());
    let parsed = manifest::parse(content_type, &bytes).map_err(manifest_error)?;
    let repository = db::ensure_repository(pool, repo.project.id, &repo.image)
        .await
        .map_err(internal)?;
    let mut references = Vec::new();
    if let Some(c) = &parsed.config {
        references.push(db::Reference {
            kind: "config",
            digest: c.digest.to_string(),
            media_type: c.media_type.clone(),
            size: c.size,
            platform: None,
        });
    }
    for l in &parsed.layers {
        references.push(db::Reference {
            kind: "layer",
            digest: l.digest.to_string(),
            media_type: l.media_type.clone(),
            size: l.size,
            platform: None,
        });
    }
    for m in &parsed.manifests {
        references.push(db::Reference {
            kind: "manifest",
            digest: m.digest.to_string(),
            media_type: m.media_type.clone(),
            size: m.size,
            platform: m.platform.as_ref().map(platform_json),
        });
    }
    let layer_types: Vec<&str> = parsed
        .layers
        .iter()
        .map(|l| l.media_type.as_str())
        .collect();
    // Content only: `artifactType` and the tag are chosen by the pusher (REG-1).
    let supply_chain = parsed.kind == Kind::Image
        && cosign::is_supply_chain_artifact(
            parsed.config.as_ref().map(|c| c.media_type.as_str()),
            &layer_types,
        );
    let tag = match &reference {
        Reference::Tag(t) => Some(t.clone()),
        Reference::Digest(_) => None,
    };
    // A new signature invalidates the verification of what it signs.
    let resign = if supply_chain {
        parsed
            .subject
            .as_ref()
            .map(|s| s.digest.to_string())
            .or_else(|| {
                tag.as_deref()
                    .and_then(cosign::legacy_subject)
                    .filter(|(_, suffix)| *suffix == "sig")
                    .map(|(d, _)| d.to_string())
            })
    } else {
        None
    };
    let image_config = parsed.config.as_ref().filter(|c| {
        c.media_type == manifest::OCI_CONFIG || c.media_type == manifest::DOCKER_CONFIG
    });
    let config = match image_config {
        Some(c) if !supply_chain && c.size as u64 <= manifest::MAX_CONFIG_BYTES as u64 => {
            match read_blob(&c.digest, manifest::MAX_CONFIG_BYTES as u64).await {
                Ok(Some(bytes)) => manifest::config_summary(&c.media_type, &bytes)
                    .and_then(|s| serde_json::to_value(s).ok()),
                _ => None,
            }
        }
        _ => None,
    };
    let scan = match parsed.kind {
        Kind::Index => None,
        Kind::Image if supply_chain => None,
        Kind::Image if image_config.is_some() => Some("pending"),
        Kind::Image => Some("unsupported"),
    };
    let record = db::NewManifest {
        repository_id: repository,
        project_id: repo.project.id,
        digest: digest.to_string(),
        media_type: parsed.media_type.clone(),
        size: bytes.len() as i64,
        content_size: parsed.content_size(),
        config_digest: parsed.config.as_ref().map(|c| c.digest.to_string()),
        config_media_type: parsed.config.as_ref().map(|c| c.media_type.clone()),
        subject_digest: parsed.subject.as_ref().map(|s| s.digest.to_string()),
        artifact_type: parsed.artifact_type.clone(),
        annotations: parsed.annotations.clone(),
        config,
        supply_chain,
        pushed_by: actor(&repo.claims),
        references,
        tag,
        resign,
        scan,
    };
    let disk = disk().await?;
    let text = digest.to_string();
    let mut tx = pool.begin().await.map_err(internal)?;
    db::lock_digest(&mut tx, &text).await.map_err(internal)?;
    disk.put_content_addressed(
        &bytes[..],
        PutOptions {
            max_bytes: manifest::MAX_MANIFEST_BYTES as u64,
            expected_sha256: Some(digest.sha256()),
        },
        StorageKey::registry_blob,
    )
    .await
    .map_err(internal)?;
    db::store_blob(&mut tx, repository, &text, bytes.len() as i64)
        .await
        .map_err(internal)?;
    match db::record_manifest(&mut tx, &record).await {
        Ok(_) => {}
        Err(db::PushError::MissingBlob) => {
            return Err(OciError::new(Code::ManifestBlobUnknown)
                .with_message("a config or layer blob is not in this repository")
                .into());
        }
        Err(db::PushError::MissingManifest) => {
            return Err(OciError::new(Code::ManifestBlobUnknown)
                .with_message("the index lists a manifest that is not in this repository")
                .into());
        }
        Err(db::PushError::SizeMismatch) => {
            return Err(OciError::new(Code::ManifestInvalid)
                .with_message("a descriptor size does not match the stored content")
                .into());
        }
        Err(db::PushError::Db(e)) => return Err(internal(e)),
    }
    tx.commit().await.map_err(internal)?;
    let mut r = StatusCode::CREATED.into_response();
    header(
        &mut r,
        "location",
        &format!("/v2/{}/manifests/{text}", repo.name),
    );
    header(&mut r, "docker-content-digest", &text);
    header(&mut r, "content-length", "0");
    if let Some(subject) = &parsed.subject {
        header(&mut r, "oci-subject", &subject.digest.to_string());
    }
    Ok(r)
}

/// Whether the signed-image policy lets this pull through.
async fn signed_pull_allowed(
    pool: &PgPool,
    repo: &Repo,
    repository: i64,
    m: &db::Manifest,
) -> Result<bool> {
    if !repo.project.require_signed_images || m.supply_chain || repo.claims.bigit.scanner {
        return Ok(true);
    }
    if let Some(job) = repo.claims.bigit.job_id
        && db::job_running(pool, job).await.map_err(internal)?
    {
        return Ok(true);
    }
    let digest: Digest = m.digest.parse().map_err(|_| Fail::Internal)?;
    let mut state = db::signature_state(pool, repository, &m.digest)
        .await
        .map_err(internal)?;
    if !(state.verified || state.parent_verified) && !m.signatures_checked {
        // Not verified yet (e.g. signed a moment ago): verify now.
        signing::verify(pool, repository, repo.project.id, &digest)
            .await
            .map_err(internal)?;
        state = db::signature_state(pool, repository, &m.digest)
            .await
            .map_err(internal)?;
    }
    Ok(state.verified || state.parent_verified)
}

/// Refuse (and audit) a pull the signed-image policy does not allow. Applies to every
/// route that hands out manifest bytes: the manifest endpoint and the blob endpoint,
/// which serves a manifest by its digest too (REG-3).
async fn enforce_signed_pull(
    pool: &PgPool,
    repo: &Repo,
    repository: i64,
    m: &db::Manifest,
    parts: &Parts,
) -> Result<()> {
    if signed_pull_allowed(pool, repo, repository, m).await? {
        return Ok(());
    }
    let ip = crate::identity::client_ip(parts).to_string();
    let _ = db::audit(
        pool,
        actor(&repo.claims),
        Some(&ip),
        "registry.pull_denied",
        repo.project.id,
        json!({"repository": repo.name, "digest": m.digest, "reason": "unsigned"}),
    )
    .await;
    Err(OciError::new(Code::Denied)
        .with_message("image is not signed by a trusted key")
        .into())
}

async fn get_manifest(
    pool: &PgPool,
    repo: &Repo,
    reference_text: &str,
    parts: &Parts,
) -> Result<Response> {
    let reference = reference(reference_text).map_err(|_| Fail::from(Code::ManifestUnknown))?;
    let Some(repository) = repository_id(pool, repo).await? else {
        return Err(Code::NameUnknown.into());
    };
    let found = match &reference {
        Reference::Tag(t) => db::manifest_by_tag(pool, repository, t).await,
        Reference::Digest(d) => db::manifest_by_digest(pool, repository, &d.to_string()).await,
    }
    .map_err(internal)?;
    let Some(m) = found else {
        return Err(Code::ManifestUnknown.into());
    };
    enforce_signed_pull(pool, repo, repository, &m, parts).await?;
    let digest: Digest = m.digest.parse().map_err(|_| Fail::Internal)?;
    let bytes = read_blob(&digest, manifest::MAX_MANIFEST_BYTES as u64)
        .await
        .map_err(internal)?
        .ok_or(Code::ManifestUnknown)?;
    if let Reference::Tag(t) = &reference
        && parts.method == Method::GET
        && !repo.claims.bigit.scanner
    {
        let _ = db::pulled(pool, repository, t).await;
    }
    let len = bytes.len();
    let body = if parts.method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(bytes)
    };
    let mut r = (StatusCode::OK, body).into_response();
    header(&mut r, "content-type", &m.media_type);
    header(&mut r, "content-length", &len.to_string());
    header(&mut r, "docker-content-digest", &m.digest);
    header(&mut r, "etag", &format!("\"{}\"", m.digest));
    Ok(r)
}

async fn delete_manifest(
    pool: &PgPool,
    repo: &Repo,
    reference_text: &str,
    parts: &Parts,
) -> Result<Response> {
    let reference = reference(reference_text)?;
    let Some(repository) = repository_id(pool, repo).await? else {
        return Err(Code::NameUnknown.into());
    };
    let ip = crate::identity::client_ip(parts).to_string();
    let deleted = match &reference {
        Reference::Digest(d) => {
            db::delete_manifest(
                pool,
                repository,
                repo.project.id,
                &d.to_string(),
                actor(&repo.claims),
                Some(&ip),
            )
            .await
        }
        Reference::Tag(t) => {
            db::delete_tag(
                pool,
                repository,
                repo.project.id,
                t,
                actor(&repo.claims),
                Some(&ip),
            )
            .await
        }
    }
    .map_err(internal)?;
    if !deleted {
        return Err(Code::ManifestUnknown.into());
    }
    Ok(StatusCode::ACCEPTED.into_response())
}

// ---------------------------------------------------------------------------------------
// Tags and referrers.

async fn tags(pool: &PgPool, repo: &Repo, parts: &Parts) -> Result<Response> {
    let Some(repository) = repository_id(pool, repo).await? else {
        return Err(Code::NameUnknown.into());
    };
    let n = match query(parts, "n") {
        Some(n) => n.parse::<i64>().ok().filter(|n| *n >= 0).ok_or(Fail::Oci(
            OciError::new(Code::Unsupported)
                .with_status(400)
                .with_message("invalid n"),
        ))?,
        None => MAX_TAGS_PAGE,
    };
    let limit = n.min(MAX_TAGS_PAGE);
    let last = query(parts, "last").unwrap_or_default();
    let mut names = if limit == 0 {
        Vec::new()
    } else {
        db::tag_names(pool, repository, &last, limit + 1)
            .await
            .map_err(internal)?
    };
    let more = names.len() as i64 > limit;
    names.truncate(limit as usize);
    let mut r = (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        json!({"name": repo.name, "tags": names}).to_string(),
    )
        .into_response();
    if more && let Some(last) = names.last() {
        header(
            &mut r,
            "link",
            &format!(
                "</v2/{}/tags/list?n={limit}&last={last}>; rel=\"next\"",
                repo.name
            ),
        );
    }
    Ok(r)
}

async fn referrers(pool: &PgPool, repo: &Repo, digest: &str, parts: &Parts) -> Result<Response> {
    let subject = digest_of(digest)?;
    let artifact_type = query(parts, "artifactType").filter(|t| !t.is_empty());
    let list = match repository_id(pool, repo).await? {
        Some(repository) => db::referrers(
            pool,
            repository,
            &subject.to_string(),
            artifact_type.as_deref(),
            MAX_REFERRERS,
        )
        .await
        .map_err(internal)?,
        None => Vec::new(),
    };
    let manifests: Vec<serde_json::Value> = list
        .into_iter()
        .map(|m| {
            let mut v = json!({"mediaType": m.media_type, "digest": m.digest, "size": m.size});
            if let Some(t) = m.artifact_type {
                v["artifactType"] = t.into();
            }
            if let Some(a) = m.annotations {
                v["annotations"] = a;
            }
            v
        })
        .collect();
    let mut r = (
        StatusCode::OK,
        [(header::CONTENT_TYPE, manifest::OCI_INDEX)],
        json!({"schemaVersion": 2, "mediaType": manifest::OCI_INDEX, "manifests": manifests})
            .to_string(),
    )
        .into_response();
    if artifact_type.is_some() {
        header(&mut r, "oci-filters-applied", "artifactType");
    }
    Ok(r)
}

#[cfg(test)]
mod route_tests {
    use super::*;

    #[test]
    fn routes() {
        assert_eq!(route("/v2/"), Some(Route::Base));
        assert_eq!(route("/v2/_catalog"), Some(Route::Catalog));
        assert_eq!(route("/v2/a/b/tags/list"), Some(Route::Tags("a/b".into())));
        assert_eq!(
            route("/v2/a/b/blobs/uploads/"),
            Some(Route::UploadStart("a/b".into()))
        );
        assert_eq!(
            route("/v2/a/b/blobs/uploads/0123"),
            Some(Route::Upload("a/b".into(), "0123".into()))
        );
        assert_eq!(
            route("/v2/a/b/blobs/sha256%3Aab"),
            Some(Route::Blob("a/b".into(), "sha256:ab".into()))
        );
        assert_eq!(
            route("/v2/a/b/blobs/blobs/sha256:ab"),
            Some(Route::Blob("a/b/blobs".into(), "sha256:ab".into()))
        );
        assert_eq!(
            route("/v2/a/b/manifests/latest"),
            Some(Route::Manifest("a/b".into(), "latest".into()))
        );
        assert_eq!(
            route("/v2/a/b/referrers/sha256:ab"),
            Some(Route::Referrers("a/b".into(), "sha256:ab".into()))
        );
        assert_eq!(route("/v2/a/b/other/x"), None);
        assert_eq!(route("/v2/a/b/blobs/%2F"), None);
        assert_eq!(route("/v3/"), None);
    }

    #[test]
    fn ranges() {
        let mut h = HeaderMap::new();
        assert_eq!(byte_range(&h, 10), Ok(None));
        h.insert(header::RANGE, "bytes=2-4".parse().unwrap());
        assert_eq!(byte_range(&h, 10), Ok(Some((2, 4))));
        h.insert(header::RANGE, "bytes=2-".parse().unwrap());
        assert_eq!(byte_range(&h, 10), Ok(Some((2, 9))));
        h.insert(header::RANGE, "bytes=-3".parse().unwrap());
        assert_eq!(byte_range(&h, 10), Ok(Some((7, 9))));
        h.insert(header::RANGE, "bytes=8-100".parse().unwrap());
        assert_eq!(byte_range(&h, 10), Ok(Some((8, 9))));
        for bad in ["bytes=10-", "bytes=5-2", "items=1-2", "bytes=x-1"] {
            h.insert(header::RANGE, bad.parse().unwrap());
            assert!(byte_range(&h, 10).is_err(), "{bad}");
        }
        let mut h = HeaderMap::new();
        h.insert(header::CONTENT_RANGE, "0-9".parse().unwrap());
        assert_eq!(content_range(&h), Ok(Some((0, 9))));
        h.insert(header::CONTENT_RANGE, "bytes 10-19/*".parse().unwrap());
        assert_eq!(content_range(&h), Ok(Some((10, 19))));
        h.insert(header::CONTENT_RANGE, "9-0".parse().unwrap());
        assert!(content_range(&h).is_err());
    }
}
