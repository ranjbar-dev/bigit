//! Markdown attachments for issues, merge requests and comments.
//!
//! `POST /api/v1/projects/{id}/uploads?filename=` streams the raw request body into
//! storage at `uploads/<project_id>/<secret>` (capped at 10 MiB, per-user rate limited),
//! sniffs the content from its first bytes (never trusting the name or the declared type)
//! and records the upload. `GET /-/uploads/{project_id}/{secret}/{filename}` authorizes
//! the viewer as a reader of the project first (hidden → 404), then streams the object
//! with `upload::serve_headers`: only PNG, JPEG, GIF and WebP are inline, everything else
//! is an attachment, always with `nosniff` and a sandboxing CSP.
use crate::namespaces::{Authorized, Bucket};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Query},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::get,
};
use bigit_db::uploads as db;
use bigit_server::code_review::{self as api, Upload};
use bigit_storage::{
    LocalDisk, PutOptions, Storage, StorageError, StorageKey, UploadSecret,
    upload::{self, ContentKind},
};
use futures_util::TryStreamExt;
use serde::Deserialize;
use std::path::PathBuf;
use tokio::{io::AsyncReadExt, sync::OnceCell};
use tokio_util::io::{ReaderStream, StreamReader};

type Result<T> = std::result::Result<T, Status>;
const HIDDEN: Status = Status::NOT_FOUND;
const BAD: Status = Status::BAD_REQUEST;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;

/// The headers of every download of user-controlled bytes that is not an upload (raw
/// blobs, repository archives, job artifacts), SECURITY.md §4: an attachment with a safely
/// quoted file name (RFC 6266 and RFC 8187, so a `"` or `;` in a name cannot add
/// parameters), `nosniff`, the sandbox CSP uploads get, and same-origin CORP.
pub(crate) fn download_headers(content_type: &'static str, file_name: &str) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(header::CONTENT_DISPOSITION, attachment(file_name));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(upload::UPLOAD_CSP),
    );
    h.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
    h
}

/// `Content-Disposition: attachment` for `file_name`, safely quoted.
pub(crate) fn attachment(file_name: &str) -> HeaderValue {
    let value = upload::content_disposition(upload::Disposition::Attachment, file_name);
    // The value is printable ASCII by construction; a plain attachment is the fallback.
    HeaderValue::from_str(&value).unwrap_or_else(|_| HeaderValue::from_static("attachment"))
}

/// Largest attachment (the request body limit is the same).
pub(crate) const MAX_UPLOAD: u64 = 10 * 1024 * 1024;

pub fn register(app: Router) -> Router {
    api::create_upload(app, create).route("/-/uploads/{project_id}/{secret}/{filename}", get(serve))
}

/// The object store root: `BIGIT__STORAGE_ROOT` (default `/data/storage`), one volume so
/// that temporary files and objects share a file system. Tests use a per-process
/// temporary directory.
pub(crate) fn root() -> PathBuf {
    #[cfg(test)]
    {
        std::env::temp_dir().join(format!("bigit-test-storage-{}", std::process::id()))
    }
    #[cfg(not(test))]
    {
        std::env::var_os("BIGIT__STORAGE_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/data/storage"))
    }
}

pub(crate) async fn storage() -> Result<&'static LocalDisk> {
    static STORAGE: OnceCell<LocalDisk> = OnceCell::const_new();
    STORAGE
        .get_or_try_init(|| async { LocalDisk::new(root()).await })
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "upload storage unavailable");
            ERROR
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Name {
    filename: String,
}

async fn create(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<Name>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<Upload>> {
    let scope = crate::issues::project(&a, &id, true, false).await?;
    if q.filename.is_empty() || q.filename.len() > 1024 || q.filename.contains('\0') {
        return Err(BAD);
    }
    let name = upload::sanitize_file_name(&q.filename);
    a.limit(Bucket::Upload).await?;
    let store = storage().await?;
    let secret = UploadSecret::generate();
    let key = StorageKey::upload(scope.id, &secret).map_err(|_| ERROR)?;
    if body_length(&headers).is_some_and(|n| n > MAX_UPLOAD) {
        return Err(Status::PAYLOAD_TOO_LARGE);
    }
    let reader = StreamReader::new(body.into_data_stream().map_err(stream_error));
    let stored = store
        .put(&key, reader, PutOptions::max_bytes(MAX_UPLOAD))
        .await
        .map_err(|e| match e {
            StorageError::TooLarge { .. } => Status::PAYLOAD_TOO_LARGE,
            StorageError::Io(e) if e.kind() == std::io::ErrorKind::FileTooLarge => {
                Status::PAYLOAD_TOO_LARGE
            }
            // A body cut short by the client.
            StorageError::Io(_) => BAD,
            _ => ERROR,
        })?;
    let kind = match sniff(store, &key, stored.size).await {
        Ok(kind) => kind,
        Err(status) => {
            let _ = store.delete(&key).await;
            return Err(status);
        }
    };
    let size = i64::try_from(stored.size).map_err(|_| ERROR)?;
    let inserted = db::insert(
        &a.pool,
        &db::NewUpload {
            project_id: scope.id,
            uploader_id: a.viewer,
            secret: secret.as_str(),
            file_name: &name,
            size,
            sha256: &stored.sha256.to_hex(),
            kind: kind.as_str(),
        },
    )
    .await;
    if inserted.is_err() {
        let _ = store.delete(&key).await;
        return Err(ERROR);
    }
    let url = upload::markdown_path(&secret, &name);
    let full_path = format!(
        "/-/uploads/{}{}",
        scope.id,
        url.strip_prefix("/uploads").unwrap_or(&url)
    );
    Ok(Json(Upload {
        markdown: upload::markdown_link(&secret, &name, kind),
        alt: name,
        url,
        full_path,
        size,
    }))
}

/// The bytes of an upload of `project`, for a caller that checked access itself (the agent
/// runner fetching a chat's files). Never rendered: an attachment with `nosniff`.
pub(crate) async fn content(project: i64, secret: &str) -> Result<Response> {
    let secret = UploadSecret::parse(secret).ok_or(HIDDEN)?;
    let key = StorageKey::upload(project, &secret).map_err(|_| ERROR)?;
    let object = storage()
        .await?
        .open(&key)
        .await
        .map_err(|_| ERROR)?
        .ok_or(HIDDEN)?;
    let mut headers = download_headers("application/octet-stream", "attachment");
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(object.size));
    let body = Body::from_stream(ReaderStream::new(object.reader));
    Ok((headers, body).into_response())
}

fn body_length(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(header::CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .parse()
        .ok()
}

/// The request body limit surfaces as a stream error: report it as too large.
fn stream_error(e: axum::Error) -> std::io::Error {
    let inner = e.into_inner();
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(inner.as_ref());
    while let Some(err) = source {
        if err.is::<http_body_util::LengthLimitError>() {
            return std::io::Error::from(std::io::ErrorKind::FileTooLarge);
        }
        source = err.source();
    }
    std::io::Error::other("request body failed")
}

/// Judge the stored bytes; an empty upload is rejected.
async fn sniff(store: &LocalDisk, key: &StorageKey, size: u64) -> Result<ContentKind> {
    if size == 0 {
        return Err(BAD);
    }
    let object = store.open(key).await.map_err(|_| ERROR)?.ok_or(ERROR)?;
    let mut head = Vec::with_capacity(upload::SNIFF_LEN);
    object
        .reader
        .take(upload::SNIFF_LEN as u64)
        .read_to_end(&mut head)
        .await
        .map_err(|_| ERROR)?;
    Ok(upload::sniff(&head))
}

async fn serve(
    a: Authorized,
    Path((project_id, secret, filename)): Path<(String, String, String)>,
) -> Result<Response> {
    // Authorize the project before looking at the upload: hidden projects are 404.
    let scope = crate::issues::project(&a, &project_id, false, false).await?;
    let secret = UploadSecret::parse(&secret).ok_or(HIDDEN)?;
    let row = db::find(&a.pool, scope.id, secret.as_str())
        .await
        .map_err(|_| ERROR)?
        .ok_or(HIDDEN)?;
    if row.file_name != filename {
        return Err(HIDDEN);
    }
    let kind = ContentKind::parse(&row.kind).ok_or(ERROR)?;
    let key = StorageKey::upload(scope.id, &secret).map_err(|_| ERROR)?;
    let object = storage()
        .await?
        .open(&key)
        .await
        .map_err(|_| ERROR)?
        .ok_or(HIDDEN)?;
    let mut headers = HeaderMap::new();
    for (name, value) in upload::serve_headers(kind, &row.file_name) {
        headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_str(&value).map_err(|_| ERROR)?,
        );
    }
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(object.size));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    let body = Body::from_stream(ReaderStream::new(object.reader));
    Ok((headers, body).into_response())
}

#[cfg(test)]
mod header_tests {
    use super::*;

    #[test]
    fn downloads_are_sandboxed_attachments() {
        let h = download_headers("application/octet-stream", "a\";x=\"y.html");
        assert_eq!(h[header::CONTENT_TYPE], "application/octet-stream");
        let disposition = h[header::CONTENT_DISPOSITION].to_str().unwrap();
        assert!(
            disposition.starts_with("attachment; filename=\"a_;x=_y.html\""),
            "{disposition}"
        );
        // Exactly the two quotes around the ASCII name: none from the file name.
        assert_eq!(disposition.matches('"').count(), 2, "{disposition}");
        assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(h[header::CONTENT_SECURITY_POLICY], upload::UPLOAD_CSP);
        assert_eq!(h["cross-origin-resource-policy"], "same-origin");
        assert_eq!(
            attachment("artifacts-7.zip"),
            "attachment; filename=\"artifacts-7.zip\"; filename*=UTF-8''artifacts-7.zip"
        );
    }
}
