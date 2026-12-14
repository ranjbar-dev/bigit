//! Package registries (M6, docs/REGISTRY.md §2): npm, cargo (sparse index) and generic
//! packages, served by the API listener.
//!
//! * `auth`: credentials (PATs with package scopes, deploy and project tokens,
//!   `CI_JOB_TOKEN`) and the one permission decision every endpoint uses.
//! * `npm`, `cargo`, `generic`: the client protocols. npm and cargo answer errors in their
//!   own JSON format (marked with [`NativeBody`] so the API envelope keeps them); generic
//!   packages are part of the REST API and answer problem+json.
//! * `api`: the package pages of the UI (lists, details, deletes, settings).
//! * `tasks`: the cleanup of unreferenced files and abandoned uploads (a server task: the
//!   server owns the storage volume).
//!
//! Every upload is streamed into `packages/uploads/<random>` with a size cap and hashed
//! while streaming, checked, and then moved to its content address
//! `packages/<type>/<project>/sha256/<aa>/<hex>` in the transaction that records it
//! ([`commit`]); nothing a client sends becomes part of a path.
use axum::{
    Router,
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode as Status, header, request::Parts},
    response::{IntoResponse, Response},
};
use bigit_db::{
    PgPool,
    packages::{self as db, Target},
};
use bigit_registry::packages::PackageType;
use bigit_storage::{
    LocalDisk, PackageStore, PutOptions, Sha256Digest, Storage, StorageError, StorageKey,
    StoredObject, UploadSecret,
};
use serde_json::Value;
use std::sync::LazyLock;
use tokio::io::AsyncRead;
use tokio_util::io::ReaderStream;

pub(crate) mod api;
pub(crate) mod auth;
pub(crate) mod cargo;
#[cfg(test)]
mod clients;
pub(crate) mod generic;
pub(crate) mod npm;
pub(crate) mod tasks;
#[cfg(test)]
mod tests;

/// Marks a response whose error body is in a package client's own format (npm, cargo):
/// the API envelope leaves such bodies alone instead of rewriting them to problem+json.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NativeBody;

/// Caps and the public origin used in URLs handed to clients.
#[derive(Debug, Clone)]
pub(crate) struct Settings {
    /// `https://bigit.example` without a trailing slash.
    pub origin: String,
    /// Largest npm tarball.
    pub npm_bytes: u64,
    /// Largest `.crate` file.
    pub cargo_bytes: u64,
    /// Largest generic file.
    pub generic_bytes: u64,
    /// Stored bytes per project (0: unlimited).
    pub quota: i64,
}

const MIB: u64 = 1024 * 1024;

fn env_bytes(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

static DEFAULTS: LazyLock<Settings> = LazyLock::new(|| Settings {
    origin: bigit_mail::origin(),
    npm_bytes: env_bytes("BIGIT__PACKAGES__MAX_NPM_BYTES", 256 * MIB),
    cargo_bytes: env_bytes("BIGIT__PACKAGES__MAX_CARGO_BYTES", 128 * MIB),
    generic_bytes: env_bytes("BIGIT__PACKAGES__MAX_GENERIC_BYTES", 5 * 1024 * MIB),
    quota: i64::try_from(env_bytes(
        "BIGIT__PACKAGES__PROJECT_QUOTA_BYTES",
        50 * 1024 * MIB,
    ))
    .unwrap_or(i64::MAX),
});

impl Settings {
    /// The settings of this request: an override installed as an extension (tests, or a
    /// server with a different public origin), else the environment.
    pub(crate) fn of(parts: &Parts) -> Self {
        parts
            .extensions
            .get::<Settings>()
            .cloned()
            .unwrap_or_else(|| DEFAULTS.clone())
    }
}

/// UI routes, inside the API's body limit, timeout and compression.
pub(crate) fn register_api(app: Router) -> Router {
    api::register(app)
}

/// Client protocol routes: outside the API's 10 MiB body limit and 30 s timeout (uploads
/// stream up to the per-format caps), with their own concurrency limit.
pub(crate) fn register(app: Router) -> Router {
    let r = Router::new();
    let r = npm::register(r);
    let r = cargo::register(r);
    let r = generic::register(r);
    app.merge(
        r.layer(axum::extract::DefaultBodyLimit::disable())
            .layer(tower::limit::GlobalConcurrencyLimitLayer::new(256)),
    )
}

pub(crate) fn store(kind: PackageType) -> PackageStore {
    match kind {
        PackageType::Npm => PackageStore::Npm,
        PackageType::Cargo => PackageStore::Cargo,
        PackageType::Generic => PackageStore::Generic,
    }
}

pub(crate) async fn disk() -> Result<&'static LocalDisk, Status> {
    crate::uploads::storage().await
}

/// The stored object of a file.
pub(crate) fn file_key(
    kind: PackageType,
    project: i64,
    sha256: &str,
) -> Result<StorageKey, Status> {
    let digest = Sha256Digest::from_hex(sha256).ok_or(Status::INTERNAL_SERVER_ERROR)?;
    StorageKey::package_file(store(kind), project, &digest)
        .map_err(|_| Status::INTERNAL_SERVER_ERROR)
}

/// An upload received into `packages/uploads/` (not yet checked or recorded).
#[derive(Debug)]
pub(crate) struct Staged {
    pub key: StorageKey,
    pub object: StoredObject,
}

/// Why staging failed.
#[derive(Debug)]
pub(crate) enum StageError {
    TooLarge,
    /// The body stream failed (client gone, malformed framing).
    Body,
    Internal,
}

/// Stream `body` into a new upload object, at most `max` bytes, hashing it.
pub(crate) async fn stage<R: AsyncRead + Send + Unpin>(
    body: R,
    max: u64,
) -> Result<Staged, StageError> {
    let disk = disk().await.map_err(|_| StageError::Internal)?;
    let key = StorageKey::package_upload(&UploadSecret::generate());
    match disk.put(&key, body, PutOptions::max_bytes(max)).await {
        Ok(object) => Ok(Staged { key, object }),
        Err(StorageError::TooLarge { .. }) => Err(StageError::TooLarge),
        Err(StorageError::Io(e)) if e.kind() != std::io::ErrorKind::PermissionDenied => {
            Err(StageError::Body)
        }
        Err(e) => {
            tracing::error!(error = %e, "package upload failed");
            Err(StageError::Internal)
        }
    }
}

impl Staged {
    /// Remove the upload (it was refused).
    pub(crate) async fn discard(self) {
        if let Ok(disk) = disk().await {
            let _ = disk.delete(&self.key).await;
        }
    }

    pub(crate) fn sha256(&self) -> String {
        self.object.sha256.to_hex()
    }
}

/// A file to record, with the package version it belongs to.
#[derive(Debug, Clone)]
pub(crate) struct Record<'a> {
    pub kind: PackageType,
    pub name: &'a str,
    pub normalized: &'a str,
    pub version: &'a str,
    pub status: &'a str,
    /// Generic uploads: apply `status` to an existing version.
    pub set_status: bool,
    pub metadata: Value,
    pub readme: Option<&'a str>,
    pub file_name: &'a str,
    pub sha1: Option<&'a str>,
    pub sha512: Option<&'a str>,
    pub creator: Option<i64>,
    pub pipeline: Option<i64>,
    /// npm and cargo: the version must be new (ignoring build metadata for cargo).
    pub new_version: bool,
    /// npm and cargo: the name belongs to one project per top-level namespace.
    pub unique_name: bool,
    /// npm dist-tags to point at the version.
    pub tags: &'a [String],
}

/// Why recording failed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CommitError {
    /// Another project of the top-level namespace holds the name.
    NameTaken,
    /// The version exists (npm, cargo).
    VersionExists,
    /// The version already has a file of that name (generic).
    FileExists,
    /// The project's quota would be exceeded.
    Quota,
    Internal,
}

/// Record a staged upload: check the name, version and quota, move the object to its
/// content address and insert the rows, in one transaction under the name and content
/// locks. The staged upload is consumed either way.
pub(crate) async fn commit(
    pool: &PgPool,
    settings: &Settings,
    target: &Target,
    staged: Staged,
    r: Record<'_>,
) -> Result<(i64, i64), CommitError> {
    let result = commit_inner(pool, settings, target, &staged, r).await;
    if result.is_err() {
        // Not moved (or moved and queued for the cleanup check): drop the upload.
        staged.discard().await;
    }
    result
}

async fn commit_inner(
    pool: &PgPool,
    settings: &Settings,
    target: &Target,
    staged: &Staged,
    r: Record<'_>,
) -> Result<(i64, i64), CommitError> {
    let fail = |e: bigit_db::Error| {
        tracing::error!(error = %e, "recording a package failed");
        CommitError::Internal
    };
    let kind = r.kind.as_str();
    let sha256 = staged.sha256();
    let dest = file_key(r.kind, target.id, &sha256).map_err(|_| CommitError::Internal)?;
    let size = i64::try_from(staged.object.size).map_err(|_| CommitError::Internal)?;
    // Queued first: if anything below fails after the move, the cleanup task finds it.
    db::queue_orphan(pool, target.id, kind, &sha256)
        .await
        .map_err(fail)?;
    let mut tx = pool.begin().await.map_err(fail)?;
    if r.unique_name {
        db::lock_name(&mut tx, target.root_namespace_id, kind, r.normalized)
            .await
            .map_err(fail)?;
        if db::name_taken(
            &mut tx,
            target.root_namespace_id,
            kind,
            r.normalized,
            target.id,
        )
        .await
        .map_err(fail)?
        {
            return Err(CommitError::NameTaken);
        }
    }
    if r.new_version
        && db::version_exists(
            &mut tx,
            target.id,
            kind,
            r.normalized,
            if r.kind == PackageType::Cargo {
                r.version.split('+').next().unwrap_or(r.version)
            } else {
                r.version
            },
            r.kind == PackageType::Cargo,
        )
        .await
        .map_err(fail)?
    {
        return Err(CommitError::VersionExists);
    }
    let package = db::upsert_package(
        &mut tx,
        &db::NewPackage {
            project: target.id,
            kind,
            name: r.name,
            normalized: r.normalized,
            version: r.version,
            status: r.status,
            metadata: r.metadata,
            readme: r.readme,
            creator: r.creator,
            pipeline: r.pipeline,
        },
        r.set_status,
    )
    .await
    .map_err(fail)?;
    if db::file_exists(&mut tx, package, r.file_name)
        .await
        .map_err(fail)?
    {
        return Err(CommitError::FileExists);
    }
    if !db::within_quota(&mut tx, target.id, size, settings.quota)
        .await
        .map_err(fail)?
    {
        return Err(CommitError::Quota);
    }
    db::lock_content(&mut tx, target.id, kind, &sha256)
        .await
        .map_err(fail)?;
    let disk = disk().await.map_err(|_| CommitError::Internal)?;
    disk.promote(&staged.key, &dest).await.map_err(|e| {
        tracing::error!(error = %e, "moving a package file into place failed");
        CommitError::Internal
    })?;
    let file = db::insert_file(
        &mut tx,
        package,
        target.id,
        kind,
        &db::NewFile {
            file_name: r.file_name,
            size,
            sha256: &sha256,
            sha1: r.sha1,
            sha512: r.sha512,
        },
        r.creator,
    )
    .await
    .map_err(fail)?;
    for tag in r.tags {
        db::set_tag(&mut tx, target.id, r.normalized, tag, package)
            .await
            .map_err(fail)?;
    }
    tx.commit().await.map_err(fail)?;
    Ok((package, file))
}

/// Stream a stored file as a download: an attachment, `nosniff`, a sandboxing CSP, the
/// SHA-256 as a strong ETag (`If-None-Match` answers 304).
pub(crate) async fn serve(
    headers: &HeaderMap,
    kind: PackageType,
    project: i64,
    file_name: &str,
    size: i64,
    sha256: &str,
    content_type: &'static str,
) -> Result<Response, Status> {
    let etag = format!("\"{sha256}\"");
    let mut response = if not_modified(headers, &etag) {
        Status::NOT_MODIFIED.into_response()
    } else {
        let key = file_key(kind, project, sha256)?;
        let object = disk()
            .await?
            .open(&key)
            .await
            .map_err(|_| Status::INTERNAL_SERVER_ERROR)?
            .ok_or(Status::NOT_FOUND)?;
        if i64::try_from(object.size).ok() != Some(size) {
            tracing::error!(project, "stored package file has the wrong size");
            return Err(Status::INTERNAL_SERVER_ERROR);
        }
        let mut r = Body::from_stream(ReaderStream::new(object.reader)).into_response();
        let h = r.headers_mut();
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
        h.insert(header::CONTENT_LENGTH, HeaderValue::from(object.size));
        let disposition = bigit_storage::upload::content_disposition(
            bigit_storage::upload::Disposition::Attachment,
            file_name,
        );
        if let Ok(v) = HeaderValue::from_str(&disposition) {
            h.insert(header::CONTENT_DISPOSITION, v);
        }
        r
    };
    let h = response.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(bigit_storage::upload::UPLOAD_CSP),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(response)
}

/// Whether `If-None-Match` matches `etag` (a quoted strong tag).
pub(crate) fn not_modified(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag || t.trim() == "*"))
}

/// A quoted strong ETag over `bytes`.
pub(crate) fn etag(bytes: &[u8]) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(bytes);
    let mut out = String::with_capacity(66);
    out.push('"');
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out.push('"');
    out
}

/// A refusal of a client protocol, rendered by each protocol in its own format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fail {
    /// No or an invalid credential.
    Unauthorized,
    Forbidden(String),
    NotFound,
    Bad(String),
    Conflict(String),
    TooLarge(String),
    Throttled,
    Internal,
}

impl Fail {
    pub(crate) fn status(&self) -> Status {
        match self {
            Self::Unauthorized => Status::UNAUTHORIZED,
            Self::Forbidden(_) => Status::FORBIDDEN,
            Self::NotFound => Status::NOT_FOUND,
            Self::Bad(_) => Status::BAD_REQUEST,
            Self::Conflict(_) => Status::CONFLICT,
            Self::TooLarge(_) => Status::PAYLOAD_TOO_LARGE,
            Self::Throttled => Status::TOO_MANY_REQUESTS,
            Self::Internal => Status::INTERNAL_SERVER_ERROR,
        }
    }

    pub(crate) fn message(&self) -> String {
        match self {
            Self::Unauthorized => "authentication required: use a personal access token with the read_package or write_package scope, a deploy token or CI_JOB_TOKEN".into(),
            Self::NotFound => "not found".into(),
            Self::Throttled => "too many requests".into(),
            Self::Internal => "internal error".into(),
            Self::Forbidden(m) | Self::Bad(m) | Self::Conflict(m) | Self::TooLarge(m) => m.clone(),
        }
    }

    pub(crate) fn forbidden() -> Self {
        Self::Forbidden("you are not allowed to do this".into())
    }
}

impl From<auth::AuthError> for Fail {
    fn from(e: auth::AuthError) -> Self {
        match e {
            auth::AuthError::Missing | auth::AuthError::Invalid => Self::Unauthorized,
            auth::AuthError::Throttled => Self::Throttled,
            auth::AuthError::Internal => Self::Internal,
        }
    }
}

impl From<Status> for Fail {
    fn from(s: Status) -> Self {
        match s {
            Status::NOT_FOUND => Self::NotFound,
            Status::UNAUTHORIZED => Self::Unauthorized,
            Status::FORBIDDEN => Self::forbidden(),
            Status::TOO_MANY_REQUESTS => Self::Throttled,
            _ => Self::Internal,
        }
    }
}

impl From<CommitError> for Fail {
    fn from(e: CommitError) -> Self {
        match e {
            CommitError::NameTaken => Self::Forbidden(
                "another project of this namespace already publishes a package with this name"
                    .into(),
            ),
            CommitError::VersionExists => Self::Forbidden(
                "this version was already published; versions cannot be overwritten".into(),
            ),
            CommitError::FileExists => Self::Conflict(
                "this version already has a file with that name; delete it first".into(),
            ),
            CommitError::Quota => {
                Self::TooLarge("the project's package storage quota is used up".into())
            }
            CommitError::Internal => Self::Internal,
        }
    }
}

/// Apply a decision: hidden projects are not found, the rest is forbidden.
pub(crate) fn allow(decision: bigit_registry::packages::policy::Decision) -> Result<(), Fail> {
    use bigit_registry::packages::policy::Decision;
    match decision {
        Decision::Allow => Ok(()),
        Decision::Hidden => Err(Fail::NotFound),
        Decision::Forbidden => Err(Fail::forbidden()),
    }
}

/// The project a namespace-level publish goes to when nothing else names one: a
/// project-bound token's own project, else the namespace's `packages` project, created
/// on first use for a user who may create projects there (group Maintainer+).
pub(crate) async fn default_project(
    pool: &PgPool,
    principal: &auth::Principal,
    ns: &db::Namespace,
) -> Result<Target, Fail> {
    if let Some(project) = principal.project {
        if !db::project_in(pool, project, ns.id)
            .await
            .map_err(|_| Fail::Internal)?
        {
            return Err(Fail::NotFound);
        }
        return principal.target(pool, project).await?.ok_or(Fail::NotFound);
    }
    let path = format!("{}/packages", ns.full_path);
    if let Some(t) = principal.target_by_path(pool, &path).await? {
        return Ok(t);
    }
    let no_project = || {
        Fail::Bad(format!(
            "there is no project {path}: create it, or publish through a project endpoint"
        ))
    };
    let Some(group_id) = ns.group_id else {
        return Err(no_project());
    };
    if ns.level < 40 || !principal.scoped(bigit_registry::packages::policy::Need::Write) {
        return Err(no_project());
    }
    let group = bigit_db::namespaces::group(
        pool,
        principal.user,
        bigit_db::namespaces::Lookup::Id(group_id),
    )
    .await
    .map_err(|_| Fail::Internal)?
    .ok_or(Fail::NotFound)?;
    let created = bigit_db::namespaces::begin_project(
        pool,
        principal.user,
        group,
        "packages".into(),
        "packages",
        "private".into(),
    )
    .await;
    let (project, tx) = match created {
        Ok(v) => v,
        // Created concurrently: use it.
        Err(e) if bigit_db::namespaces::is_conflict(&e) => {
            return principal
                .target_by_path(pool, &path)
                .await?
                .ok_or(Fail::Internal);
        }
        Err(_) => return Err(Fail::Internal),
    };
    let id = project.id;
    crate::refs::storage::run(move || {
        #[cfg(test)]
        let isolated = tempfile::tempdir().map_err(|_| Status::INTERNAL_SERVER_ERROR)?;
        #[cfg(test)]
        let root = isolated.path().to_path_buf();
        #[cfg(not(test))]
        let root = bigit_git::repo::root();
        bigit_git::repo::initialize(&root, id, None).map_err(|_| Status::INTERNAL_SERVER_ERROR)?;
        Ok(())
    })
    .await
    .map_err(|_| Fail::Internal)?;
    tx.commit().await.map_err(|_| Fail::Internal)?;
    tracing::info!(project = id, "created the packages project of a namespace");
    principal.target(pool, id).await?.ok_or(Fail::Internal)
}

/// Inspect a staged archive on a blocking thread.
pub(crate) async fn inspect(
    staged: &Staged,
    layout: bigit_registry::packages::archive::Layout,
) -> Result<bigit_registry::packages::archive::Inspection, Fail> {
    let path = disk().await?.path(&staged.key);
    tokio::task::spawn_blocking(move || {
        let file = std::fs::File::open(path).map_err(|_| Fail::Internal)?;
        bigit_registry::packages::archive::inspect(
            std::io::BufReader::new(file),
            &layout,
            bigit_registry::packages::archive::Limits::default(),
        )
        .map_err(|e| Fail::Bad(e.to_string()))
    })
    .await
    .map_err(|_| Fail::Internal)?
}

/// Lowercase hex of bytes.
pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Bytes of lowercase hex.
pub(crate) fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

/// The caller's address (for throttling and audit events).
pub(crate) fn client_ip(parts: &Parts) -> String {
    crate::identity::client_ip(parts).to_string()
}
