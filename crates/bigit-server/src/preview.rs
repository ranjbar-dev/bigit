//! The preview of a project's site next to its AI chat (docs/AI_AGENTS.md §6.6).
//!
//! Browsers do not show most sites inside another one, and never let the outer page see
//! what is clicked in the inner one. So every project with a site address gets an origin of
//! its own, `p<project id>.<preview host>`, behind which this proxy answers with the site's
//! content, without the headers that forbid framing and with one script more: the picker
//! (`preview/picker.js`), which reports to BGit's page what the member points at.
//!
//! The proxy is a listener of its own. The API is not reachable through a preview host, and
//! a preview host never sees a BGit cookie: the session cookie belongs to BGit's host alone.
//! Access is a cookie of the preview host, given for a single-use ticket
//! (`POST /projects/{id}/ai/preview`); who may use it is checked again on use. Everything
//! goes out through `SafeClient`, so the site is held to the outbound rules (no private
//! addresses unless an administrator allows them).
use crate::ai::{self, Result, UNPROCESSABLE, internal};
use axum::{
    Extension, Router,
    body::{Body, Bytes},
    extract::Request,
    http::{
        HeaderMap, HeaderName, HeaderValue, Method, StatusCode as Status, header, request::Parts,
    },
    response::{IntoResponse, Response},
};
use bigit_core::net::{Allowlist, SafeClient, client as net, target};
use bigit_db::{PgPool, ai as db, ai_chat as chats};
use bigit_server::ai_api as api;
use secrecy::ExposeSecret;
use std::{
    collections::HashMap,
    io::Read,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

pub(crate) mod rewrite;

const COOKIE: &str = "__Host-bgit_preview";
/// Paths of the proxy itself; the site's own are never under it.
const OWN: &str = "/-bgit-preview/";
/// Set by the picker on a request the page makes without credentials.
const ANONYMOUS: &str = "x-bgit-preview-anonymous";
const PICKER: &str = include_str!("preview/picker.js");
/// Largest request body passed on, and largest text (page, script, style sheet) changed.
const MAX_REQUEST: usize = 32 * 1024 * 1024;
const MAX_TEXT: usize = 16 * 1024 * 1024;
/// Time to the site's response headers, and to the end of a body (videos, event streams).
const HEAD_TIME: Duration = Duration::from_secs(60);
const BODY_TIME: Duration = Duration::from_secs(600);
/// How long the answer to "may this session see that site" is kept.
const CHECKED_FOR: Duration = Duration::from_secs(10);

/// The preview's place on this instance.
#[derive(Clone, Debug)]
pub(crate) struct Config {
    scheme: String,
    /// The host (and port, in development) below which every project has its own.
    host: String,
    /// BGit's own origin: the only page that may frame a preview.
    parent: String,
    /// The preview is another site than BGit in the browser's eyes (development only).
    cross_site: bool,
}

impl Config {
    fn new(host: &str, parent: &str) -> Option<Self> {
        let (scheme, bgit) = parent.split_once("://")?;
        let host = host.trim().to_ascii_lowercase();
        let ok = !host.is_empty()
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'));
        // Two labels in common: the cookies of both are first-party for each other.
        let site = |h: &str| -> String {
            let name = h.split(':').next().unwrap_or_default();
            let mut labels: Vec<&str> = name.rsplit('.').take(2).collect();
            labels.reverse();
            labels.join(".")
        };
        let cross_site = !site(&host).contains('.') || site(&host) != site(bgit);
        ok.then(|| Self {
            scheme: scheme.to_owned(),
            host,
            parent: parent.to_owned(),
            cross_site,
        })
    }

    fn origin(&self, project: i64) -> String {
        format!("{}://p{project}.{}", self.scheme, self.host)
    }

    /// The project a `Host` (or, without a port, a certificate name) belongs to.
    fn project(&self, host: &str) -> Option<i64> {
        let host = host.to_ascii_lowercase();
        let bare = self.host.split(':').next().unwrap_or_default();
        let label = [self.host.as_str(), bare]
            .iter()
            .find_map(|base| host.strip_suffix(base)?.strip_suffix('.'))?;
        let digits = label.strip_prefix('p')?;
        if digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse().ok()
    }
}

/// The preview host of `BIGIT__PREVIEW__HOST`; `None`: the instance has no preview.
pub(crate) fn config() -> Option<&'static Config> {
    static CONFIG: OnceLock<Option<Config>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let host = std::env::var("BIGIT__PREVIEW__HOST").unwrap_or_default();
            let host = if cfg!(test) {
                "bgit-preview.nshub.net"
            } else {
                &host
            };
            Config::new(host, &bigit_mail::origin())
        })
        .as_ref()
}

/// Whether `host` is this instance: BGit, its registry or a preview. They may share the
/// domain of a project's site, but are never a part of it.
fn own_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let name = |origin: &str| {
        let rest = origin.split_once("://").map_or(origin, |(_, r)| r);
        rest.split([':', '/'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    let under = |base: &str| host == base || host.ends_with(&format!(".{base}"));
    host == name(&bigit_mail::origin())
        || host == name(&crate::ci::registry_host())
        || config().is_some_and(|c| under(&name(&c.host)))
}

/// A site address an owner enters: a public web address, or one the administrator allowed.
pub(crate) async fn checked_site(pool: &PgPool, raw: &str) -> Result<String> {
    let url = target::parse(raw).map_err(|_| ai::BAD)?;
    let allow = crate::webhooks::allowlist(pool).await?;
    target::precheck(&url, &allow).map_err(|_| ai::BAD)?;
    // A preview of BGit or of a preview would only show itself.
    if url.host_str().is_none_or(own_host) {
        return Err(ai::BAD);
    }
    Ok(url.to_string())
}

/// A link that opens the preview once, within a minute.
pub(crate) async fn open(pool: &PgPool, user: i64, p: &db::Project) -> Result<api::AiPreview> {
    let (Some(config), Some(site)) = (config(), p.ai_site_url.as_deref()) else {
        return Err(UNPROCESSABLE);
    };
    let ticket = bigit_crypto::token().map_err(|_| ai::ERROR)?;
    let hash = bigit_crypto::digest(ticket.expose_secret());
    chats::preview_ticket(pool, p.id, user, &hash)
        .await
        .map_err(internal)?;
    let origin = config.origin(p.id);
    Ok(api::AiPreview {
        url: format!("{origin}{OWN}open?ticket={}", ticket.expose_secret()),
        origin,
        site_url: site.to_owned(),
    })
}

/// The site of a project, as the proxy needs it.
struct Site {
    /// `https://www.example.com`
    origin: String,
    host: String,
    /// Path and query of the address the owner entered.
    start: String,
    /// The origins that become the preview's: the site with and without TLS.
    origins: Vec<String>,
    client: SafeClient,
}

fn base_client() -> Result<SafeClient> {
    static BASE: OnceLock<SafeClient> = OnceLock::new();
    if let Some(base) = BASE.get() {
        return Ok(base.clone());
    }
    let limits = net::Limits {
        connect_timeout: Duration::from_secs(10),
        timeout: HEAD_TIME,
        ..Default::default()
    };
    let created = SafeClient::new(Allowlist::default(), limits, &[]).map_err(internal)?;
    Ok(BASE.get_or_init(|| created).clone())
}

impl Site {
    async fn load(pool: &PgPool, url: &str) -> Result<Self> {
        let url = target::parse(url).map_err(internal)?;
        let host = url.host_str().ok_or(ai::ERROR)?.to_owned();
        let authority = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.clone(),
        };
        let start = match url.query() {
            Some(q) => format!("{}?{q}", url.path()),
            None => url.path().to_owned(),
        };
        Ok(Self {
            origin: format!("{}://{authority}", url.scheme()),
            origins: ["https", "http"]
                .map(|scheme| format!("{scheme}://{authority}"))
                .to_vec(),
            host,
            start,
            client: base_client()?.with_allowlist(crate::webhooks::allowlist(pool).await?),
        })
    }
}

type Checked = HashMap<[u8; 32], (Instant, i64, Arc<Site>)>;

/// The site of `project`, when the session `token` may see it now: the member may still
/// write in the chat, is still signed in to BGit, and the project still has a site. The
/// answer is kept for [`CHECKED_FOR`], since one page asks for dozens of files.
async fn access(pool: &PgPool, project: i64, token: &str) -> Result<Option<Arc<Site>>> {
    static CHECKED: OnceLock<Mutex<Checked>> = OnceLock::new();
    let hash = bigit_crypto::digest(token);
    let kept = CHECKED.get_or_init(Default::default);
    if let Ok(mut map) = kept.lock() {
        map.retain(|_, (at, ..)| at.elapsed() < CHECKED_FOR);
        if let Some((_, _, site)) = map.get(&hash).filter(|(_, p, _)| *p == project) {
            return Ok(Some(site.clone()));
        }
    }
    let Some(user) = chats::preview_user(pool, project, &hash)
        .await
        .map_err(internal)?
    else {
        return Ok(None);
    };
    let Some(p) = db::project(pool, user, project).await.map_err(internal)? else {
        return Ok(None);
    };
    let settings = ai::Settings::load(pool).await?;
    let (Ok(()), Some(url)) = (
        ai::service::permitted(&settings, &p, bigit_core::ai::Kind::Chat),
        p.ai_site_url.as_deref(),
    ) else {
        return Ok(None);
    };
    if !ai::chat::may_push(pool, &p, &p.default_branch).await? {
        return Ok(None);
    }
    let site = Arc::new(Site::load(pool, url).await?);
    if let Ok(mut map) = kept.lock() {
        map.insert(hash, (Instant::now(), project, site.clone()));
    }
    Ok(Some(site))
}

// ------------------------------------------------------------------------ requests --

/// The preview listener's router.
pub(crate) fn router(config: &'static Config, pool: PgPool) -> Router {
    Router::new()
        .fallback(handle)
        .layer(tower::limit::GlobalConcurrencyLimitLayer::new(128))
        .layer(Extension(config))
        .layer(Extension(pool))
}

/// Starts the listener when the instance has a preview host.
pub(crate) async fn serve(
    pool: PgPool,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> anyhow::Result<()> {
    let Some(config) = config() else {
        return Ok(());
    };
    let address =
        std::env::var("BIGIT__PREVIEW__LISTEN").unwrap_or_else(|_| "127.0.0.1:8090".into());
    let listener = tokio::net::TcpListener::bind(&address).await?;
    let app = router(config, pool);
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app)
            .with_graceful_shutdown(shutdown)
            .await
        {
            tracing::error!(error = %e, "preview listener failed");
        }
    });
    Ok(())
}

async fn handle(
    Extension(config): Extension<&'static Config>,
    Extension(pool): Extension<PgPool>,
    request: Request,
) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let Some(project) = config.project(&host) else {
        // Caddy, before it asks for the certificate of a name (`on_demand_tls`).
        return if request.uri().path() == "/ask" {
            ask(config, &pool, request.uri().query()).await
        } else {
            Status::NOT_FOUND.into_response()
        };
    };
    let (parts, body) = request.into_parts();
    let path = parts.uri.path();
    if path == "/-bgit-preview/open" {
        return enter(config, &pool, project, parts.uri.query()).await;
    }
    if path == "/-bgit-preview/picker.js" {
        return (
            [
                (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            PICKER,
        )
            .into_response();
    }
    let token = own_cookie(&parts.headers);
    let site = match &token {
        Some(token) => match access(&pool, project, token).await {
            Ok(site) => site,
            Err(status) => return status.into_response(),
        },
        None => None,
    };
    let Some(site) = site else {
        return notice(
            config,
            Status::UNAUTHORIZED,
            "expired",
            "This preview has ended",
            "Open the site again from the project’s AI chat.",
        );
    };
    let origin = config.origin(project);
    // Another site (or another project's preview) must not act on this one through the
    // member's cookie.
    if !matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS) {
        let is = |name: &str, value: &str| {
            parts
                .headers
                .get(name)
                .is_some_and(|v| v.as_bytes() == value.as_bytes())
        };
        if !is("sec-fetch-site", "same-origin") && !is("origin", &origin) {
            return Status::FORBIDDEN.into_response();
        }
    }
    // A worker of the site would answer in the proxy's place.
    if parts.headers.contains_key("service-worker") {
        return Status::NOT_FOUND.into_response();
    }
    let (host, path) = match path.strip_prefix(OWN) {
        None => (None, path.to_owned()),
        // `/-bgit-preview/to/<host>/<path>`: a host of the same site the page calls.
        Some(rest) => {
            let sibling = rest
                .strip_prefix("to/")
                .and_then(|r| r.split_once('/'))
                .filter(|(host, _)| rewrite::is_sibling(host, &site.host) && !own_host(host));
            match sibling {
                Some((host, path)) => (Some(host.to_owned()), format!("/{path}")),
                None => return Status::NOT_FOUND.into_response(),
            }
        }
    };
    let Ok(body) = axum::body::to_bytes(body, MAX_REQUEST).await else {
        return Status::PAYLOAD_TOO_LARGE.into_response();
    };
    let page = Page {
        config,
        site: &site,
        origin,
        sibling: host.is_some(),
    };
    let upstream = host.map_or_else(|| site.origin.clone(), |h| format!("https://{h}"));
    match page.forward(&upstream, &path, &parts, body).await {
        Ok(response) => response,
        Err(e) => {
            tracing::info!(
                project_id = project,
                error = e.class(),
                "preview request failed"
            );
            let text = match e {
                net::Error::Blocked(_) | net::Error::Url(_) => {
                    "BGit may not connect to this address. An administrator can allow it in Admin → Settings → Outbound requests."
                }
                net::Error::Dns => "The site’s name could not be found.",
                net::Error::Tls => "The site’s certificate is not valid.",
                net::Error::Timeout => "The site did not answer in time.",
                _ => "The site did not answer.",
            };
            notice(
                config,
                Status::BAD_GATEWAY,
                "failed",
                "The site can’t be shown",
                text,
            )
        }
    }
}

async fn ask(config: &Config, pool: &PgPool, query: Option<&str>) -> Response {
    let project = query
        .and_then(|q| q.split('&').find_map(|p| p.strip_prefix("domain=")))
        .and_then(|name| config.project(name));
    let known = match project {
        Some(id) => chats::has_site(pool, id).await.unwrap_or(false),
        None => false,
    };
    if known {
        Status::OK.into_response()
    } else {
        Status::NOT_FOUND.into_response()
    }
}

fn own_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(name, value)| *name == COOKIE && value.len() == 43)
        .map(|(_, value)| value.to_owned())
}

/// Exchanges a ticket for the preview's cookie and goes to the page asked for.
async fn enter(config: &Config, pool: &PgPool, project: i64, query: Option<&str>) -> Response {
    let get = |name: &str| {
        query.and_then(|q| {
            q.split('&')
                .filter_map(|p| p.split_once('='))
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_owned())
        })
    };
    let run = async {
        let Some(ticket) = get("ticket").filter(|t| t.len() == 43) else {
            return Ok(None);
        };
        let token = bigit_crypto::token().map_err(|_| ai::ERROR)?;
        let opened = chats::preview_open(
            pool,
            project,
            &bigit_crypto::digest(&ticket),
            &bigit_crypto::digest(token.expose_secret()),
        )
        .await
        .map_err(internal)?;
        if !opened {
            return Ok(None);
        }
        let site = access(pool, project, token.expose_secret()).await?;
        Ok::<_, Status>(site.map(|site| (token, site)))
    };
    let (token, site) = match run.await {
        Ok(Some(found)) => found,
        Ok(None) => {
            return notice(
                config,
                Status::UNAUTHORIZED,
                "expired",
                "This link was already used",
                "Open the site again from the project’s AI chat.",
            );
        }
        Err(status) => return status.into_response(),
    };
    // A path of this host only: never `//elsewhere`.
    let to = get("to")
        .and_then(|t| percent_decode(&t))
        .filter(|t| t.starts_with('/') && !t.starts_with("//") && !t.contains('\\'))
        .unwrap_or_else(|| site.start.clone());
    let same_site = if config.cross_site { "None" } else { "Lax" };
    let cookie = format!(
        "{COOKIE}={}; Path=/; Secure; HttpOnly; SameSite={same_site}; Max-Age=43200",
        token.expose_secret()
    );
    let (Ok(cookie), Ok(to)) = (HeaderValue::from_str(&cookie), HeaderValue::from_str(&to)) else {
        return Status::BAD_REQUEST.into_response();
    };
    let mut response = Status::SEE_OTHER.into_response();
    let h = response.headers_mut();
    h.insert(header::SET_COOKIE, cookie);
    h.insert(header::LOCATION, to);
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let text = String::from_utf8(out).ok()?;
    // Encoded again where a header needs it.
    Some(
        text.chars()
            .map(|c| match c {
                '!'..='~' => c.to_string(),
                _ => {
                    let mut buffer = [0; 4];
                    c.encode_utf8(&mut buffer)
                        .bytes()
                        .map(|b| format!("%{b:02X}"))
                        .collect()
                }
            })
            .collect(),
    )
}

fn picker_version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        bigit_crypto::digest(PICKER)[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    })
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

fn script(config: &Config, site: &str, family: &str, state: &str) -> String {
    format!(
        "<script src=\"{OWN}picker.js?v={}\" data-parent=\"{}\" data-site=\"{}\" data-family=\"{}\" data-state=\"{state}\"></script>",
        picker_version(),
        escape(&config.parent),
        escape(site),
        escape(family),
    )
}

/// A page of the proxy itself, which also tells BGit's page what happened.
fn notice(config: &Config, status: Status, state: &str, title: &str, text: &str) -> Response {
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>{title}</title>{}\
<style>:root{{color-scheme:light dark}}body{{font:15px/1.5 system-ui,sans-serif;display:grid;place-content:center;min-height:90vh;margin:0 1.5rem;text-align:center}}h1{{font-size:1.25rem}}p{{max-width:26rem;opacity:.75}}</style>\
</head><body><main><h1>{title}</h1><p>{text}</p></main></body></html>",
        script(config, "", "", state)
    );
    let policy = format!(
        "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'self' {}",
        config.parent
    );
    let mut response = (status, axum::response::Html(html)).into_response();
    let h = response.headers_mut();
    if let Ok(policy) = HeaderValue::from_str(&policy) {
        h.insert(header::CONTENT_SECURITY_POLICY, policy);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

// ----------------------------------------------------------------------- forwarding --

/// Request headers that end at the proxy: those of the connection, of other proxies, and
/// those set anew.
fn dropped_request(name: &HeaderName) -> bool {
    let name = name.as_str();
    matches!(
        name,
        "host"
            | "connection"
            | "keep-alive"
            | "proxy-connection"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "content-length"
            | "accept-encoding"
            | "cookie"
            | "via"
            | "forwarded"
            | "x-real-ip"
            | "x-bigit-client-ip"
            | ANONYMOUS
            | "sec-fetch-dest"
            | "sec-fetch-site"
    ) || name.starts_with("x-forwarded-")
}

/// Response headers that end at the proxy: those of the connection, and the policies that
/// would keep the page out of BGit or the picker out of the page.
fn dropped_response(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-connection"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "set-cookie"
            | "content-security-policy"
            | "content-security-policy-report-only"
            | "x-frame-options"
            | "strict-transport-security"
            | "cross-origin-opener-policy"
            | "cross-origin-opener-policy-report-only"
            | "cross-origin-embedder-policy"
            | "cross-origin-embedder-policy-report-only"
            | "cross-origin-resource-policy"
            | "clear-site-data"
            | "service-worker-allowed"
            | "alt-svc"
            | "report-to"
            | "reporting-endpoints"
            | "nel"
    )
}

/// Content whose text may name the site's origin.
fn is_text(kind: &str) -> bool {
    (kind.starts_with("text/") && kind != "text/event-stream")
        || kind.ends_with("json")
        || kind.ends_with("javascript")
        || kind.ends_with("+xml")
        || kind == "application/xml"
}

struct Page<'a> {
    config: &'static Config,
    site: &'a Site,
    /// The preview's own origin.
    origin: String,
    /// The request goes to another host of the site.
    sibling: bool,
}

impl Page<'_> {
    fn back(&self, text: &[u8]) -> Vec<u8> {
        rewrite::origins(text, std::slice::from_ref(&self.origin), &self.site.origin)
    }

    fn request(
        &self,
        upstream: &str,
        path: &str,
        parts: &Parts,
        body: Bytes,
    ) -> std::result::Result<net::Request, net::Error> {
        let mut address = format!("{upstream}{path}");
        if let Some(query) = parts.uri.query() {
            address.push('?');
            address.push_str(&String::from_utf8_lossy(&self.back(query.as_bytes())));
        }
        let url = target::parse(&address).map_err(net::Error::Url)?;
        let mut headers = HeaderMap::new();
        for (name, value) in &parts.headers {
            if dropped_request(name) {
                continue;
            }
            // `Origin` and `Referer`, and whatever else names the page.
            let value = if value.as_bytes().windows(4).any(|w| w == b"http") {
                HeaderValue::from_bytes(&self.back(value.as_bytes()))
                    .map_err(|_| net::Error::Protocol)?
            } else {
                value.clone()
            };
            headers.append(name.clone(), value);
        }
        let mut insert = |name: &'static str, value: &str| {
            if let Ok(value) = HeaderValue::from_str(value) {
                headers.insert(name, value);
            }
        };
        let anonymous = parts.headers.contains_key(ANONYMOUS);
        let cookies: Vec<&str> = parts
            .headers
            .get_all(header::COOKIE)
            .iter()
            .filter(|_| !anonymous)
            .filter_map(|v| v.to_str().ok())
            .collect();
        if let Some(cookies) = rewrite::cookies(&cookies.join("; "), COOKIE) {
            insert("cookie", &cookies);
        }
        insert("accept-encoding", "gzip");
        // The site sees an ordinary visit, not a frame of another site.
        let sent = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
        if let Some(dest) = sent("sec-fetch-dest") {
            let frame = matches!(dest, "iframe" | "frame");
            insert("sec-fetch-dest", if frame { "document" } else { dest });
            let from = match sent("sec-fetch-site") {
                Some("same-origin") if self.sibling => "same-site",
                Some("same-origin") => "same-origin",
                _ => "none",
            };
            insert("sec-fetch-site", from);
        }
        let kind = content_type(&parts.headers);
        let body = if is_text(&kind)
            || kind == "application/x-www-form-urlencoded"
            || kind == "multipart/form-data"
        {
            self.back(&body).into()
        } else {
            body
        };
        Ok(net::Request {
            method: parts.method.clone(),
            url,
            headers,
            body,
        })
    }

    async fn forward(
        &self,
        upstream: &str,
        path: &str,
        parts: &Parts,
        body: Bytes,
    ) -> std::result::Result<Response, net::Error> {
        let client = &self.site.client;
        let request = self.request(upstream, path, parts, body.clone())?;
        let mut from = request.url.clone();
        let mut answer = client.open(request, BODY_TIME).await?;
        // `example.com` that sends everyone to `www.example.com` (or back) would go round
        // in circles behind one preview host: the proxy follows that one step itself.
        if (300..400).contains(&answer.status)
            && matches!(parts.method, Method::GET | Method::HEAD)
            && let Some(next) = twin(&from, &answer.headers)
        {
            let request = self.request(&next, path, parts, body)?;
            from = request.url.clone();
            answer = client.open(request, BODY_TIME).await?;
        }
        self.response(&from, parts, answer).await
    }

    async fn response(
        &self,
        from: &target::Url,
        parts: &Parts,
        answer: net::Streamed,
    ) -> std::result::Result<Response, net::Error> {
        let status = Status::from_u16(answer.status).map_err(|_| net::Error::Protocol)?;
        let mut origins = self.site.origins.clone();
        let answered = from.origin().ascii_serialization();
        if !self.sibling && !origins.contains(&answered) {
            origins.push(answered);
        }
        let mut headers = HeaderMap::new();
        for (name, value) in &answer.headers {
            if dropped_response(name) {
                continue;
            }
            // Redirects, preloads and CORS answers name the site.
            let value = if value.as_bytes().windows(4).any(|w| w == b"http") {
                let changed = rewrite::origins(value.as_bytes(), &origins, &self.origin);
                HeaderValue::from_bytes(&changed).map_err(|_| net::Error::Protocol)?
            } else {
                value.clone()
            };
            headers.append(name.clone(), value);
        }
        let anonymous = parts.headers.contains_key(ANONYMOUS);
        for value in answer.headers.get_all(header::SET_COOKIE) {
            if anonymous {
                break;
            }
            let cookie = value
                .to_str()
                .ok()
                .and_then(|v| rewrite::set_cookie(v, COOKIE, self.sibling, self.config.cross_site));
            if let Some(cookie) = cookie.and_then(|c| HeaderValue::from_str(&c).ok()) {
                headers.append(header::SET_COOKIE, cookie);
            }
        }
        let policy = format!("frame-ancestors 'self' {}", self.config.parent);
        if let Ok(policy) = HeaderValue::from_str(&policy) {
            headers.insert(header::CONTENT_SECURITY_POLICY, policy);
        }
        let kind = content_type(&answer.headers);
        let encoding = answer
            .headers
            .get(header::CONTENT_ENCODING)
            .map(|v| v.as_bytes().to_ascii_lowercase())
            .unwrap_or_default();
        let gzip = matches!(encoding.as_slice(), b"gzip" | b"x-gzip");
        let empty =
            parts.method == Method::HEAD || matches!(status.as_u16(), 100..=199 | 204 | 206 | 304);
        if empty || !is_text(&kind) || !(gzip || matches!(encoding.as_slice(), b"" | b"identity")) {
            let mut response = Response::new(Body::new(answer.body));
            *response.status_mut() = status;
            *response.headers_mut() = headers;
            return Ok(response);
        }
        let limited = http_body_util::Limited::new(answer.body, MAX_TEXT);
        let raw = http_body_util::BodyExt::collect(limited)
            .await
            .map_err(|_| net::Error::Protocol)?
            .to_bytes();
        // What a navigation loads is a document; what a script loads may be a fragment.
        let html = matches!(kind.as_str(), "text/html" | "application/xhtml+xml");
        let navigation = parts
            .headers
            .get("sec-fetch-dest")
            .map(|v| matches!(v.as_bytes(), b"document" | b"iframe" | b"frame"));
        let tag = script(
            self.config,
            &self.site.origin,
            rewrite::family(&self.site.host),
            "",
        );
        let to = self.origin.clone();
        let (text, document) = tokio::task::spawn_blocking(move || {
            let text = if gzip { gunzip(&raw)? } else { raw.to_vec() };
            let text = rewrite::origins(&text, &origins, &to);
            let document = html && navigation.unwrap_or_else(|| rewrite::is_document(&text));
            Some(if document {
                (rewrite::document(&text, &tag), true)
            } else {
                (text, false)
            })
        })
        .await
        .ok()
        .flatten()
        .ok_or(net::Error::Protocol)?;
        for name in [
            header::CONTENT_ENCODING,
            header::CONTENT_LENGTH,
            header::ACCEPT_RANGES,
        ] {
            headers.remove(name);
        }
        if document {
            // Always the newest page: it is looked at right after a deployment.
            headers.remove(header::ETAG);
            headers.remove(header::LAST_MODIFIED);
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
        let mut response = Response::new(Body::from(text));
        *response.status_mut() = status;
        *response.headers_mut() = headers;
        Ok(response)
    }
}

/// The origin a redirect leads to when it only adds or removes `www.`.
fn twin(from: &target::Url, headers: &HeaderMap) -> Option<String> {
    let to = headers.get(header::LOCATION)?.to_str().ok()?;
    let to = target::parse(from.join(to).ok()?.as_str()).ok()?;
    let bare = |h: &str| h.strip_prefix("www.").unwrap_or(h).to_owned();
    let (a, b) = (from.host_str()?, to.host_str()?);
    let same = a != b && bare(a) == bare(b) && to.path() == from.path();
    same.then(|| to.origin().ascii_serialization())
}

fn content_type(headers: &HeaderMap) -> String {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

fn gunzip(raw: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::MultiGzDecoder::new(raw)
        .take(MAX_TEXT as u64 + 1)
        .read_to_end(&mut out)
        .ok()?;
    (out.len() <= MAX_TEXT).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_instance_is_never_part_of_a_site() {
        for own in [
            "bgit.nshub.net",
            "BIGIT-docker.nshub.net",
            "bgit-preview.nshub.net",
            "p7.bgit-preview.nshub.net",
        ] {
            assert!(own_host(own), "{own}");
        }
        for other in ["shop.nshub.net", "nshub.net", "xbgit-preview.nshub.net"] {
            assert!(!own_host(other), "{other}");
        }
    }

    #[test]
    fn hosts_and_cookies_follow_the_configuration() {
        let c = Config::new("bgit-preview.nshub.net", "https://bgit.nshub.net").unwrap();
        assert!(!c.cross_site);
        assert_eq!(c.origin(42), "https://p42.bgit-preview.nshub.net");
        assert_eq!(c.project("P42.bgit-preview.nshub.net"), Some(42));
        for none in [
            "bgit-preview.nshub.net",
            "p.bgit-preview.nshub.net",
            "p042.bgit-preview.nshub.net",
            "p42x.bgit-preview.nshub.net",
            "a.p42.bgit-preview.nshub.net",
            "p42.evil.net",
        ] {
            assert_eq!(c.project(none), None, "{none}");
        }
        // Development: another site in the browser's eyes, with a port.
        let c = Config::new("preview.localhost:3000", "http://localhost:3000").unwrap();
        assert!(c.cross_site);
        assert_eq!(c.origin(1), "http://p1.preview.localhost:3000");
        assert_eq!(c.project("p1.preview.localhost:3000"), Some(1));
        assert_eq!(c.project("p1.preview.localhost"), Some(1));
        for bad in ["", "a/b", "a b"] {
            assert!(Config::new(bad, "https://bgit.nshub.net").is_none());
        }
    }
}
