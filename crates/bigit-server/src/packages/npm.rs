//! The npm registry protocol (docs/REGISTRY.md §2 "npm").
//!
//! Two registries serve the same packages:
//! * instance level, `/api/v1/packages/npm/`: `@scope/name` resolves to the top-level
//!   namespace whose path is the scope, and to the project of that namespace holding the
//!   package (names are unique per top-level namespace);
//! * project level, `/api/v1/projects/:id/packages/npm/`.
//!
//! Supported: packuments (full, and abbreviated for `application/vnd.npm.install-v1+json`),
//! tarballs, publish, dist-tags, `npm deprecate` and `npm unpublish` (Maintainer+),
//! `npm whoami` and `npm ping`. Errors are npm's `{"error": "..."}`.
use super::{Fail, NativeBody, Record, Settings, Staged, auth::Principal};
use axum::{
    Json, Router,
    body::{Body, BodyDataStream},
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode as Status, header, request::Parts},
    response::{IntoResponse, Response},
    routing::any,
};
use bigit_db::{
    PgPool,
    packages::{self as db, Target, api as apidb},
};
use bigit_registry::packages::{
    PackageType,
    archive::Layout,
    names::{NpmName, decode_segment, npm_tag},
    npm::{self as proto, NpmError, Publish, SplitLimits, Splitter, VersionEntry},
    policy::Need,
};
use futures_util::Stream;
use serde_json::{Value, json};
use sha1::Digest as _;
use std::{
    collections::BTreeMap,
    io,
    pin::Pin,
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, ReadBuf};

pub(crate) fn register(app: Router) -> Router {
    app.route("/api/v1/packages/npm/{*rest}", any(instance))
        .route("/api/v1/projects/{id}/packages/npm/{*rest}", any(project))
}

/// Metadata of a publish document (without the tarball).
const MAX_METADATA: usize = 16 * 1024 * 1024;
const ABBREVIATED: &str = "application/vnd.npm.install-v1+json";

fn respond(status: Status, body: Value) -> Response {
    let mut r = (status, Json(body)).into_response();
    r.extensions_mut().insert(NativeBody);
    r
}

fn refuse(fail: Fail) -> Response {
    let mut r = respond(fail.status(), json!({"error": fail.message()}));
    if fail == Fail::Unauthorized {
        r.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Bearer realm=\"BiGit\""),
        );
    }
    r
}

/// What a request path names.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Route {
    Package {
        name: NpmName,
        rev: bool,
    },
    Tarball {
        name: NpmName,
        file: String,
        rev: bool,
    },
    Tags {
        name: NpmName,
        tag: Option<String>,
    },
    Whoami,
    Ping,
}

/// Split the package name off the raw (still percent-encoded) path segments: npm sends
/// `@scope%2fname`; tarball URLs and some clients use `@scope/name`.
fn take_name<'a>(segments: &'a [&'a str]) -> Option<(NpmName, &'a [&'a str])> {
    let first = decode_segment(segments.first()?)?;
    if first.contains('/') {
        return Some((NpmName::parse(&first)?, &segments[1..]));
    }
    let second = decode_segment(segments.get(1)?)?;
    if second.contains('/') {
        return None;
    }
    Some((
        NpmName::parse(&format!("{first}/{second}"))?,
        &segments[2..],
    ))
}

fn route(rest: &str) -> Option<Route> {
    let segments: Vec<&str> = rest.split('/').collect();
    match segments.as_slice() {
        ["-", "whoami"] => return Some(Route::Whoami),
        ["-", "ping"] => return Some(Route::Ping),
        ["-", "package", tail @ ..] => {
            let (name, tail) = take_name(tail)?;
            return match tail {
                ["dist-tags"] => Some(Route::Tags { name, tag: None }),
                ["dist-tags", tag] => {
                    let tag = decode_segment(tag)?;
                    npm_tag(&tag).then_some(Route::Tags {
                        name,
                        tag: Some(tag),
                    })
                }
                _ => None,
            };
        }
        _ => {}
    }
    let (name, tail) = take_name(&segments)?;
    match tail {
        [] => Some(Route::Package { name, rev: false }),
        ["-rev", rev] if !rev.is_empty() => Some(Route::Package { name, rev: true }),
        ["-", file] => Some(Route::Tarball {
            name,
            file: decode_segment(file)?,
            rev: false,
        }),
        ["-", file, "-rev", rev] if !rev.is_empty() => Some(Route::Tarball {
            name,
            file: decode_segment(file)?,
            rev: true,
        }),
        _ => None,
    }
}

/// Which registry a request came through.
#[derive(Debug, Clone)]
enum Registry {
    Instance,
    Project(String),
}

async fn instance(request: Request) -> Response {
    let rest = request
        .uri()
        .path()
        .strip_prefix("/api/v1/packages/npm/")
        .unwrap_or_default()
        .to_owned();
    handle(Registry::Instance, rest, request).await
}

async fn project(request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let Some(tail) = path.strip_prefix("/api/v1/projects/") else {
        return refuse(Fail::NotFound);
    };
    let Some((id, rest)) = tail.split_once("/packages/npm/") else {
        return refuse(Fail::NotFound);
    };
    let Some(id) = decode_segment(id) else {
        return refuse(Fail::NotFound);
    };
    handle(Registry::Project(id), rest.to_owned(), request).await
}

/// Request facts every operation needs.
struct Ctx {
    pool: PgPool,
    settings: Settings,
    principal: Principal,
    registry: Registry,
    ip: String,
}

async fn handle(registry: Registry, rest: String, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    match dispatch(registry, &rest, parts, body).await {
        Ok(r) => r,
        Err(f) => refuse(f),
    }
}

async fn dispatch(
    registry: Registry,
    rest: &str,
    parts: Parts,
    body: Body,
) -> Result<Response, Fail> {
    let route = route(rest).ok_or(Fail::NotFound)?;
    if route == Route::Ping {
        return Ok(respond(Status::OK, json!({})));
    }
    let pool = parts
        .extensions
        .get::<PgPool>()
        .cloned()
        .ok_or(Fail::Internal)?;
    let ip = super::client_ip(&parts);
    let principal = super::auth::authenticate(&pool, &parts.headers, &ip).await?;
    let ctx = Ctx {
        settings: Settings::of(&parts),
        pool,
        principal,
        registry,
        ip,
    };
    let method = parts.method.clone();
    match (route, method) {
        (Route::Whoami, Method::GET) => Ok(respond(
            Status::OK,
            json!({"username": ctx.principal.username}),
        )),
        (Route::Package { name, rev: false }, Method::GET | Method::HEAD) => {
            packument(&ctx, &name, &parts.headers).await
        }
        (Route::Package { name, rev }, Method::PUT) => {
            publish(&ctx, &name, rev, &parts, body).await
        }
        (Route::Package { name, rev: true }, Method::DELETE) => unpublish_all(&ctx, &name).await,
        (
            Route::Tarball {
                name,
                file,
                rev: false,
            },
            Method::GET | Method::HEAD,
        ) => tarball(&ctx, &name, &file, &parts.headers).await,
        (
            Route::Tarball {
                name,
                file,
                rev: true,
            },
            Method::DELETE,
        ) => delete_tarball(&ctx, &name, &file).await,
        (Route::Tags { name, tag: None }, Method::GET) => tags(&ctx, &name).await,
        (
            Route::Tags {
                name,
                tag: Some(tag),
            },
            Method::PUT,
        ) => {
            let bytes = axum::body::to_bytes(body, 1024)
                .await
                .map_err(|_| Fail::Bad("invalid dist-tag body".into()))?;
            let version = proto::tag_body(&bytes).ok_or_else(|| {
                Fail::Bad("the body must be a JSON string naming a version".into())
            })?;
            set_tag(&ctx, &name, &tag, &version).await
        }
        (
            Route::Tags {
                name,
                tag: Some(tag),
            },
            Method::DELETE,
        ) => delete_tag(&ctx, &name, &tag).await,
        _ => Err(Fail::Bad("unsupported method".into())),
    }
}

// ---------------------------------------------------------------------------------------
// Resolution.

/// Where a package is.
enum Found {
    /// The project holding the package (or the project of a project registry), checked.
    Project(Target),
    /// No project of the namespace holds the name yet (instance registry).
    Unclaimed(db::Namespace),
    /// A project the caller cannot see holds the name (instance registry, publishing).
    /// Answered exactly like [`Found::Unclaimed`] up to the point of writing, so the
    /// answers do not reveal private package names (REG-7).
    Hidden(db::Namespace),
}

/// The project holding the package, checked for `need`.
async fn locate(ctx: &Ctx, name: &NpmName, need: Need) -> Result<Target, Fail> {
    match resolve(ctx, name, need, false).await? {
        Found::Project(t) => Ok(t),
        Found::Unclaimed(_) | Found::Hidden(_) => Err(Fail::NotFound),
    }
}

/// Resolve the package's project; `publishing` also checks a project registry's scope.
async fn resolve(ctx: &Ctx, name: &NpmName, need: Need, publishing: bool) -> Result<Found, Fail> {
    if !ctx.principal.scoped(need) {
        return Err(Fail::Forbidden(
            "the token lacks the package scope this needs".into(),
        ));
    }
    let target = match &ctx.registry {
        Registry::Project(id) => {
            let target = match id.parse::<i64>() {
                Ok(n) if n > 0 => ctx.principal.target(&ctx.pool, n).await?,
                Ok(_) => None,
                Err(_) => ctx.principal.target_by_path(&ctx.pool, id).await?,
            }
            .ok_or(Fail::NotFound)?;
            super::allow(ctx.principal.decide(&target, need))?;
            if publishing && !target.root_path.eq_ignore_ascii_case(name.scope()) {
                return Err(Fail::Bad(format!(
                    "packages of this project must be named @{}/<name>",
                    target.root_path
                )));
            }
            return Ok(Found::Project(target));
        }
        Registry::Instance => {
            let ns = db::namespace(&ctx.pool, name.scope(), ctx.principal.user, true)
                .await
                .map_err(|_| Fail::Internal)?
                .ok_or(Fail::NotFound)?;
            if !ctx.principal.sees(&ctx.pool, &ns).await? {
                return Err(Fail::NotFound);
            }
            match db::holder(&ctx.pool, ns.id, "npm", &name.full())
                .await
                .map_err(|_| Fail::Internal)?
            {
                Some(project) => match ctx.principal.target(&ctx.pool, project).await? {
                    Some(t) if !(publishing && hidden(ctx, &t)) => t,
                    _ if publishing => return Ok(Found::Hidden(ns)),
                    _ => return Err(Fail::NotFound),
                },
                None => return Ok(Found::Unclaimed(ns)),
            }
        }
    };
    super::allow(ctx.principal.decide(&target, need))?;
    Ok(Found::Project(target))
}

/// Whether the caller cannot see `target` at all.
fn hidden(ctx: &Ctx, target: &Target) -> bool {
    matches!(
        ctx.principal.decide(target, Need::Read),
        bigit_registry::packages::policy::Decision::Hidden
    )
}

/// The URL prefix of the registry the client uses (tarball URLs stay under it so the
/// client sends its token there too).
fn prefix(ctx: &Ctx, target: &Target) -> String {
    match ctx.registry {
        Registry::Instance => format!("{}/api/v1/packages/npm/", ctx.settings.origin),
        Registry::Project(_) => format!(
            "{}/api/v1/projects/{}/packages/npm/",
            ctx.settings.origin, target.id
        ),
    }
}

// ---------------------------------------------------------------------------------------
// Reads.

fn integrity_of(sha512_hex: Option<&str>) -> Option<String> {
    super::unhex(sha512_hex?).map(|b| proto::integrity(&b))
}

async fn entries(
    ctx: &Ctx,
    target: &Target,
    name: &NpmName,
) -> Result<(Vec<db::NpmVersion>, Vec<VersionEntry>), Fail> {
    let rows = db::npm_versions(&ctx.pool, target.id, &name.full())
        .await
        .map_err(|_| Fail::Internal)?;
    let base = prefix(ctx, target);
    let entries = rows
        .iter()
        .filter_map(|r| {
            let file = r.file_name.as_deref()?;
            let mut manifest = r.metadata.clone();
            let deprecated = manifest
                .as_object_mut()
                .and_then(|m| m.remove("deprecated"))
                .and_then(|d| d.as_str().map(str::to_owned));
            Some(VersionEntry {
                version: r.version.clone(),
                manifest,
                deprecated,
                tarball: format!("{base}{}/-/{file}", name.full()),
                shasum: r.sha1.clone(),
                integrity: integrity_of(r.sha512.as_deref()),
                created: r.created_at.clone(),
            })
        })
        .collect();
    Ok((rows, entries))
}

async fn tag_map(
    ctx: &Ctx,
    target: &Target,
    name: &NpmName,
) -> Result<BTreeMap<String, String>, Fail> {
    Ok(db::npm_tags(&ctx.pool, target.id, &name.full())
        .await
        .map_err(|_| Fail::Internal)?
        .into_iter()
        .collect())
}

async fn packument(ctx: &Ctx, name: &NpmName, headers: &HeaderMap) -> Result<Response, Fail> {
    let target = locate(ctx, name, Need::Read).await?;
    let (rows, entries) = entries(ctx, &target, name).await?;
    if entries.is_empty() {
        return Err(Fail::NotFound);
    }
    let tags = tag_map(ctx, &target, name).await?;
    let modified = rows
        .iter()
        .map(|r| r.updated_at.as_str())
        .max()
        .unwrap_or_default()
        .to_owned();
    let abbreviated = headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| v.contains(ABBREVIATED));
    let (body, content_type) = if abbreviated {
        (
            proto::abbreviated(&name.full(), &entries, &tags, &modified),
            ABBREVIATED,
        )
    } else {
        let latest = tags
            .get("latest")
            .cloned()
            .or_else(|| proto::default_latest(&entries));
        let readme = match rows.iter().find(|r| Some(&r.version) == latest.as_ref()) {
            Some(r) => db::readme(&ctx.pool, r.id)
                .await
                .map_err(|_| Fail::Internal)?,
            None => None,
        };
        let rev = format!(
            "{}-{}",
            rows.len(),
            &super::etag(modified.as_bytes())[1..17]
        );
        (
            proto::packument(
                &name.full(),
                &entries,
                &tags,
                &modified,
                readme.as_deref(),
                &rev,
            ),
            "application/json",
        )
    };
    let bytes = serde_json::to_vec(&body).map_err(|_| Fail::Internal)?;
    let etag = super::etag(&bytes);
    let mut response = if super::not_modified(headers, &etag) {
        Status::NOT_MODIFIED.into_response()
    } else {
        let mut r = Body::from(bytes).into_response();
        r.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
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
        header::VARY,
        HeaderValue::from_static("Accept, Authorization"),
    );
    Ok(response)
}

async fn tarball(
    ctx: &Ctx,
    name: &NpmName,
    file: &str,
    headers: &HeaderMap,
) -> Result<Response, Fail> {
    let target = locate(ctx, name, Need::Read).await?;
    let stored = db::npm_tarball(&ctx.pool, target.id, &name.full(), file)
        .await
        .map_err(|_| Fail::Internal)?
        .ok_or(Fail::NotFound)?;
    Ok(super::serve(
        headers,
        PackageType::Npm,
        target.id,
        &stored.file_name,
        stored.size,
        &stored.sha256,
        "application/octet-stream",
    )
    .await?)
}

async fn tags(ctx: &Ctx, name: &NpmName) -> Result<Response, Fail> {
    let target = locate(ctx, name, Need::Read).await?;
    let (_, entries) = entries(ctx, &target, name).await?;
    if entries.is_empty() {
        return Err(Fail::NotFound);
    }
    let mut tags = tag_map(ctx, &target, name).await?;
    if !tags.contains_key("latest")
        && let Some(latest) = proto::default_latest(&entries)
    {
        tags.insert("latest".into(), latest);
    }
    Ok(respond(Status::OK, json!(tags)))
}

// ---------------------------------------------------------------------------------------
// Writes.

async fn set_tag(ctx: &Ctx, name: &NpmName, tag: &str, version: &str) -> Result<Response, Fail> {
    let target = locate(ctx, name, Need::Write).await?;
    let (id, _) = db::package_id(&ctx.pool, target.id, "npm", &name.full(), version)
        .await
        .map_err(|_| Fail::Internal)?
        .ok_or_else(|| Fail::Bad(format!("version {version} does not exist")))?;
    let mut conn = ctx.pool.acquire().await.map_err(|_| Fail::Internal)?;
    db::set_tag(&mut conn, target.id, &name.full(), tag, id)
        .await
        .map_err(|_| Fail::Internal)?;
    Ok(respond(Status::OK, json!({"ok": true})))
}

async fn delete_tag(ctx: &Ctx, name: &NpmName, tag: &str) -> Result<Response, Fail> {
    if tag == "latest" {
        return Err(Fail::Bad("the latest tag cannot be removed".into()));
    }
    let target = locate(ctx, name, Need::Write).await?;
    if !apidb::delete_tag(&ctx.pool, target.id, &name.full(), tag)
        .await
        .map_err(|_| Fail::Internal)?
    {
        return Err(Fail::NotFound);
    }
    Ok(respond(Status::OK, json!({"ok": true})))
}

async fn unpublish_all(ctx: &Ctx, name: &NpmName) -> Result<Response, Fail> {
    let target = locate(ctx, name, Need::Delete).await?;
    let ids = apidb::ids_of(&ctx.pool, target.id, "npm", &name.full(), None)
        .await
        .map_err(|_| Fail::Internal)?;
    if ids.is_empty() {
        return Err(Fail::NotFound);
    }
    apidb::delete(
        &ctx.pool,
        target.id,
        &ids,
        ctx.principal.user,
        &ctx.ip,
        "package.unpublish",
    )
    .await
    .map_err(|_| Fail::Internal)?;
    Ok(respond(Status::OK, json!({"ok": true})))
}

/// The tarball delete of a single-version unpublish: the version is already gone (the
/// packument PUT removed it); delete it if it is still there.
async fn delete_tarball(ctx: &Ctx, name: &NpmName, file: &str) -> Result<Response, Fail> {
    let target = locate(ctx, name, Need::Delete).await?;
    if let Some(stored) = db::npm_tarball(&ctx.pool, target.id, &name.full(), file)
        .await
        .map_err(|_| Fail::Internal)?
    {
        apidb::delete(
            &ctx.pool,
            target.id,
            &[stored.package_id],
            ctx.principal.user,
            &ctx.ip,
            "package.unpublish",
        )
        .await
        .map_err(|_| Fail::Internal)?;
    }
    Ok(respond(Status::OK, json!({"ok": true})))
}

/// The publish body as a stream of decoded tarball bytes (see `proto::Splitter`), hashing
/// what passes through with SHA-1 and SHA-512 (storage adds SHA-256).
struct Tarball {
    stream: BodyDataStream,
    splitter: Splitter,
    out: Vec<u8>,
    pos: usize,
    sha1: sha1::Sha1,
    sha512: sha2::Sha512,
    read: u64,
    max_body: u64,
    ended: bool,
    refused: Option<Fail>,
}

impl Tarball {
    fn feed(&mut self, chunk: &[u8]) -> Result<(), Fail> {
        self.read += chunk.len() as u64;
        if self.read > self.max_body {
            return Err(Fail::TooLarge("the publish body is too large".into()));
        }
        let start = self.out.len();
        self.splitter.push(chunk, &mut self.out).map_err(refusal)?;
        self.sha1.update(&self.out[start..]);
        self.sha512.update(&self.out[start..]);
        Ok(())
    }

    /// Read the rest of the body after the attachment (metadata only).
    async fn drain(&mut self) -> Result<(), Fail> {
        use futures_util::StreamExt;
        while !self.ended {
            match self.stream.next().await {
                Some(Ok(chunk)) => {
                    self.feed(&chunk)?;
                    self.out.clear();
                }
                Some(Err(_)) => return Err(Fail::Bad("the request body was interrupted".into())),
                None => self.ended = true,
            }
        }
        Ok(())
    }
}

fn refusal(e: NpmError) -> Fail {
    match e {
        NpmError::MetadataTooLarge | NpmError::TarballTooLarge(_) => Fail::TooLarge(e.to_string()),
        e => Fail::Bad(e.to_string()),
    }
}

impl AsyncRead for Tarball {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        loop {
            if this.pos < this.out.len() {
                let n = (this.out.len() - this.pos).min(buf.remaining());
                buf.put_slice(&this.out[this.pos..this.pos + n]);
                this.pos += n;
                return Poll::Ready(Ok(()));
            }
            this.out.clear();
            this.pos = 0;
            if this.ended || this.splitter.attachment_done() {
                return Poll::Ready(Ok(()));
            }
            match Pin::new(&mut this.stream).poll_next(cx) {
                Poll::Ready(Some(Ok(chunk))) => {
                    if let Err(f) = this.feed(&chunk) {
                        this.refused = Some(f);
                        return Poll::Ready(Err(io::Error::other("publish body refused")));
                    }
                }
                Poll::Ready(Some(Err(_))) => {
                    this.refused = Some(Fail::Bad("the request body was interrupted".into()));
                    return Poll::Ready(Err(io::Error::other("body interrupted")));
                }
                Poll::Ready(None) => this.ended = true,
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

fn length(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
}

async fn publish(
    ctx: &Ctx,
    name: &NpmName,
    rev: bool,
    parts: &Parts,
    body: Body,
) -> Result<Response, Fail> {
    // A new name of the instance registry gets its project once the body proved to be a
    // new version (deprecate and unpublish never create one).
    let found = resolve(ctx, name, Need::Write, true).await?;
    // base64 makes the body 4/3 of the tarball, plus the document.
    let max_body = ctx.settings.npm_bytes / 3 * 4 + 8 + MAX_METADATA as u64;
    if length(&parts.headers).is_some_and(|n| n > max_body) {
        return Err(Fail::TooLarge("the publish body is too large".into()));
    }
    if !ctx.principal.limit_publish(&ctx.pool).await? {
        return Err(Fail::Throttled);
    }
    let mut reader = Tarball {
        stream: body.into_data_stream(),
        splitter: Splitter::new(SplitLimits {
            max_metadata: MAX_METADATA,
            max_attachment: ctx.settings.npm_bytes,
        }),
        out: Vec::with_capacity(64 * 1024),
        pos: 0,
        sha1: sha1::Sha1::new(),
        sha512: sha2::Sha512::new(),
        read: 0,
        max_body,
        ended: false,
        refused: None,
    };
    let staged = match super::stage(&mut reader, ctx.settings.npm_bytes).await {
        Ok(s) => s,
        Err(e) => {
            return Err(reader.refused.take().unwrap_or(match e {
                super::StageError::TooLarge => Fail::TooLarge(format!(
                    "the package tarball is larger than {} bytes",
                    ctx.settings.npm_bytes
                )),
                super::StageError::Body => Fail::Bad("the request body was interrupted".into()),
                super::StageError::Internal => Fail::Internal,
            }));
        }
    };
    let finished = async {
        reader.drain().await?;
        let Tarball {
            splitter,
            sha1,
            sha512,
            ..
        } = reader;
        let split = splitter.finish().map_err(refusal)?;
        let publish = proto::parse_publish(&split.metadata, name, split.attachment.as_ref())
            .map_err(refusal)?;
        Ok::<_, Fail>((
            publish,
            split.attachment,
            sha1.finalize(),
            sha512.finalize(),
        ))
    }
    .await;
    let (publish, attachment, sha1, sha512) = match finished {
        Ok(v) => v,
        Err(f) => {
            staged.discard().await;
            return Err(f);
        }
    };
    let target = match (found, &publish) {
        (Found::Project(t), _) => t,
        (Found::Unclaimed(ns), Publish::New(_)) => {
            let created = async {
                let t = super::default_project(&ctx.pool, &ctx.principal, &ns).await?;
                super::allow(ctx.principal.decide(&t, Need::Write))?;
                Ok::<_, Fail>(t)
            }
            .await;
            match created {
                Ok(t) => t,
                Err(f) => {
                    staged.discard().await;
                    return Err(f);
                }
            }
        }
        (Found::Hidden(ns), Publish::New(_)) => {
            // What an unclaimed name would answer; where that would publish, the name is
            // taken, as for any other project of the namespace.
            let refused = async {
                let t = super::default_project(&ctx.pool, &ctx.principal, &ns).await?;
                super::allow(ctx.principal.decide(&t, Need::Write))?;
                Ok::<Fail, Fail>(super::CommitError::NameTaken.into())
            }
            .await;
            staged.discard().await;
            return Err(refused.unwrap_or_else(|f| f));
        }
        (Found::Unclaimed(_) | Found::Hidden(_), Publish::Update(_)) => {
            staged.discard().await;
            return Err(Fail::NotFound);
        }
    };
    match publish {
        Publish::Update(update) => {
            staged.discard().await;
            update_versions(ctx, &target, name, update, rev).await
        }
        Publish::New(version) => {
            let size = attachment.map(|a| a.size).unwrap_or_default();
            match check_new(&staged, &version, size, &sha1, &sha512, name).await {
                Ok(readme) => {
                    record(
                        ctx,
                        &target,
                        name,
                        version,
                        readme,
                        staged,
                        &hex_of(&sha1),
                        &hex_of(&sha512),
                    )
                    .await
                }
                Err(f) => {
                    staged.discard().await;
                    Err(f)
                }
            }
        }
    }
}

fn hex_of(bytes: &[u8]) -> String {
    super::hex(bytes)
}

/// Verify a new version's tarball: declared length and integrity, archive safety, and
/// that its `package.json` names the same package and version. Returns the README.
async fn check_new(
    staged: &Staged,
    version: &proto::NewVersion,
    size: u64,
    sha1: &[u8],
    sha512: &[u8],
    name: &NpmName,
) -> Result<Option<String>, Fail> {
    if version.declared_length.is_some_and(|n| n != size) {
        return Err(Fail::Bad(
            "the tarball length does not match the attachment".into(),
        ));
    }
    if size == 0 {
        return Err(Fail::Bad("the tarball is empty".into()));
    }
    if let Some(i) = &version.integrity
        && !proto::integrity_matches(i, sha512, sha1)
    {
        return Err(Fail::Bad(
            "integrity check failed: dist.integrity does not match the tarball".into(),
        ));
    }
    if let Some(s) = &version.shasum
        && !s.eq_ignore_ascii_case(&super::hex(sha1))
    {
        return Err(Fail::Bad(
            "integrity check failed: dist.shasum does not match the tarball".into(),
        ));
    }
    let found = super::inspect(staged, Layout::Npm).await?;
    let manifest: Value = found
        .manifest
        .as_deref()
        .and_then(|m| serde_json::from_slice(m).ok())
        .ok_or_else(|| Fail::Bad("the tarball's package.json is not valid JSON".into()))?;
    if manifest.get("name").and_then(Value::as_str) != Some(name.full().as_str())
        || manifest.get("version").and_then(Value::as_str) != Some(version.version.as_str())
    {
        return Err(Fail::Bad(
            "the tarball's package.json names a different package or version".into(),
        ));
    }
    Ok(version.readme.clone().or(found.readme))
}

#[allow(clippy::too_many_arguments)]
async fn record(
    ctx: &Ctx,
    target: &Target,
    name: &NpmName,
    version: proto::NewVersion,
    readme: Option<String>,
    staged: Staged,
    sha1: &str,
    sha512: &str,
) -> Result<Response, Fail> {
    let full = name.full();
    let file_name = name.tarball(&version.version);
    let readme = readme.map(|r| proto::clip(r, proto::MAX_README));
    let pipeline = ctx.principal.pipeline(&ctx.pool).await;
    super::commit(
        &ctx.pool,
        &ctx.settings,
        target,
        staged,
        Record {
            kind: PackageType::Npm,
            name: &full,
            normalized: &full,
            version: &version.version,
            status: "default",
            set_status: false,
            metadata: Value::Object(version.manifest),
            readme: readme.as_deref(),
            file_name: &file_name,
            sha1: Some(sha1),
            sha512: Some(sha512),
            creator: Some(ctx.principal.user),
            pipeline,
            new_version: true,
            unique_name: true,
            tags: &version.tags,
        },
    )
    .await?;
    tracing::info!(project = target.id, "npm package published");
    Ok(respond(
        Status::OK,
        json!({"ok": "created new package version"}),
    ))
}

/// `npm deprecate` and the packument PUT of a single-version `npm unpublish`.
async fn update_versions(
    ctx: &Ctx,
    target: &Target,
    name: &NpmName,
    update: proto::Update,
    rev: bool,
) -> Result<Response, Fail> {
    super::allow(ctx.principal.decide(target, Need::Delete))?;
    let full = name.full();
    let existing = db::versions(&ctx.pool, target.id, "npm", &full)
        .await
        .map_err(|_| Fail::Internal)?;
    if existing.is_empty() {
        return Err(Fail::NotFound);
    }
    if rev {
        let removed: Vec<String> = existing
            .iter()
            .filter(|v| !update.versions.contains_key(*v))
            .cloned()
            .collect();
        if !removed.is_empty() {
            let ids = apidb::ids_of(&ctx.pool, target.id, "npm", &full, Some(&removed))
                .await
                .map_err(|_| Fail::Internal)?;
            apidb::delete(
                &ctx.pool,
                target.id,
                &ids,
                ctx.principal.user,
                &ctx.ip,
                "package.unpublish",
            )
            .await
            .map_err(|_| Fail::Internal)?;
        }
    }
    let changes: Vec<(String, Option<String>)> = update
        .versions
        .into_iter()
        .filter(|(v, _)| existing.contains(v))
        .collect();
    apidb::deprecate(
        &ctx.pool,
        target.id,
        &full,
        &changes,
        ctx.principal.user,
        &ctx.ip,
    )
    .await
    .map_err(|_| Fail::Internal)?;
    let mut conn = ctx.pool.acquire().await.map_err(|_| Fail::Internal)?;
    for (tag, version) in &update.tags {
        if let Some((id, _)) = db::package_id(&ctx.pool, target.id, "npm", &full, version)
            .await
            .map_err(|_| Fail::Internal)?
        {
            db::set_tag(&mut conn, target.id, &full, tag, id)
                .await
                .map_err(|_| Fail::Internal)?;
        }
    }
    Ok(respond(Status::OK, json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes() {
        let n = NpmName::parse("@team/demo").unwrap();
        for (raw, expected) in [
            (
                "@team%2fdemo",
                Route::Package {
                    name: n.clone(),
                    rev: false,
                },
            ),
            (
                "@team%2Fdemo",
                Route::Package {
                    name: n.clone(),
                    rev: false,
                },
            ),
            (
                "%40team%2Fdemo",
                Route::Package {
                    name: n.clone(),
                    rev: false,
                },
            ),
            (
                "@team/demo",
                Route::Package {
                    name: n.clone(),
                    rev: false,
                },
            ),
            (
                "@team%2fdemo/-rev/3-abc",
                Route::Package {
                    name: n.clone(),
                    rev: true,
                },
            ),
            (
                "@team/demo/-/demo-1.0.0.tgz",
                Route::Tarball {
                    name: n.clone(),
                    file: "demo-1.0.0.tgz".into(),
                    rev: false,
                },
            ),
            (
                "@team%2fdemo/-/demo-1.0.0.tgz/-rev/2-x",
                Route::Tarball {
                    name: n.clone(),
                    file: "demo-1.0.0.tgz".into(),
                    rev: true,
                },
            ),
            (
                "-/package/@team%2fdemo/dist-tags",
                Route::Tags {
                    name: n.clone(),
                    tag: None,
                },
            ),
            (
                "-/package/@team/demo/dist-tags/beta",
                Route::Tags {
                    name: n.clone(),
                    tag: Some("beta".into()),
                },
            ),
            ("-/whoami", Route::Whoami),
            ("-/ping", Route::Ping),
        ] {
            assert_eq!(route(raw), Some(expected), "{raw}");
        }
        for bad in [
            "",
            "demo",
            "@team%2fdemo%2fx",
            "@team/demo/x",
            "@team/demo/-/a/b",
            "-/package/@team%2fdemo/dist-tags/1.0.0",
            "@team%2f..",
            "@team%2fdemo%00",
            "-/package/@team%2fdemo",
        ] {
            assert_eq!(route(bad), None, "{bad}");
        }
    }
}
