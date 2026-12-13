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
