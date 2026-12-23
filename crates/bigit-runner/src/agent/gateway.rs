//! The credential gateway of an agent job (docs/AI_AGENTS.md §4.2). The AI CLI in the
//! sandbox never holds the operator's provider credential: it gets a base URL pointing
//! here and a random per-task placeholder. The gateway
//!
//! * accepts only requests that present that placeholder (`Authorization: Bearer` or
//!   `x-api-key`), compared in constant time, and only until the runner closes the
//!   gateway (end of the agent step: the placeholder is useless afterwards);
//! * accepts only the provider API paths the CLI needs (Claude Code: `POST /v1/messages`
//!   and `POST /v1/messages/count_tokens`; Codex: `POST /v1/responses`, `GET /v1/models`);
//! * drops every credential header the client sent and adds the real credential;
//! * makes the upstream TLS connection itself, to the provider's fixed host only
//!   (certificate verification on, HTTPS only, redirects never followed), and streams the
//!   answer back unbuffered.
//!
//! It runs in the job's egress-proxy container (`bigit-runner egress-proxy
//! --gateway-listen`), which the runner starts outside the sandbox and feeds the
//! configuration through stdin (never arguments, environment or files, so `docker
//! inspect` shows nothing). Closing stdin closes the gateway. It never logs headers,
//! bodies or the query string, except the usage limits of a Claude plan, which the
//! runner reads back from its output ([`LIMITS_MARKER`]).

use crate::secret::Secret;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bigit_core::ai::PlanLimits;
use futures_util::TryStreamExt;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::Semaphore;

/// The gateway's port in the egress-proxy container (the sandbox reaches it as
/// `http://egress-proxy:8081`).
pub const GATEWAY_PORT: u16 = 8081;
/// Precedes the plan's usage limits, as JSON, on the gateway's standard output.
pub const LIMITS_MARKER: &str = "bigit-plan-limits: ";
/// Largest request body forwarded (the Messages API's own limit is 32 MB).
const MAX_BODY: usize = 32 * 1024 * 1024;
/// Concurrent upstream requests.
const MAX_REQUESTS: usize = 32;

/// The provider an agent task's CLI talks to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// `https://api.anthropic.com` (Claude Code).
    Anthropic,
    /// `https://api.openai.com` (Codex).
    Openai,
    /// The fake agent: authorized requests are answered `503` and nothing is contacted.
    None,
}

impl Provider {
    /// The fixed upstream origin. Never configurable: the CLI cannot choose where the
    /// credential goes.
    fn origin(self) -> Option<&'static str> {
        match self {
            Provider::Anthropic => Some("https://api.anthropic.com"),
            Provider::Openai => Some("https://api.openai.com"),
            Provider::None => None,
        }
    }

    /// Whether `method path?query` is one of the requests the CLI needs.
    pub fn allows(self, method: &Method, path: &str, query: Option<&str>) -> bool {
        let anthropic = *method == Method::POST
            && matches!(path, "/v1/messages" | "/v1/messages/count_tokens")
            && matches!(query, None | Some("beta=true"));
        let openai = (*method == Method::POST && path == "/v1/responses" && query.is_none())
            || (*method == Method::GET
                && path == "/v1/models"
                && query.is_none_or(|q| {
                    q.len() <= 256
                        && q.bytes().all(|b| {
                            b.is_ascii_alphanumeric()
                                || matches!(b, b'=' | b'&' | b'.' | b'_' | b'-')
                        })
                }));
        match self {
            Provider::Anthropic => anthropic,
            Provider::Openai => openai,
            Provider::None => anthropic || openai,
        }
    }
}

/// How the real credential is sent upstream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Inject {
    /// `x-api-key: <credential>` (Anthropic API keys).
    XApiKey,
    /// `Authorization: Bearer <credential>` (Claude Code OAuth tokens, OpenAI API keys).
    Bearer,
}

/// What the runner sends the gateway on stdin (one JSON line).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatewayConfig {
    pub provider: Provider,
    pub inject: Inject,
    /// The per-task placeholder the sandbox holds.
    pub placeholder: Secret,
    /// The real credential (never leaves the gateway except towards `provider`).
    pub credential: Secret,
}

/// A credential that can be put in an HTTP header: printable ASCII without spaces.
pub fn header_safe(value: &str) -> bool {
    (8..=4096).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_graphic())
}

struct Inner {
    cfg: GatewayConfig,
    origin: Option<String>,
    client: reqwest::Client,
    open: AtomicBool,
    slots: Semaphore,
    /// The limits printed last.
    limits: std::sync::Mutex<Option<PlanLimits>>,
}

/// A running gateway's state; [`Gateway::router`] serves it.
#[derive(Clone)]
pub struct Gateway {
    inner: Arc<Inner>,
}

fn client(https_only: bool) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .https_only(https_only)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(15))
        // Streaming answers pause while the model thinks; the CLIs ping well within this.
        .read_timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| format!("cannot build the gateway client: {e}"))
}

impl Gateway {
    pub fn new(cfg: GatewayConfig) -> Result<Gateway, String> {
        if !header_safe(cfg.credential.expose()) || !header_safe(cfg.placeholder.expose()) {
            return Err("the gateway credential is not usable in a header".into());
        }
        let origin = cfg.provider.origin().map(str::to_owned);
        Ok(Gateway::build(cfg, origin, client(true)?))
    }

    /// A gateway towards a local test server (plain HTTP).
    #[cfg(test)]
    fn with_origin(cfg: GatewayConfig, origin: String) -> Gateway {
        Gateway::build(cfg, Some(origin), client(false).unwrap())
    }

    fn build(cfg: GatewayConfig, origin: Option<String>, client: reqwest::Client) -> Gateway {
        Gateway {
            inner: Arc::new(Inner {
                cfg,
                origin,
                client,
                open: AtomicBool::new(true),
                slots: Semaphore::new(MAX_REQUESTS),
                limits: std::sync::Mutex::new(None),
            }),
        }
    }

    /// Stops accepting requests for good (the task ended).
    pub fn close(&self) {
        self.inner.open.store(false, Ordering::Release);
    }

    pub fn router(&self) -> axum::Router {
        axum::Router::new()
            .fallback(handle)
            .with_state(self.clone())
    }
}

/// Constant-time equality (length is not secret: placeholders have a fixed length).
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Whether the request carries the task's placeholder: at least one credential header,
/// and every credential header the client sent is exactly the placeholder.
fn authorized(headers: &HeaderMap, placeholder: &str) -> bool {
    let p = placeholder.as_bytes();
    let mut seen = false;
    for v in headers.get_all(header::AUTHORIZATION) {
        let Some(token) = v.as_bytes().strip_prefix(b"Bearer ") else {
            return false;
        };
        if !same(token, p) {
            return false;
        }
        seen = true;
    }
    for name in ["x-api-key", "api-key"] {
        for v in headers.get_all(name) {
            if !same(v.as_bytes(), p) {
                return false;
            }
            seen = true;
        }
    }
    seen
}

/// Request headers never forwarded: credentials, hop-by-hop, routing and account
/// selection.
fn dropped_request_header(name: &HeaderName) -> bool {
    let n = name.as_str();
    matches!(
        n,
        "host"
            | "authorization"
            | "x-api-key"
            | "api-key"
            | "proxy-authorization"
            | "proxy-connection"
            | "connection"
            | "keep-alive"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "content-length"
            | "cookie"
            | "forwarded"
            | "x-real-ip"
            | "openai-organization"
            | "openai-project"
            | "chatgpt-account-id"
            | "anthropic-workspace-id"
    ) || n.starts_with("x-forwarded-")
}

fn dropped_response_header(name: &HeaderName) -> bool {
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
            | "content-length"
    )
}

/// The usage limits Anthropic reports with every answer to a subscription login
/// (`anthropic-ratelimit-unified-*`); API keys have none.
fn plan_limits(headers: &HeaderMap) -> Option<PlanLimits> {
    let get = |name: &str| {
        headers
            .get(format!("anthropic-ratelimit-unified-{name}"))
            .and_then(|v| v.to_str().ok())
    };
    let share = |name: &str| get(name).and_then(|v| v.parse::<f64>().ok());
    let time = |name: &str| get(name).and_then(|v| v.parse::<i64>().ok());
    let limits = PlanLimits {
        status: get("status").unwrap_or("allowed").to_owned(),
        five_hour_used: share("5h-utilization"),
        five_hour_resets_at: time("5h-reset"),
        seven_day_used: share("7d-utilization"),
        seven_day_resets_at: time("7d-reset"),
    };
    (limits.five_hour_used.is_some() || limits.seven_day_used.is_some()).then_some(limits)
}

fn refuse(status: StatusCode) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain")],
        status.canonical_reason().unwrap_or(""),
    )
        .into_response()
}

async fn handle(State(g): State<Gateway>, req: Request) -> Response {
    let inner = &g.inner;
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let query = req.uri().query().map(str::to_owned);
    if !inner.open.load(Ordering::Acquire) {
        tracing::warn!("gateway request after the task ended refused");
        return refuse(StatusCode::FORBIDDEN);
    }
    if !authorized(req.headers(), inner.cfg.placeholder.expose()) {
        tracing::warn!("gateway request without the task's placeholder refused");
        return refuse(StatusCode::UNAUTHORIZED);
    }
    if !inner.cfg.provider.allows(&method, &path, query.as_deref()) {
        // The path is untrusted: never logged.
        tracing::warn!(method = %method, "gateway request for a path outside the allowlist refused");
        return refuse(StatusCode::FORBIDDEN);
    }
    let Some(origin) = inner.origin.as_deref() else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE);
    };
    let Ok(_slot) = inner.slots.try_acquire() else {
        return refuse(StatusCode::TOO_MANY_REQUESTS);
    };
    let (parts, body) = req.into_parts();
    let Ok(body) = axum::body::to_bytes(body, MAX_BODY).await else {
        return refuse(StatusCode::PAYLOAD_TOO_LARGE);
    };
    let mut url = format!("{origin}{path}");
    if let Some(q) = &query {
        url.push('?');
        url.push_str(q);
    }
    let mut out = inner.client.request(method.clone(), url).body(body);
    for (name, value) in &parts.headers {
        if !dropped_request_header(name) {
            out = out.header(name, value);
        }
    }
    let credential = inner.cfg.credential.expose();
    out = match inner.cfg.inject {
        Inject::XApiKey => out.header("x-api-key", credential),
        Inject::Bearer => out.header(header::AUTHORIZATION, format!("Bearer {credential}")),
    };
    let resp = match out.send().await {
        Ok(r) => r,
        Err(e) => {
            // reqwest errors carry the URL, never headers; the URL is the fixed origin
            // and an allowlisted path.
            tracing::warn!(error = %e.without_url(), "gateway upstream request failed");
            return refuse(StatusCode::BAD_GATEWAY);
        }
    };
    let status = resp.status();
    tracing::info!(method = %method, path = %path, status = status.as_u16(), "gateway request");
    if let Some(limits) = plan_limits(resp.headers())
        && let Ok(mut last) = inner.limits.lock()
        && last.as_ref() != Some(&limits)
    {
        if let Ok(line) = serde_json::to_string(&limits) {
            println!("{LIMITS_MARKER}{line}");
        }
        *last = Some(limits);
    }
    let mut builder = Response::builder().status(status.as_u16());
    for (name, value) in resp.headers() {
        if !dropped_response_header(name) {
            builder = builder.header(name, value);
        }
    }
    let stream = resp.bytes_stream().map_err(std::io::Error::other);
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| refuse(StatusCode::BAD_GATEWAY))
}

/// Reads the configuration line from `input`, serves the gateway on `listener` and
/// closes it when `input` ends.
pub async fn serve_from<R>(listener: tokio::net::TcpListener, input: R) -> Result<(), String>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    use tokio::io::{AsyncBufReadExt, AsyncReadExt};
    let mut reader = tokio::io::BufReader::new(input);
    let mut line = String::new();
    let read = tokio::time::timeout(
        Duration::from_secs(60),
        (&mut reader).take(64 * 1024).read_line(&mut line),
    )
    .await;
    if !matches!(read, Ok(Ok(n)) if n > 0) {
        return Err("no gateway configuration on stdin".into());
    }
    let cfg: GatewayConfig = serde_json::from_str(line.trim())
        .map_err(|_| "invalid gateway configuration".to_owned())?;
    line.clear();
    let gateway = Gateway::new(cfg)?;
    let closer = gateway.clone();
    tokio::spawn(async move {
        // Anything more on stdin is ignored; its end closes the gateway.
        let mut sink = [0u8; 256];
        loop {
            match reader.read(&mut sink).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        closer.close();
        tracing::info!("gateway closed");
    });
    tracing::info!(
        provider = ?gateway.inner.cfg.provider,
        "credential gateway listening"
    );
    axum::serve(listener, gateway.router())
        .await
        .map_err(|e| format!("gateway stopped: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn plan_limits_come_from_the_provider_headers() {
        let mut h = HeaderMap::new();
        assert_eq!(plan_limits(&h), None);
        for (k, v) in [
            ("status", "allowed_warning"),
            ("5h-utilization", "0.42"),
            ("5h-reset", "1798040000"),
            ("7d-utilization", "0.9"),
            ("7d-reset", "soon"),
        ] {
            let name = format!("anthropic-ratelimit-unified-{k}");
            h.insert(HeaderName::try_from(name).unwrap(), v.parse().unwrap());
        }
        let l = plan_limits(&h).unwrap();
        assert_eq!(l.status, "allowed_warning");
        assert_eq!(
            (l.five_hour_used, l.five_hour_resets_at),
            (Some(0.42), Some(1_798_040_000))
        );
        assert_eq!((l.seven_day_used, l.seven_day_resets_at), (Some(0.9), None));
    }

    const REAL: &str = "sk-ant-api03-REALSECRETREALSECRETREALSECRET";
    const PLACEHOLDER: &str = "bigit-placeholder-0123456789abcdef0123456789abcdef";

    fn cfg(provider: Provider, inject: Inject) -> GatewayConfig {
        GatewayConfig {
            provider,
            inject,
            placeholder: Secret::new(PLACEHOLDER),
            credential: Secret::new(REAL),
        }
    }

    /// An upstream that records every raw request head and body and answers 200.
    async fn upstream() -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = log.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        let n = s.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        let text = String::from_utf8_lossy(&buf).to_string();
                        if let Some(end) = text.find("\r\n\r\n") {
                            let len = text[..end]
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length: ")
                                        .and_then(|v| v.trim().parse::<usize>().ok())
                                })
                                .unwrap_or(0);
                            if buf.len() >= end + 4 + len {
                                break;
                            }
                        }
                    }
                    log.lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&buf).into_owned());
                    let body = "event: message_stop\ndata: {}\n\n";
                    let _ = s
                        .write_all(
                            format!(
                                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nset-cookie: a=b\r\ncontent-length: {}\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        )
                        .await;
                });
            }
        });
        (format!("http://{addr}"), seen)
    }

    async fn serve(g: &Gateway) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = g.router();
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        format!("http://{addr}")
    }

    fn http() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    #[tokio::test]
    async fn injects_the_credential_and_never_forwards_the_placeholder() {
        let (origin, seen) = upstream().await;
        let g = Gateway::with_origin(cfg(Provider::Anthropic, Inject::XApiKey), origin);
        let base = serve(&g).await;
        let resp = http()
            .post(format!("{base}/v1/messages?beta=true"))
            .header("authorization", format!("Bearer {PLACEHOLDER}"))
            .header("anthropic-version", "2023-06-01")
            .header("anthropic-beta", "oauth-2025-04-20,x")
            .header("x-forwarded-for", "1.2.3.4")
            .header("anthropic-workspace-id", "attacker")
            .header("cookie", "c=d")
            .body(r#"{"model":"m","messages":[]}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        assert!(resp.headers().get("set-cookie").is_none());
        assert!(resp.text().await.unwrap().contains("message_stop"));
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        let req = seen[0].to_ascii_lowercase();
        assert!(
            req.starts_with("post /v1/messages?beta=true http/1.1"),
            "{req}"
        );
        assert!(
            seen[0].contains(&format!("x-api-key: {REAL}")),
            "{}",
            seen[0]
        );
        assert!(!seen[0].contains(PLACEHOLDER), "{}", seen[0]);
        assert!(!req.contains("authorization:"), "{req}");
        assert!(req.contains("anthropic-beta: oauth-2025-04-20,x"));
        assert!(req.contains("anthropic-version: 2023-06-01"));
        assert!(
            !req.contains("x-forwarded-for")
                && !req.contains("cookie")
                && !req.contains("attacker")
        );
        assert!(req.contains(r#"{"model":"m","messages":[]}"#));

        // Bearer injection (OAuth token, OpenAI key), placeholder sent as x-api-key.
        let (origin, seen) = upstream().await;
        let g = Gateway::with_origin(cfg(Provider::Openai, Inject::Bearer), origin);
        let base = serve(&g).await;
        let resp = http()
            .post(format!("{base}/v1/responses"))
            .header("x-api-key", PLACEHOLDER)
            .header("openai-organization", "org-attacker")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let seen = seen.lock().unwrap().clone();
        assert!(
            seen[0].contains(&format!("authorization: Bearer {REAL}")),
            "{}",
            seen[0]
        );
        assert!(!seen[0].contains(PLACEHOLDER) && !seen[0].contains("org-attacker"));
    }

    #[tokio::test]
    async fn refuses_wrong_placeholders_paths_and_requests_after_the_end() {
        let (origin, seen) = upstream().await;
        let g = Gateway::with_origin(cfg(Provider::Anthropic, Inject::XApiKey), origin);
        let base = serve(&g).await;
        let other_task = "bigit-placeholder-ffffffffffffffffffffffffffffffff";
        let send = |path: &str, auth: Vec<(&'static str, String)>, method: Method| {
            let mut r = http().request(method, format!("{base}{path}")).body("{}");
            for (k, v) in auth {
                r = r.header(k, v);
            }
            r.send()
        };
        let ok = || vec![("authorization", format!("Bearer {PLACEHOLDER}"))];
        for (auth, expect) in [
            (vec![], 401),
            (vec![("authorization", format!("Bearer {other_task}"))], 401),
            (vec![("authorization", format!("Bearer {REAL}"))], 401),
            (vec![("authorization", PLACEHOLDER.to_owned())], 401),
            (vec![("x-api-key", other_task.to_owned())], 401),
            // The right placeholder with an attacker's own key next to it.
            (
                vec![
                    ("authorization", format!("Bearer {PLACEHOLDER}")),
                    ("x-api-key", "sk-ant-attacker-key-000000000".to_owned()),
                ],
                401,
            ),
        ] {
            let r = send("/v1/messages", auth, Method::POST).await.unwrap();
            assert_eq!(r.status(), expect);
        }
        for (path, method) in [
            ("/v1/messages/batches", Method::POST),
            ("/v1/files", Method::POST),
            ("/v1/models", Method::GET),
            ("/api/hello", Method::HEAD),
            ("/v1/messages", Method::GET),
            ("/v1/messages?beta=true&x=1", Method::POST),
            ("/v1/responses", Method::POST),
            ("//evil.example/v1/messages", Method::POST),
            ("/v1/messages/../files", Method::POST),
        ] {
            let r = send(path, ok(), method.clone()).await.unwrap();
            assert_eq!(r.status(), 403, "{method} {path}");
        }
        assert!(
            seen.lock().unwrap().is_empty(),
            "nothing reached the provider"
        );
        let r = send("/v1/messages/count_tokens", ok(), Method::POST)
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        g.close();
        let r = send("/v1/messages", ok(), Method::POST).await.unwrap();
        assert_eq!(r.status(), 403);
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn fake_provider_contacts_nothing() {
        let g = Gateway::new(cfg(Provider::None, Inject::Bearer)).unwrap();
        let base = serve(&g).await;
        let r = http()
            .post(format!("{base}/v1/messages"))
            .header("authorization", format!("Bearer {PLACEHOLDER}"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 503);
        assert!(
            Gateway::new(GatewayConfig {
                credential: Secret::new("has space in it"),
                ..cfg(Provider::Anthropic, Inject::XApiKey)
            })
            .is_err()
        );
    }

    /// The configuration comes from stdin, and the end of stdin closes the gateway.
    #[tokio::test]
    async fn stdin_configures_and_its_end_closes() {
        let (mut writer, reader) = tokio::io::duplex(4096);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve_from(listener, reader));
        let mut line = serde_json::to_vec(&cfg(Provider::None, Inject::Bearer)).unwrap();
        line.push(b'\n');
        writer.write_all(&line).await.unwrap();
        let call = || {
            http()
                .post(format!("http://{addr}/v1/messages"))
                .header("authorization", format!("Bearer {PLACEHOLDER}"))
                .send()
        };
        let mut status = 0;
        for _ in 0..50 {
            if let Ok(r) = call().await {
                status = r.status().as_u16();
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(status, 503, "open while stdin is open");
        drop(writer);
        let mut closed = false;
        for _ in 0..50 {
            if call().await.unwrap().status() == 403 {
                closed = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(closed, "closed once stdin ended");
    }

    /// Nothing the gateway logs contains the credential, the placeholder or a header.
    #[test]
    fn logs_hold_no_secrets() {
        use tracing_subscriber::Layer;
        use tracing_subscriber::layer::SubscriberExt;
        #[derive(Clone, Default)]
        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Buf {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let buf = Buf::default();
        let sink = buf.clone();
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_writer(move || sink.clone())
                .with_ansi(false)
                .with_filter(tracing_subscriber::filter::LevelFilter::TRACE),
        );
        let _guard = tracing::subscriber::set_default(subscriber);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (origin, _) = upstream().await;
            let g = Gateway::with_origin(cfg(Provider::Anthropic, Inject::Bearer), origin);
            let base = serve(&g).await;
            for (path, auth) in [
                ("/v1/messages", format!("Bearer {PLACEHOLDER}")),
                (
                    "/v1/messages?secret=in-the-query",
                    format!("Bearer {PLACEHOLDER}"),
                ),
                (
                    "/v1/files/sk-ant-in-the-path",
                    format!("Bearer {PLACEHOLDER}"),
                ),
                ("/v1/messages", format!("Bearer {REAL}")),
            ] {
                let _ = http()
                    .post(format!("{base}{path}"))
                    .header("authorization", auth)
                    .header("x-custom", "header-value-marker")
                    .body("body-marker")
                    .send()
                    .await;
            }
            // A dead upstream (the error path logs too).
            let g = Gateway::with_origin(
                cfg(Provider::Anthropic, Inject::Bearer),
                "http://127.0.0.1:9".into(),
            );
            let base = serve(&g).await;
            let _ = http()
                .post(format!("{base}/v1/messages"))
                .header("authorization", format!("Bearer {PLACEHOLDER}"))
                .send()
                .await;
        });
        let logs = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert!(logs.contains("gateway request"), "{logs}");
        for secret in [
            REAL,
            PLACEHOLDER,
            "in-the-query",
            "sk-ant-in-the-path",
            "header-value-marker",
            "body-marker",
        ] {
            assert!(!logs.contains(secret), "{secret} in logs: {logs}");
        }
    }

    #[test]
    fn allowlists() {
        use Provider::{Anthropic, Openai};
        assert!(Anthropic.allows(&Method::POST, "/v1/messages", None));
        assert!(Anthropic.allows(&Method::POST, "/v1/messages", Some("beta=true")));
        assert!(Anthropic.allows(
            &Method::POST,
            "/v1/messages/count_tokens",
            Some("beta=true")
        ));
        assert!(!Anthropic.allows(&Method::POST, "/v1/responses", None));
        assert!(Openai.allows(&Method::POST, "/v1/responses", None));
        assert!(Openai.allows(&Method::GET, "/v1/models", Some("client_version=0.1.0")));
        assert!(!Openai.allows(&Method::GET, "/v1/models", Some("a=%2F")));
        assert!(!Openai.allows(&Method::POST, "/v1/messages", None));
        assert!(!Openai.allows(&Method::DELETE, "/v1/responses", None));
        assert!(header_safe(PLACEHOLDER) && !header_safe("short") && !header_safe("a b c d e f g"));
    }
}
