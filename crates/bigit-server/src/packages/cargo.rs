//! The cargo registry protocol (docs/REGISTRY.md §2 "cargo"): one sparse index per
//! namespace (group or user), `sparse+<origin>/api/v1/packages/cargo/<namespace>/index/`,
//! with the web API next to it at `<origin>/api/v1/packages/cargo/<namespace>`.
//!
//! * `index/config.json`: `dl`, `api`, `auth-required: true` (cargo sends its token to
//!   every request of the registry);
//! * `index/1/a`, `index/2/ab`, `index/3/a/abc`, `index/ab/cd/abcd`: one JSON line per
//!   version, built at request time (so yanks show at once), with a strong ETag;
//! * `api/v1/crates/new` (publish), `api/v1/crates/:name/:version/download`,
//!   `.../yank` and `.../unyank`, `api/v1/crates?q=` (search). Owners are not supported
//!   (access follows project membership).
//!
//! A crate lives in one project of the namespace: the project that already holds the
//! name, else `package.metadata.bigit.project` of the crate's `Cargo.toml`, else a
//! project-bound token's own project, else the namespace's `packages` project. Errors
//! are cargo's `{"errors": [{"detail": "..."}]}`.
use super::{Fail, NativeBody, Record, Settings, auth::Principal};
use axum::{
    Json, Router,
    body::Body,
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode as Status, header, request::Parts},
    response::{IntoResponse, Response},
    routing::any,
};
use bigit_db::{
    PgPool,
    packages::{self as db, Target},
};
use bigit_registry::packages::{
    PackageType,
    archive::Layout,
    cargo::{self as proto, IndexLine},
    names::{crate_key, crate_name, crate_version, decode_segment, index_lookup},
    policy::Need,
};
use futures_util::TryStreamExt;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio_util::io::StreamReader;

const PREFIX: &str = "/api/v1/packages/cargo/";

pub(crate) fn register(app: Router) -> Router {
    app.route("/api/v1/packages/cargo/{*rest}", any(handle))
}

fn respond(status: Status, body: Value) -> Response {
    let mut r = (status, Json(body)).into_response();
    r.extensions_mut().insert(NativeBody);
    r
}

fn refuse(fail: Fail, settings: Option<&Settings>) -> Response {
    let mut r = respond(fail.status(), proto::error_body(&fail.message()));
    if fail == Fail::Unauthorized {
        let origin = settings.map_or_else(bigit_mail::origin, |s| s.origin.clone());
        if let Ok(v) =
            HeaderValue::from_str(&format!("Cargo login_url=\"{origin}/-/profile/tokens\""))
        {
            r.headers_mut().insert(header::WWW_AUTHENTICATE, v);
        }
    }
    r
}

/// What a request path names, after the namespace path.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Route {
    Config,
    /// The index file of a (lowercase) crate name.
    Index(String),
    Publish,
    Search,
    Download {
        name: String,
        version: String,
    },
    Yank {
        name: String,
        version: String,
        yank: bool,
    },
    Owners,
}

/// Split `<namespace path>/<route>` from the right.
fn route(rest: &str) -> Option<(String, Route)> {
    let segments: Vec<&str> = rest.split('/').collect();
    if segments.iter().any(|s| s.is_empty()) {
        return None;
    }
    let namespace = |end: usize| -> Option<String> {
        if end == 0 || end > 20 {
            return None;
        }
        let parts: Option<Vec<String>> =
            segments[..end].iter().map(|s| decode_segment(s)).collect();
        let parts = parts?;
        if parts.iter().any(|p| p.contains('/') || p.starts_with('.')) {
            return None;
        }
        Some(parts.join("/"))
    };
    // The web API: `<ns>/api/v1/crates[/...]`.
    for i in (0..segments.len()).rev() {
        if segments.get(i..i + 3) != Some(&["api", "v1", "crates"][..]) {
            continue;
        }
        let tail = &segments[i + 3..];
        let route = match tail {
            [] => Route::Search,
            ["new"] => Route::Publish,
            [name, version, action] => {
                let name = decode_segment(name)?;
                let version = decode_segment(version)?;
                if !crate_name(&name) || crate_version(&version).is_none() {
                    return None;
                }
                match *action {
                    "download" => Route::Download { name, version },
                    "yank" => Route::Yank {
                        name,
                        version,
                        yank: true,
                    },
                    "unyank" => Route::Yank {
                        name,
                        version,
                        yank: false,
                    },
                    _ => return None,
                }
            }
            [name, "owners"] if crate_name(name) => Route::Owners,
            _ => return None,
        };
        return Some((namespace(i)?, route));
    }
    // The index: `<ns>/index/config.json` or `<ns>/index/<prefix dirs>/<name>`.
    for i in (0..segments.len()).rev() {
        if segments[i] != "index" {
            continue;
        }
        let tail = &segments[i + 1..];
        let route = match tail {
            ["config.json"] => Route::Config,
            _ => match index_lookup(tail) {
                Some(name) => Route::Index(name),
                None => continue,
            },
        };
        return Some((namespace(i)?, route));
    }
    None
}

struct Ctx {
    pool: PgPool,
    settings: Settings,
    principal: Principal,
    ns: db::Namespace,
    ip: String,
}

async fn handle(request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let settings = Settings::of(&parts);
    match dispatch(&settings, parts, body).await {
        Ok(r) => r,
        Err(f) => refuse(f, Some(&settings)),
    }
}

async fn dispatch(settings: &Settings, parts: Parts, body: Body) -> Result<Response, Fail> {
    let rest = parts.uri.path().strip_prefix(PREFIX).unwrap_or_default();
    let (ns_path, route) = route(rest).ok_or(Fail::NotFound)?;
    let pool = parts
        .extensions
        .get::<PgPool>()
        .cloned()
        .ok_or(Fail::Internal)?;
    let ip = super::client_ip(&parts);
    let principal = super::auth::authenticate(&pool, &parts.headers, &ip).await?;
    let need = match route {
        Route::Publish | Route::Yank { .. } => Need::Write,
        _ => Need::Read,
    };
    if !principal.scoped(need) {
        return Err(Fail::Forbidden(
            "the token lacks the package scope this needs".into(),
        ));
    }
    let ns = db::namespace(&pool, &ns_path, principal.user, true)
        .await
        .map_err(|_| Fail::Internal)?
        .ok_or(Fail::NotFound)?;
    if !principal.sees(&pool, &ns).await? {
        return Err(Fail::NotFound);
    }
    let ctx = Ctx {
        pool,
        settings: settings.clone(),
        principal,
        ns,
        ip,
    };
    match (route, &parts.method) {
        (Route::Config, &Method::GET | &Method::HEAD) => config(&ctx, &parts.headers),
        (Route::Index(name), &Method::GET | &Method::HEAD) => {
            index(&ctx, &name, &parts.headers).await
        }
        (Route::Publish, &Method::PUT) => publish(&ctx, &parts.headers, body).await,
        (Route::Search, &Method::GET) => search(&ctx, parts.uri.query().unwrap_or_default()).await,
        (Route::Download { name, version }, &Method::GET | &Method::HEAD) => {
            download(&ctx, &name, &version, &parts.headers).await
        }
        (
            Route::Yank {
                name,
                version,
                yank: true,
            },
            &Method::DELETE,
        )
        | (
            Route::Yank {
                name,
                version,
                yank: false,
            },
            &Method::PUT,
        ) => {
            let yank = matches!(parts.method, Method::DELETE);
            set_yank(&ctx, &name, &version, yank).await
        }
        (Route::Owners, _) => Err(Fail::Bad(
            "crate owners are not supported: access follows the project's members".into(),
        )),
        _ => Err(Fail::Bad("unsupported method".into())),
    }
}

fn base(ctx: &Ctx) -> String {
    format!("{}{PREFIX}{}", ctx.settings.origin, ctx.ns.full_path)
}

/// A text body with a strong ETag answering `If-None-Match`.
fn cached(headers: &HeaderMap, bytes: Vec<u8>, content_type: &'static str) -> Response {
    let etag = super::etag(&bytes);
    let mut r = if super::not_modified(headers, &etag) {
        Status::NOT_MODIFIED.into_response()
    } else {
        let mut r = Body::from(bytes).into_response();
        r.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
        r
    };
    let h = r.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    r
}

fn config(ctx: &Ctx, headers: &HeaderMap) -> Result<Response, Fail> {
    let base = base(ctx);
    let body = proto::config(&format!("{base}/api/v1/crates"), &base);
    let bytes = serde_json::to_vec(&body).map_err(|_| Fail::Internal)?;
    Ok(cached(headers, bytes, "application/json"))
}

/// The project of the namespace holding a crate, readable by the principal.
async fn holder(ctx: &Ctx, key: &str, need: Need) -> Result<Target, Fail> {
    let project = db::holder(&ctx.pool, ctx.ns.id, "cargo", key)
        .await
        .map_err(|_| Fail::Internal)?
        .ok_or(Fail::NotFound)?;
    let target = ctx
        .principal
        .target(&ctx.pool, project)
        .await?
        .ok_or(Fail::NotFound)?;
    super::allow(ctx.principal.decide(&target, need))?;
    Ok(target)
}

fn line_of(v: &db::CrateVersion) -> Option<IndexLine> {
    let mut line: IndexLine = serde_json::from_value(v.metadata.get("index")?.clone()).ok()?;
    line.yanked = v.status == "yanked";
    Some(line)
}

async fn index(ctx: &Ctx, name: &str, headers: &HeaderMap) -> Result<Response, Fail> {
    let key = crate_key(name);
    let target = holder(ctx, &key, Need::Read).await?;
    let versions = db::crate_versions(&ctx.pool, target.id, &key)
        .await
        .map_err(|_| Fail::Internal)?;
    let mut bytes = Vec::with_capacity(versions.len() * 256);
    for v in &versions {
        let Some(line) = line_of(v) else {
            tracing::error!(package = v.id, "stored cargo index line is unreadable");
            return Err(Fail::Internal);
        };
        serde_json::to_writer(&mut bytes, &line).map_err(|_| Fail::Internal)?;
        bytes.push(b'\n');
    }
    if bytes.is_empty() {
        return Err(Fail::NotFound);
    }
    Ok(cached(headers, bytes, "text/plain; charset=utf-8"))
}

async fn download(
    ctx: &Ctx,
    name: &str,
    version: &str,
    headers: &HeaderMap,
) -> Result<Response, Fail> {
    let key = crate_key(name);
    let target = holder(ctx, &key, Need::Read).await?;
    let file_name = format!("{name}-{version}.crate");
    let stored = db::file(&ctx.pool, target.id, "cargo", &key, version, &file_name)
        .await
        .map_err(|_| Fail::Internal)?;
    // The name in the URL may differ in case or `-`/`_` from the published one.
    let stored = match stored {
        Some(s) => s,
        None => {
            let (id, _) = db::package_id(&ctx.pool, target.id, "cargo", &key, version)
                .await
                .map_err(|_| Fail::Internal)?
                .ok_or(Fail::NotFound)?;
            let files = bigit_db::packages::api::files(&ctx.pool, id, 1)
                .await
                .map_err(|_| Fail::Internal)?;
            let f = files.into_iter().next().ok_or(Fail::NotFound)?;
            db::StoredFile {
                id: f.id,
                package_id: id,
                file_name: f.file_name,
                size: f.size,
                sha256: f.sha256,
                status: String::new(),
            }
        }
    };
    Ok(super::serve(
        headers,
        PackageType::Cargo,
        target.id,
        &stored.file_name,
        stored.size,
        &stored.sha256,
        "application/x-tar",
    )
    .await?)
}

async fn set_yank(ctx: &Ctx, name: &str, version: &str, yank: bool) -> Result<Response, Fail> {
    let key = crate_key(name);
    let target = holder(ctx, &key, Need::Write).await?;
    let (id, status) = db::package_id(&ctx.pool, target.id, "cargo", &key, version)
        .await
        .map_err(|_| Fail::Internal)?
        .ok_or(Fail::NotFound)?;
    let wanted = if yank { "yanked" } else { "default" };
    if status != wanted {
        db::set_status(
            &ctx.pool,
            target.id,
            id,
            wanted,
            ctx.principal.user,
            &ctx.ip,
            if yank {
                "package.yank"
            } else {
                "package.unyank"
            },
        )
        .await
        .map_err(|_| Fail::Internal)?;
    }
    Ok(respond(Status::OK, json!({"ok": true})))
}

/// `q` and `per_page` of a search query string.
fn search_query(query: &str) -> (String, usize) {
    let mut q = String::new();
    let mut per_page = 10;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let Some(v) = decode_segment(&v.replace('+', " ")) else {
            continue;
        };
        match k {
            "q" => q = v.chars().take(64).collect(),
            "per_page" => per_page = v.parse().unwrap_or(10).clamp(1, 100),
            _ => {}
        }
    }
    (q, per_page)
}

async fn search(ctx: &Ctx, query: &str) -> Result<Response, Fail> {
    let (q, per_page) = search_query(query);
    let needle = crate_key(q.trim());
    let rows = db::crate_search(
        &ctx.pool,
        ctx.ns.id,
        &needle,
        ctx.principal.user,
        ctx.principal.project,
        2000,
    )
    .await
    .map_err(|_| Fail::Internal)?;
    let mut best: BTreeMap<String, (String, semver::Version, Option<String>)> = BTreeMap::new();
    for r in rows {
        let Some(v) = crate_version(&r.version) else {
            continue;
        };
        let key = crate_key(&r.name);
        match best.get(&key) {
            Some((_, current, _)) if *current >= v => {}
            _ => {
                best.insert(key, (r.name, v, r.description));
            }
        }
    }
    let total = best.len();
    let hits: Vec<(String, String, Option<String>)> = best
        .into_values()
        .take(per_page)
        .map(|(name, v, d)| (name, v.to_string(), d))
        .collect();
    Ok(respond(Status::OK, proto::search_body(&hits, total)))
}

// ---------------------------------------------------------------------------------------
// Publish.

/// Read a little-endian u32 length prefix.
async fn length<R: AsyncRead + Unpin>(body: &mut R) -> Result<u32, Fail> {
    body.read_u32_le()
        .await
        .map_err(|_| Fail::Bad("the publish body is truncated".into()))
}

/// The project a new crate goes to.
async fn destination(ctx: &Ctx, manifest_project: Option<&str>) -> Result<Target, Fail> {
    let Some(path) = manifest_project else {
        return super::default_project(&ctx.pool, &ctx.principal, &ctx.ns).await;
    };
    let prefix = format!("{}/", ctx.ns.full_path);
    let full = if path.len() > prefix.len() && path[..prefix.len()].eq_ignore_ascii_case(&prefix) {
        path.to_owned()
    } else {
        format!("{prefix}{path}")
    };
    let target = ctx
        .principal
        .target_by_path(&ctx.pool, &full)
        .await?
        .ok_or_else(|| {
            Fail::Bad(format!(
                "package.metadata.bigit.project: there is no project {full}"
            ))
        })?;
    if target.root_namespace_id != ctx.ns.id
        && !db::project_in(&ctx.pool, target.id, ctx.ns.id)
            .await
            .map_err(|_| Fail::Internal)?
    {
        return Err(Fail::Bad(
            "package.metadata.bigit.project must name a project of this registry's namespace"
                .into(),
        ));
    }
    Ok(target)
}

async fn publish(ctx: &Ctx, headers: &HeaderMap, body: Body) -> Result<Response, Fail> {
    let max_body = u64::from(proto::MAX_METADATA) + ctx.settings.cargo_bytes + 8;
    if headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|n| n > max_body)
    {
        return Err(Fail::TooLarge("the publish body is too large".into()));
    }
    if !ctx.principal.limit_publish(&ctx.pool).await? {
        return Err(Fail::Throttled);
    }
    let mut reader = StreamReader::new(body.into_data_stream().map_err(std::io::Error::other));
    let meta_len = length(&mut reader).await?;
    if meta_len > proto::MAX_METADATA {
        return Err(Fail::TooLarge("the publish metadata is too large".into()));
    }
    let mut meta = vec![0u8; meta_len as usize];
    reader
        .read_exact(&mut meta)
        .await
        .map_err(|_| Fail::Bad("the publish body is truncated".into()))?;
    let valid = proto::parse_metadata(&meta).map_err(|e| Fail::Bad(e.0))?;
    let crate_len = u64::from(length(&mut reader).await?);
    if crate_len > ctx.settings.cargo_bytes {
        return Err(Fail::TooLarge(format!(
            "the .crate file is larger than {} bytes",
            ctx.settings.cargo_bytes
        )));
    }
    if crate_len == 0 {
        return Err(Fail::Bad("the .crate file is empty".into()));
    }
    let mut limited = (&mut reader).take(crate_len);
    let staged = match super::stage(&mut limited, crate_len).await {
        Ok(s) => s,
        Err(super::StageError::TooLarge) => {
            return Err(Fail::TooLarge("the .crate file is too large".into()));
        }
        Err(super::StageError::Body) => {
            return Err(Fail::Bad("the publish body is truncated".into()));
        }
        Err(super::StageError::Internal) => return Err(Fail::Internal),
    };
    let mut trailing = [0u8; 1];
    let complete =
        staged.object.size == crate_len && matches!(reader.read(&mut trailing).await, Ok(0));
    if !complete {
        staged.discard().await;
        return Err(Fail::Bad(
            "the publish body does not match its declared lengths".into(),
        ));
    }
    let root = format!("{}-{}", valid.name, valid.vers);
    let manifest = match super::inspect(&staged, Layout::Cargo { root })
        .await
        .and_then(|found| {
            let toml = found
                .manifest
                .ok_or_else(|| Fail::Bad("the .crate has no Cargo.toml".into()))?;
            proto::check_manifest(&toml, &valid.name, &valid.vers).map_err(|e| Fail::Bad(e.0))
        }) {
        Ok(m) => m,
        Err(f) => {
            staged.discard().await;
            return Err(f);
        }
    };
    let key = crate_key(&valid.name);
    let located = async {
        match db::holder(&ctx.pool, ctx.ns.id, "cargo", &key)
            .await
            .map_err(|_| Fail::Internal)?
        {
            Some(project) => match ctx.principal.target(&ctx.pool, project).await? {
                Some(t)
                    if !matches!(
                        ctx.principal.decide(&t, Need::Read),
                        bigit_registry::packages::policy::Decision::Hidden
                    ) =>
                {
                    Ok(t)
                }
                // Held by a project the caller cannot see: answer exactly what an unclaimed
                // name would, and where that would publish, that the name is taken (as for
                // any other project of the namespace). Private crate names stay private
                // (REG-7).
                _ => {
                    let t = destination(ctx, manifest.project.as_deref()).await?;
                    super::allow(ctx.principal.decide(&t, Need::Write))?;
                    Err(super::CommitError::NameTaken.into())
                }
            },
            None => destination(ctx, manifest.project.as_deref()).await,
        }
    }
    .await;
    let target = match located
        .and_then(|t| super::allow(ctx.principal.decide(&t, Need::Write)).map(|()| t))
    {
        Ok(t) => t,
        Err(f) => {
            staged.discard().await;
            return Err(f);
        }
    };
    let mut line = valid.line;
    line.cksum = staged.sha256();
    let metadata = json!({"index": line, "info": valid.info});
    let file_name = format!("{}-{}.crate", valid.name, valid.vers);
    let pipeline = ctx.principal.pipeline(&ctx.pool).await;
    super::commit(
        &ctx.pool,
        &ctx.settings,
        &target,
        staged,
        Record {
            kind: PackageType::Cargo,
            name: &valid.name,
            normalized: &key,
            version: &valid.vers,
            status: "default",
            set_status: false,
            metadata,
            readme: valid.readme.as_deref(),
            file_name: &file_name,
            sha1: None,
            sha512: None,
            creator: Some(ctx.principal.user),
            pipeline,
            new_version: true,
            unique_name: true,
            tags: &[],
        },
    )
    .await?;
    tracing::info!(project = target.id, "crate published");
    Ok(respond(
        Status::OK,
        json!({"warnings": {"invalid_categories": [], "invalid_badges": [], "other": []}}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes() {
        let r = |s: &str| route(s);
        assert_eq!(
            r("team/index/config.json"),
            Some(("team".into(), Route::Config))
        );
        assert_eq!(
            r("team/sub/index/config.json"),
            Some(("team/sub".into(), Route::Config))
        );
        assert_eq!(
            r("team/index/1/a"),
            Some(("team".into(), Route::Index("a".into())))
        );
        assert_eq!(
            r("team/index/3/s/syn"),
            Some(("team".into(), Route::Index("syn".into())))
        );
        assert_eq!(
            r("team/index/se/rd/serde_json"),
            Some(("team".into(), Route::Index("serde_json".into())))
        );
        // A group called `index`.
        assert_eq!(
            r("index/index/2/ab"),
            Some(("index".into(), Route::Index("ab".into())))
        );
        assert_eq!(
            r("team/api/v1/crates/new"),
            Some(("team".into(), Route::Publish))
        );
        assert_eq!(
            r("team/api/v1/crates"),
            Some(("team".into(), Route::Search))
        );
        assert_eq!(
            r("team/api/v1/crates/demo/1.0.0/download"),
            Some((
                "team".into(),
                Route::Download {
                    name: "demo".into(),
                    version: "1.0.0".into()
                }
            ))
        );
        assert_eq!(
            r("team/api/v1/crates/demo/1.0.0+b.1/yank"),
            Some((
                "team".into(),
                Route::Yank {
                    name: "demo".into(),
                    version: "1.0.0+b.1".into(),
                    yank: true
                }
            ))
        );
        assert_eq!(
            r("team/api/v1/crates/demo/owners"),
            Some(("team".into(), Route::Owners))
        );
        for bad in [
            "",
            "index/config.json",
            "team/index/2/abc",
            "team/index/xx/yy/serde",
            "team/index/3/a/Abc",
            "team//index/config.json",
            "team/../index/config.json",
            "..%2fx/index/config.json",
            "team/api/v1/crates/demo/notsemver/download",
            "team/api/v1/crates/demo/1.0.0/delete",
            "team/index/1/a/b",
        ] {
            assert_eq!(r(bad), None, "{bad}");
        }
    }

    #[test]
    fn search_params() {
        assert_eq!(
            search_query("q=ser%20de&per_page=500"),
            ("ser de".into(), 100)
        );
        assert_eq!(search_query(""), (String::new(), 10));
    }
}
