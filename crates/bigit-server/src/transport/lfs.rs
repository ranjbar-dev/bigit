//! Git LFS server (REPO-6): the batch API, the `basic` transfer adapter, the File Locking
//! API and SSH `git-lfs-authenticate`, under `/<project>.git/info/lfs/` next to Git smart
//! HTTP (GitLab FOSS `Repositories::LfsApiController` / `LfsLocksApiController` are the
//! reference for behavior; the protocol is the Git LFS API specification).
//!
//! Credentials are the ones Git over HTTP accepts (password without 2FA, personal access
//! tokens with a repository scope, deploy and project tokens, read-only CI job tokens).
//! Transfer actions carry a short-lived `RemoteAuth` token instead of echoing those
//! credentials: the token is sealed with the instance master key (XChaCha20-Poly1305)
//! under associated data naming the project, so it cannot be forged, read, or replayed
//! against another project, and it names the operation (download or upload). Access is
//! re-checked on every request, so a revoked membership ends a token at once.
//!
//! Objects are stored once, content addressed, and linked per project: an object is only
//! downloadable from a project it is linked to, and linking requires uploading the full
//! content (verified against the oid while streaming), so knowing an oid never grants it.
use super::*;
use axum::{
    body::to_bytes,
    extract::Request,
    http::{HeaderValue, Uri},
};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bigit_db::lfs as store;
use bigit_storage::{PutOptions, Sha256Digest, Storage as _, StorageError, StorageKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncSeekExt;

#[cfg(test)]
mod tests;

const CONTENT_TYPE: &str = "application/vnd.git-lfs+json";
/// Lifetime of a `RemoteAuth` token (SSH and transfer actions).
const TOKEN_SECONDS: i64 = 1800;
const MAX_BATCH_OBJECTS: usize = 1000;
const MAX_JSON: usize = 1024 * 1024;
const MAX_LOCK_PATH: usize = 4096;
static UPLOADS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);

/// The public origin for action URLs (`BIGIT__EXTERNAL_URL`); tests set it per router.
#[derive(Clone)]
pub(crate) struct Origin(pub(crate) String);

/// Largest object and largest total per project, in bytes
/// (`BIGIT__LFS__MAX_OBJECT_SIZE`, default 5 GiB; `BIGIT__LFS__PROJECT_LIMIT`, default
/// 10 GiB).
pub(crate) fn limits() -> (i64, i64) {
    static LIMITS: std::sync::OnceLock<(i64, i64)> = std::sync::OnceLock::new();
    *LIMITS.get_or_init(|| {
        let read = |name: &str, default: i64| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.parse::<i64>().ok())
                .filter(|v| *v > 0)
                .unwrap_or(default)
        };
        (
            read("BIGIT__LFS__MAX_OBJECT_SIZE", 5 << 30),
            read("BIGIT__LFS__PROJECT_LIMIT", 10 << 30),
        )
    })
}

/// Whether the path belongs to the LFS API.
pub(super) fn matches(path: &str) -> bool {
    path.contains(".git/info/lfs/")
}

#[derive(Serialize, Deserialize)]
struct Grant {
    /// User.
    u: i64,
    /// Upload (write) allowed.
    w: bool,
    /// Expiry, Unix seconds.
    e: i64,
}

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

/// A `RemoteAuth` token for `user` on `project`.
pub(super) fn issue(
    key: &bigit_crypto::MasterKey,
    project: i64,
    user: i64,
    write: bool,
) -> Option<String> {
    let grant = serde_json::to_vec(&Grant {
        u: user,
        w: write,
        e: now() + TOKEN_SECONDS,
    })
    .ok()?;
    let sealed = key.seal_column("lfs", "token", project, &grant).ok()?;
    Some(URL_SAFE_NO_PAD.encode(sealed))
}

fn redeem(key: &bigit_crypto::MasterKey, project: i64, token: &str) -> Option<Grant> {
    if token.len() > 512 || project <= 0 {
        return None;
    }
    let sealed = URL_SAFE_NO_PAD.decode(token).ok()?;
    let plain = key.open_column("lfs", "token", project, &sealed).ok()?;
    let grant: Grant = serde_json::from_slice(&plain).ok()?;
    (grant.e > now() && grant.u > 0).then_some(grant)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Route {
    Batch,
    Upload(Sha256Digest, i64),
    Download(Sha256Digest),
    Verify,
    Locks,
    CreateLock,
    VerifyLocks,
    Unlock(i64),
}

fn route(method: &Method, rest: &str) -> Option<Route> {
    let segments: Vec<&str> = rest.split('/').collect();
    let oid = |s: &str| {
        (s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .then(|| Sha256Digest::from_hex(s))
            .flatten()
    };
    Some(match (method, segments.as_slice()) {
        (&Method::POST, ["objects", "batch"]) => Route::Batch,
        (&Method::POST, ["objects", "verify"]) => Route::Verify,
        (&Method::PUT, ["objects", o, size]) => Route::Upload(
            oid(o)?,
            size.parse::<i64>()
                .ok()
                .filter(|s| *s >= 0 && size.len() <= 19)?,
        ),
        (&Method::GET, ["objects", o]) => Route::Download(oid(o)?),
        (&Method::GET, ["locks"]) => Route::Locks,
        (&Method::POST, ["locks"]) => Route::CreateLock,
        (&Method::POST, ["locks", "verify"]) => Route::VerifyLocks,
        (&Method::POST, ["locks", id, "unlock"]) => Route::Unlock(
            id.parse::<i64>()
                .ok()
                .filter(|i| *i > 0 && id.len() <= 19)?,
        ),
        _ => return None,
    })
}

fn reply(status: Status, body: Value) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, CONTENT_TYPE),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body.to_string(),
    )
        .into_response()
}
fn message(status: Status, text: &str) -> Response {
    reply(status, json!({ "message": text }))
}
fn unauthorized() -> Response {
    let mut response = message(Status::UNAUTHORIZED, "Credentials needed");
    let challenge = HeaderValue::from_static("Basic realm=\"BiGit\"");
    response
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, challenge.clone());
    response.headers_mut().insert("lfs-authenticate", challenge);
    response
}
fn not_found() -> Response {
    message(Status::NOT_FOUND, "Not found")
}
fn failed() -> Response {
    message(Status::INTERNAL_SERVER_ERROR, "The request failed")
}

/// The authorized caller of one LFS request.
struct Caller {
    pool: PgPool,
    user: i64,
    project: i64,
    full_path: String,
    level: i16,
    origin: String,
}

enum Credential {
    Basic(String, SecretString),
    Remote(String),
}

fn credential(headers: &HeaderMap) -> Option<Credential> {
    if headers.get_all(header::AUTHORIZATION).iter().count() != 1 {
        return None;
    }
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    if let Some(token) = value.strip_prefix("RemoteAuth ") {
        return Some(Credential::Remote(token.trim().to_owned()));
    }
    let (login, password) = basic(headers)?;
    Some(Credential::Basic(login, password))
}

async fn authorize(parts: &Parts, path: &str, write: bool) -> Result<Caller, Response> {
    let pool = parts.extensions.get::<PgPool>().ok_or_else(failed)?.clone();
    let credential = credential(&parts.headers).ok_or_else(unauthorized)?;
    let project = db::project_id(&pool, path)
        .await
        .map_err(|_| failed())?
        .unwrap_or_default();
    let user = match credential {
        Credential::Basic(login, password) => {
            let ip = crate::identity::client_ip(parts).to_string();
            crate::refs::basic(&pool, &login, password, &ip, write, project)
                .await
                .map_err(|s| match s {
                    Status::UNAUTHORIZED => unauthorized(),
                    Status::TOO_MANY_REQUESTS => message(s, "Too many attempts"),
                    _ => failed(),
                })?
        }
        Credential::Remote(token) => {
            let key = crate::identity::master().await.map_err(|_| failed())?;
            let grant = redeem(key, project, &token).ok_or_else(unauthorized)?;
            if write && !grant.w {
                // A download token on a readable project: forbidden, not hidden.
                return match db::access(&pool, grant.u, project, false).await {
                    Ok(Some(_)) => Err(message(Status::FORBIDDEN, "Upload not allowed")),
                    Ok(None) => Err(not_found()),
                    Err(_) => Err(failed()),
                };
            }
            grant.u
        }
    };
    // AI job tokens (bigit-bot) clone and push the task's branch only: no LFS.
    if bigit_db::git::ai_bot(&pool, user)
        .await
        .map_err(|_| failed())?
    {
        return Err(message(
            Status::FORBIDDEN,
            "LFS is not available to AI jobs",
        ));
    }
    let found = match db::access(&pool, user, project, write)
        .await
        .map_err(|_| failed())?
    {
        Some(found) => found,
        None if write => {
            return match db::access(&pool, user, project, false).await {
                Ok(Some(_)) => Err(message(Status::FORBIDDEN, "Access forbidden")),
                Ok(None) => Err(not_found()),
                Err(_) => Err(failed()),
            };
        }
        None => return Err(not_found()),
    };
    let enabled = store::project(&pool, found.id)
        .await
        .map_err(|_| failed())?
        .is_some_and(|p| p.enabled);
    if !enabled {
        return Err(message(
            Status::NOT_FOUND,
            "Git LFS is not enabled on this project",
        ));
    }
    let origin = parts
        .extensions
        .get::<Origin>()
        .map(|o| o.0.clone())
        .unwrap_or_else(bigit_mail::origin);
    Ok(Caller {
        pool,
        user,
        project: found.id,
        full_path: found.full_path,
        level: found.level,
        origin,
    })
}

/// Entry point from the transport fallback for every path under `.git/info/lfs/`.
pub(super) async fn serve(request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let Some((path, rest)) = parts
        .uri
        .path()
        .strip_prefix('/')
        .and_then(|p| p.split_once(".git/info/lfs/"))
    else {
        return not_found();
    };
    let (path, rest) = (path.to_owned(), rest.to_owned());
    if !path_ok(&path) {
        return not_found();
    }
    let Some(route) = route(&parts.method, &rest) else {
        return not_found();
    };
    // Ask for credentials before reading any body.
    if credential(&parts.headers).is_none() {
        return unauthorized();
    }
    match route {
        Route::Batch => {
            let Some(input) = json_body::<BatchRequest>(body).await else {
                return message(Status::UNPROCESSABLE_ENTITY, "Invalid batch request");
            };
            let write = match input.operation.as_str() {
                "download" => false,
                "upload" => true,
                _ => return message(Status::UNPROCESSABLE_ENTITY, "Invalid operation"),
            };
            match authorize(&parts, &path, write).await {
                Ok(caller) => batch(caller, input, write).await,
                Err(response) => response,
            }
        }
        Route::Download(oid) => match authorize(&parts, &path, false).await {
            Ok(caller) => download(caller, oid, &parts.headers).await,
            Err(response) => response,
        },
        Route::Upload(oid, size) => match authorize(&parts, &path, true).await {
            Ok(caller) => upload(caller, oid, size, &parts.headers, body).await,
            Err(response) => response,
        },
        Route::Verify => match authorize(&parts, &path, true).await {
            Ok(caller) => verify(caller, body).await,
            Err(response) => response,
        },
        Route::Locks => match authorize(&parts, &path, false).await {
            Ok(caller) => list_locks(caller, &parts.uri).await,
            Err(response) => response,
        },
        Route::CreateLock => match authorize(&parts, &path, true).await {
            Ok(caller) => create_lock(caller, body).await,
            Err(response) => response,
        },
        Route::VerifyLocks => match authorize(&parts, &path, true).await {
            Ok(caller) => verify_locks(caller, body).await,
            Err(response) => response,
        },
        Route::Unlock(id) => match authorize(&parts, &path, true).await {
            Ok(caller) => unlock(caller, id, body).await,
            Err(response) => response,
        },
    }
}

async fn json_body<T: serde::de::DeserializeOwned>(body: Body) -> Option<T> {
    let bytes = to_bytes(body, MAX_JSON).await.ok()?;
    if bytes.is_empty() {
        return serde_json::from_slice(b"{}").ok();
    }
    serde_json::from_slice(&bytes).ok()
}

#[derive(Deserialize)]
struct BatchRequest {
    operation: String,
    #[serde(default)]
    transfers: Option<Vec<String>>,
    #[serde(default)]
    objects: Vec<Pointer>,
    #[serde(default)]
    hash_algo: Option<String>,
}

#[derive(Deserialize)]
struct Pointer {
    oid: String,
    size: i64,
}

impl Caller {
    fn href(&self, tail: &str) -> String {
        format!("{}/{}.git/info/lfs/{tail}", self.origin, self.full_path)
    }
    fn action(&self, tail: &str, token: &str) -> Value {
        json!({
            "href": self.href(tail),
            "header": { "Authorization": format!("RemoteAuth {token}") },
            "expires_in": TOKEN_SECONDS - 60,
        })
    }
}

async fn batch(caller: Caller, input: BatchRequest, write: bool) -> Response {
    if input.hash_algo.as_deref().is_some_and(|h| h != "sha256") {
        return message(Status::CONFLICT, "Unsupported hash algorithm");
    }
    if input
        .transfers
        .as_ref()
        .is_some_and(|t| !t.iter().any(|t| t == "basic"))
    {
        return message(
            Status::UNPROCESSABLE_ENTITY,
            "Only the basic transfer adapter is supported",
        );
    }
    if input.objects.len() > MAX_BATCH_OBJECTS {
        return message(Status::PAYLOAD_TOO_LARGE, "Too many objects in one batch");
    }
    let valid = |p: &Pointer| {
        p.size >= 0
            && p.oid.len() == 64
            && p.oid
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    };
    let oids: Vec<String> = input
        .objects
        .iter()
        .filter(|p| valid(p))
        .map(|p| p.oid.clone())
        .collect();
    let linked: std::collections::HashMap<String, i64> =
        match store::linked(&caller.pool, caller.project, &oids).await {
            Ok(rows) => rows.into_iter().collect(),
            Err(_) => return failed(),
        };
    let (max_object, project_limit) = limits();
    if write {
        let mut seen = std::collections::HashSet::new();
        let incoming: i64 = input
            .objects
            .iter()
            .filter(|p| valid(p) && p.size <= max_object && !linked.contains_key(&p.oid))
            .filter(|p| seen.insert(p.oid.as_str()))
            .map(|p| p.size)
            .sum();
        let used = match store::usage(&caller.pool, caller.project).await {
            Ok(used) => used,
            Err(_) => return failed(),
        };
        if incoming > 0 && used.saturating_add(incoming) > project_limit {
            return message(
                Status::INSUFFICIENT_STORAGE,
                "The project's LFS storage limit would be exceeded",
            );
        }
    }
    let key = match crate::identity::master().await {
        Ok(key) => key,
        Err(_) => return failed(),
    };
    let Some(token) = issue(key, caller.project, caller.user, write) else {
        return failed();
    };
    let objects: Vec<Value> = input
        .objects
        .iter()
        .map(|p| {
            let error = |code: u16, text: &str| {
                json!({ "oid": p.oid, "size": p.size,
                    "error": { "code": code, "message": text } })
            };
            if !valid(p) {
                return error(422, "Invalid object");
            }
            match (write, linked.get(&p.oid)) {
                (false, None) => error(404, "Object does not exist"),
                (false, Some(size)) => json!({
                    "oid": p.oid, "size": size, "authenticated": true,
                    "actions": { "download": caller.action(&format!("objects/{}", p.oid), &token) }
                }),
                // Already linked with this size: nothing to transfer.
                (true, Some(size)) if *size == p.size => {
                    json!({ "oid": p.oid, "size": p.size, "authenticated": true })
                }
                (true, Some(_)) => error(422, "Object size does not match the stored object"),
                (true, None) if p.size > max_object => {
                    error(422, "Object exceeds the maximum allowed size")
                }
                (true, None) => json!({
                    "oid": p.oid, "size": p.size, "authenticated": true,
                    "actions": {
                        "upload": caller.action(&format!("objects/{}/{}", p.oid, p.size), &token),
                        "verify": caller.action("objects/verify", &token),
                    }
                }),
            }
        })
        .collect();
    reply(
        Status::OK,
        json!({ "transfer": "basic", "objects": objects, "hash_algo": "sha256" }),
    )
}

fn byte_range(headers: &HeaderMap, size: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(raw) = headers.get(header::RANGE) else {
        return Ok(None);
    };
    let spec = raw
        .to_str()
        .map_err(|_| ())?
        .strip_prefix("bytes=")
        .ok_or(())?;
    if spec.contains(',') {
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

async fn download(caller: Caller, oid: Sha256Digest, headers: &HeaderMap) -> Response {
    match store::linked(&caller.pool, caller.project, &[oid.to_hex()]).await {
        Ok(rows) if !rows.is_empty() => {}
        Ok(_) => return message(Status::NOT_FOUND, "Object does not exist"),
        Err(_) => return failed(),
    }
    let Ok(storage) = crate::uploads::storage().await else {
        return failed();
    };
    let object = match storage.open(&StorageKey::lfs_object(&oid)).await {
        Ok(Some(object)) => object,
        Ok(None) => {
            tracing::error!(
                project = caller.project,
                "linked LFS object missing from storage"
            );
            return message(Status::NOT_FOUND, "Object does not exist");
        }
        Err(_) => return failed(),
    };
    let size = object.size;
    let mut file = object.reader;
    let range = match byte_range(headers, size) {
        Ok(range) => range,
        Err(()) => {
            return (
                Status::RANGE_NOT_SATISFIABLE,
                [(header::CONTENT_RANGE, format!("bytes */{size}"))],
            )
                .into_response();
        }
    };
    let (status, start, length) = match range {
        Some((start, end)) => (Status::PARTIAL_CONTENT, start, end - start + 1),
        None => (Status::OK, 0, size),
    };
    if start > 0 && file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return failed();
    }
    let mut response = Response::new(Body::from_stream(ReaderStream::new(file.take(length))));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if status == Status::PARTIAL_CONTENT
        && let Ok(value) =
            HeaderValue::from_str(&format!("bytes {start}-{}/{size}", start + length - 1))
    {
        headers.insert(header::CONTENT_RANGE, value);
    }
    response
}

async fn upload(
    caller: Caller,
    oid: Sha256Digest,
    size: i64,
    headers: &HeaderMap,
    body: Body,
) -> Response {
    let (max_object, project_limit) = limits();
    if size > max_object {
        return message(
            Status::PAYLOAD_TOO_LARGE,
            "Object exceeds the maximum allowed size",
        );
    }
    if headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.parse::<i64>().ok() != Some(size))
    {
        return message(
            Status::BAD_REQUEST,
            "Content-Length does not match the object size",
        );
    }
    let hex = oid.to_hex();
    match store::linked(&caller.pool, caller.project, std::slice::from_ref(&hex)).await {
        Ok(rows) if rows.iter().any(|(_, s)| *s == size) => return reply(Status::OK, json!({})),
        Ok(rows) if !rows.is_empty() => {
            return message(
                Status::UNPROCESSABLE_ENTITY,
                "Object size does not match the stored object",
            );
        }
        Ok(_) => {}
        Err(_) => return failed(),
    }
    match store::usage(&caller.pool, caller.project).await {
        Ok(used) if used.saturating_add(size) > project_limit => {
            return message(
                Status::INSUFFICIENT_STORAGE,
                "The project's LFS storage limit would be exceeded",
            );
        }
        Ok(_) => {}
        Err(_) => return failed(),
    }
    let Ok(_slot) = UPLOADS.try_acquire() else {
        return message(Status::SERVICE_UNAVAILABLE, "Too many uploads in progress");
    };
    let Ok(storage) = crate::uploads::storage().await else {
        return failed();
    };
    let reader = StreamReader::new(body.into_data_stream().map_err(io::Error::other));
    let options = PutOptions {
        max_bytes: size as u64,
        expected_sha256: Some(oid),
    };
    // A generous deadline for the whole body; the slot count bounds slow clients.
    let stored = tokio::time::timeout(
        Duration::from_secs(6 * 3600),
        storage.put_content_addressed(reader, options, StorageKey::lfs_object),
    )
    .await;
    match stored {
        Ok(Ok((_, object))) if object.size == size as u64 => {}
        Ok(Ok(_)) | Ok(Err(StorageError::TooLarge { .. })) => {
            return message(
                Status::BAD_REQUEST,
                "The uploaded size does not match the object size",
            );
        }
        Ok(Err(StorageError::DigestMismatch)) => {
            return message(
                Status::UNPROCESSABLE_ENTITY,
                "The uploaded content does not match the object id",
            );
        }
        Ok(Err(StorageError::Io(_))) => {
            return message(Status::BAD_REQUEST, "The upload was interrupted");
        }
        Ok(Err(_)) => return failed(),
        Err(_) => return message(Status::REQUEST_TIMEOUT, "The upload timed out"),
    }
    match store::link(&caller.pool, caller.project, &hex, size).await {
        Ok(store::Link::Linked) => reply(Status::OK, json!({})),
        Ok(store::Link::SizeConflict) => message(
            Status::UNPROCESSABLE_ENTITY,
            "Object size does not match the stored object",
        ),
        Err(_) => failed(),
    }
}

async fn verify(caller: Caller, body: Body) -> Response {
    let Some(pointer) = json_body::<Pointer>(body).await else {
        return message(Status::UNPROCESSABLE_ENTITY, "Invalid object");
    };
    if pointer.oid.len() != 64
        || !pointer
            .oid
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return message(Status::UNPROCESSABLE_ENTITY, "Invalid object");
    }
    match store::linked(&caller.pool, caller.project, &[pointer.oid]).await {
        Ok(rows) if rows.iter().any(|(_, s)| *s == pointer.size) => reply(Status::OK, json!({})),
        Ok(_) => message(Status::NOT_FOUND, "Object does not exist"),
        Err(_) => failed(),
    }
}

fn lock_json(lock: &store::Lock) -> Value {
    json!({
        "id": lock.id.to_string(),
        "path": lock.path,
        "locked_at": lock.created_at,
        "owner": { "name": lock.name },
    })
}

fn query<'a>(uri: &'a Uri, name: &str) -> Option<std::borrow::Cow<'a, str>> {
    uri.query()?.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (k == name).then(|| percent_decode(v))
    })
}

fn percent_decode(raw: &str) -> std::borrow::Cow<'_, str> {
    if !raw.contains(['%', '+']) {
        return raw.into();
    }
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match (
            bytes[i],
            bytes.get(i + 1).copied().and_then(hex),
            bytes.get(i + 2).copied().and_then(hex),
        ) {
            (b'%', Some(high), Some(low)) => {
                out.push(high << 4 | low);
                i += 3;
            }
            (b'+', _, _) => {
                out.push(b' ');
                i += 1;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned().into()
}

fn page(cursor: Option<&str>, limit: Option<&str>) -> Option<(i64, i64)> {
    let after = match cursor.filter(|c| !c.is_empty()) {
        Some(c) => c.parse::<i64>().ok().filter(|c| *c > 0)?,
        None => 0,
    };
    let limit = match limit.filter(|l| !l.is_empty()) {
        Some(l) => l.parse::<i64>().ok().filter(|l| (1..=100).contains(l))?,
        None => 100,
    };
    Some((after, limit))
}

fn lock_path_ok(path: &str) -> bool {
    !path.is_empty() && path.len() <= MAX_LOCK_PATH && !path.chars().any(char::is_control)
}

async fn list_locks(caller: Caller, uri: &Uri) -> Response {
    let path = query(uri, "path");
    let id = match query(uri, "id") {
        Some(id) => match id.parse::<i64>() {
            Ok(id) if id > 0 => Some(id),
            _ => return reply(Status::OK, json!({ "locks": [] })),
        },
        None => None,
    };
    let Some((after, limit)) = page(
        query(uri, "cursor").as_deref(),
        query(uri, "limit").as_deref(),
    ) else {
        return message(Status::BAD_REQUEST, "Invalid cursor or limit");
    };
    if path.as_deref().is_some_and(|p| !lock_path_ok(p)) {
        return message(Status::BAD_REQUEST, "Invalid path");
    }
    match store::locks(
        &caller.pool,
        caller.project,
        path.as_deref(),
        id,
        after,
        limit + 1,
    )
    .await
    {
        Ok(mut rows) => {
            let next = (rows.len() as i64 > limit).then(|| {
                rows.truncate(limit as usize);
                rows.last().map(|l| l.id.to_string())
            });
            let mut body = json!({ "locks": rows.iter().map(lock_json).collect::<Vec<_>>() });
            if let Some(Some(next)) = next {
                body["next_cursor"] = next.into();
            }
            reply(Status::OK, body)
        }
        Err(_) => failed(),
    }
}

#[derive(Deserialize)]
struct NewLock {
    path: String,
}

async fn create_lock(caller: Caller, body: Body) -> Response {
    let Some(input) = json_body::<NewLock>(body).await else {
        return message(Status::BAD_REQUEST, "Invalid lock request");
    };
    if !lock_path_ok(&input.path) {
        return message(Status::BAD_REQUEST, "Invalid path");
    }
    match store::create_lock(&caller.pool, caller.project, &input.path, caller.user).await {
        Ok(Ok(lock)) => reply(Status::CREATED, json!({ "lock": lock_json(&lock) })),
        Ok(Err(existing)) => reply(
            Status::CONFLICT,
            json!({ "lock": lock_json(&existing), "message": "already created lock" }),
        ),
        Err(_) => failed(),
    }
}

#[derive(Deserialize, Default)]
struct VerifyLocks {
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

async fn verify_locks(caller: Caller, body: Body) -> Response {
    let Some(input) = json_body::<VerifyLocks>(body).await else {
        return message(Status::BAD_REQUEST, "Invalid request");
    };
    let limit = input.limit.map(|l| l.to_string());
    let Some((after, limit)) = page(input.cursor.as_deref(), limit.as_deref()) else {
        return message(Status::BAD_REQUEST, "Invalid cursor or limit");
    };
    match store::locks(&caller.pool, caller.project, None, None, after, limit + 1).await {
        Ok(mut rows) => {
            let more = rows.len() as i64 > limit;
            rows.truncate(limit as usize);
            let (ours, theirs): (Vec<_>, Vec<_>) =
                rows.iter().partition(|l| l.user_id == caller.user);
            let mut body = json!({
                "ours": ours.into_iter().map(lock_json).collect::<Vec<_>>(),
                "theirs": theirs.into_iter().map(lock_json).collect::<Vec<_>>(),
            });
            if more && let Some(last) = rows.last() {
                body["next_cursor"] = last.id.to_string().into();
            }
            reply(Status::OK, body)
        }
        Err(_) => failed(),
    }
}

#[derive(Deserialize, Default)]
struct Unlock {
    #[serde(default)]
    force: bool,
}

async fn unlock(caller: Caller, id: i64, body: Body) -> Response {
    let Some(input) = json_body::<Unlock>(body).await else {
        return message(Status::BAD_REQUEST, "Invalid request");
    };
    let lock = match store::lock(&caller.pool, caller.project, id).await {
        Ok(Some(lock)) => lock,
        Ok(None) => return message(Status::NOT_FOUND, "Lock not found"),
        Err(_) => return failed(),
    };
    let owner = if lock.user_id == caller.user {
        Some(caller.user)
    } else if !input.force {
        return message(
            Status::FORBIDDEN,
            "The lock belongs to another user; Maintainers can force the unlock",
        );
    } else if caller.level < 40 {
        return message(Status::FORBIDDEN, "Only Maintainers can force an unlock");
    } else {
        None
    };
    match store::delete_lock(&caller.pool, caller.project, id, owner).await {
        Ok(true) => {
            if owner.is_none() {
                tracing::info!(
                    project = caller.project,
                    lock = id,
                    actor = caller.user,
                    "LFS lock force-unlocked"
                );
            }
            reply(Status::OK, json!({ "lock": lock_json(&lock) }))
        }
        Ok(false) => message(Status::NOT_FOUND, "Lock not found"),
        Err(_) => failed(),
    }
}

/// `git-lfs-authenticate <path> <download|upload>` over SSH: a `RemoteAuth` header and
/// the LFS endpoint, for a key whose user can read (download) or write (upload) the
/// project. `None` refuses the command.
pub(super) fn parse_authenticate(command: &[u8]) -> Option<(&str, bool)> {
    let text = std::str::from_utf8(command).ok()?;
    let mut parts = text.strip_prefix("git-lfs-authenticate ")?.split(' ');
    let (path, operation) = (parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let path = path
        .strip_prefix('\'')
        .and_then(|p| p.strip_suffix('\''))
        .unwrap_or(path);
    let path = path.strip_prefix('/').unwrap_or(path);
    let path = path.strip_suffix(".git").unwrap_or(path);
    let write = match operation {
        "download" => false,
        "upload" => true,
        _ => return None,
    };
    path_ok(path).then_some((path, write))
}

pub(super) async fn authenticate(
    pool: &PgPool,
    user: i64,
    path: &str,
    write: bool,
) -> Option<Vec<u8>> {
    let project = db::project(pool, user, path, write).await.ok()??;
    if !store::project(pool, project.id).await.ok()??.enabled {
        return None;
    }
    let key = crate::identity::master().await.ok()?;
    let token = issue(key, project.id, user, write)?;
    let body = json!({
        "href": format!("{}/{}.git/info/lfs", bigit_mail::origin(), project.full_path),
        "header": { "Authorization": format!("RemoteAuth {token}") },
        "expires_in": TOKEN_SECONDS - 60,
    });
    let mut out = body.to_string().into_bytes();
    out.push(b'\n');
    Some(out)
}

/// `GET/PUT /api/v1/projects/{id}/lfs`: the LFS setting and usage (Reporter+ to read,
/// Maintainer to change; audited).
pub(crate) fn register(app: axum::Router) -> axum::Router {
    let app = bigit_server::remotes::lfs_settings(app, settings);
    bigit_server::remotes::update_lfs_settings(app, update_settings)
}

async fn settings_view(
    pool: &PgPool,
    project: i64,
) -> Result<axum::Json<bigit_server::remotes::LfsSettings>, Status> {
    let row = store::project(pool, project)
        .await
        .map_err(|_| Status::INTERNAL_SERVER_ERROR)?
        .ok_or(Status::NOT_FOUND)?;
    let (max_object, limit) = limits();
    Ok(axum::Json(bigit_server::remotes::LfsSettings {
        lfs_enabled: row.enabled,
        objects_count: row.objects,
        storage_size: row.size,
        max_object_size: max_object,
        storage_limit: limit,
    }))
}

async fn settings(
    a: crate::namespaces::Authorized,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<axum::Json<bigit_server::remotes::LfsSettings>, Status> {
    let project = a.repository(&id, 20).await?;
    settings_view(&a.pool, project.id).await
}

async fn update_settings(
    a: crate::namespaces::Authorized,
    axum::extract::Path(id): axum::extract::Path<String>,
    axum::Json(input): axum::Json<bigit_server::remotes::UpdateLfsSettings>,
) -> Result<axum::Json<bigit_server::remotes::LfsSettings>, Status> {
    let project = a.repository(&id, 40).await?;
    if !store::set_enabled(&a.pool, a.viewer, project.id, input.lfs_enabled)
        .await
        .map_err(|_| Status::INTERNAL_SERVER_ERROR)?
    {
        return Err(Status::CONFLICT);
    }
    settings_view(&a.pool, project.id).await
}
