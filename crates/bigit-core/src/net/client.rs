//! `SafeClient`: the only outbound HTTP(S) client (SECURITY.md §4, "SSRF").
//!
//! For every hop it validates the URL, resolves the host itself, refuses the request if
//! any resolved address is not public unicast (unless the administrator's allowlist names
//! it), and then connects to the vetted address, so a second DNS answer can never change
//! the destination (no rebinding window). TLS uses rustls with the Mozilla roots and the
//! original host name for SNI and certificate checks. Redirects are followed manually (at
//! most 5) and every hop is checked again; credentials are dropped when the origin
//! changes. No proxy settings are read from the environment. Every response is read up to
//! a byte limit and the whole exchange runs under one deadline.
use super::{
    addr,
    allow::Allowlist,
    target::{self, Url, UrlError},
};
use bytes::{Bytes, BytesMut};
use http::{HeaderMap, HeaderName, HeaderValue, Method, header};
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use std::{
    future::Future,
    io,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{
        self, ClientConfig, RootCertStore,
        pki_types::{CertificateDer, ServerName, pem::PemObject},
    },
};

/// Name resolution, replaceable in tests (DNS rebinding, names that resolve to loopback).
pub trait Resolve: Send + Sync + 'static {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> Pin<Box<dyn Future<Output = io::Result<Vec<IpAddr>>> + Send + 'a>>;
}

/// The operating system resolver.
pub struct SystemResolver;

impl Resolve for SystemResolver {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> Pin<Box<dyn Future<Output = io::Result<Vec<IpAddr>>> + Send + 'a>> {
        Box::pin(async move {
            Ok(tokio::net::lookup_host((host, port))
                .await?
                .map(|a| a.ip())
                .collect())
        })
    }
}

#[derive(Clone, Debug)]
pub struct Limits {
    /// DNS resolution and TCP connect, per attempt.
    pub connect_timeout: Duration,
    /// The whole exchange, including redirects and reading the body.
    pub timeout: Duration,
    /// Bytes of response body kept; the rest is not read.
    pub max_response_bytes: usize,
    pub max_redirects: u8,
    /// Response headers kept (each value cut at 1 KiB).
    pub max_headers: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(5),
            timeout: Duration::from_secs(10),
            max_response_bytes: 64 * 1024,
            max_redirects: 5,
            max_headers: 50,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Url(UrlError),
    #[error("destination blocked: {0}")]
    Blocked(&'static str),
    #[error("name resolution failed")]
    Dns,
    #[error("connection failed")]
    Connect,
    #[error("TLS handshake failed")]
    Tls,
    #[error("timed out")]
    Timeout,
    #[error("too many redirects")]
    Redirects,
    #[error("invalid HTTP exchange")]
    Protocol,
}

impl Error {
    /// A stable, secret-free classification for delivery logs.
    pub fn class(&self) -> &'static str {
        match self {
            Self::Url(e) => e.class(),
            Self::Blocked(_) => "blocked",
            Self::Dns => "dns",
            Self::Connect => "connect",
            Self::Tls => "tls",
            Self::Timeout => "timeout",
            Self::Redirects => "too_many_redirects",
            Self::Protocol => "protocol",
        }
    }
}

pub struct Request {
    pub method: Method,
    pub url: Url,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Request {
    pub fn post(url: Url, body: impl Into<Bytes>) -> Self {
        Self {
            method: Method::POST,
            url,
            headers: HeaderMap::new(),
            body: body.into(),
        }
    }

    /// Adds a header. Names and values are validated by `http` (no CR, LF or NUL).
    pub fn header(mut self, name: &str, value: &str) -> Result<Self, Error> {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| Error::Protocol)?;
        let value = HeaderValue::from_str(value).map_err(|_| Error::Protocol)?;
        self.headers.append(name, value);
        Ok(self)
    }
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Bytes,
    /// The body was longer than the limit.
    pub truncated: bool,
    /// The URL that answered (after redirects).
    pub url: Url,
    /// The address that answered.
    pub remote: SocketAddr,
}

#[derive(Clone)]
pub struct SafeClient {
    allow: Arc<Allowlist>,
    resolver: Arc<dyn Resolve>,
    tls: TlsConnector,
    limits: Limits,
    user_agent: HeaderValue,
}

fn tls_config(extra_roots: &[u8]) -> Result<ClientConfig, Error> {
    let mut roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for cert in CertificateDer::pem_slice_iter(extra_roots) {
        roots
            .add(cert.map_err(|_| Error::Tls)?)
            .map_err(|_| Error::Tls)?;
    }
    // ring, like the mail client: pure Rust plus ring's own assembly, no C toolchain for
    // aws-lc. TLS 1.3 with X25519 key exchange; no post-quantum hybrid yet.
    #[expect(
        deprecated,
        reason = "rustls deprecates ring for lacking post-quantum key exchange"
    )]
    let provider = rustls::crypto::ring::default_provider();
    let mut config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|_| Error::Tls)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}

/// A response whose body is read while it arrives.
pub struct Streamed {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: StreamedBody,
    /// The address that answered.
    pub remote: SocketAddr,
}

/// Ends the task that drives a connection when its response is dropped.
struct Driver(tokio::task::JoinHandle<()>);
impl Drop for Driver {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub struct StreamedBody {
    incoming: hyper::body::Incoming,
    _driver: Driver,
    deadline: Pin<Box<tokio::time::Sleep>>,
}

impl hyper::body::Body for StreamedBody {
    type Data = Bytes;
    type Error = Error;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, Error>>> {
        use std::task::Poll;
        if self.deadline.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Some(Err(Error::Timeout)));
        }
        Pin::new(&mut self.incoming)
            .poll_frame(cx)
            .map(|frame| frame.map(|f| f.map_err(|_| Error::Protocol)))
    }
    fn is_end_stream(&self) -> bool {
        self.incoming.is_end_stream()
    }
    fn size_hint(&self) -> hyper::body::SizeHint {
        self.incoming.size_hint()
    }
}

/// The HTTP/1.1 request on the wire: the URL's authority as `Host`, `agent`, and the
/// request's other headers.
fn outgoing(request: &Request, agent: &HeaderValue) -> Result<hyper::Request<Full<Bytes>>, Error> {
    let url = &request.url;
    let host = url.host_str().ok_or(Error::Url(UrlError::Invalid))?;
    let authority = match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_owned(),
    };
    let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
    let mut builder = hyper::Request::builder()
        .method(request.method.clone())
        .uri(path)
        .header(header::HOST, authority)
        .header(header::USER_AGENT, agent.clone());
    for (name, value) in &request.headers {
        if name != header::HOST && name != header::USER_AGENT {
            builder = builder.header(name, value);
        }
    }
    builder
        .body(Full::new(request.body.clone()))
        .map_err(|_| Error::Protocol)
}

async fn begin<S>(
    io: S,
    request: hyper::Request<Full<Bytes>>,
) -> Result<(hyper::Response<hyper::body::Incoming>, Driver), Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, connection) = http1::handshake(TokioIo::new(io))
        .await
        .map_err(|_| Error::Protocol)?;
    let driver = Driver(tokio::spawn(async move {
        let _ = connection.await;
    }));
    let response = sender
        .send_request(request)
        .await
        .map_err(|_| Error::Protocol)?;
    Ok((response, driver))
}

impl SafeClient {
    /// A client with the public Mozilla roots plus `extra_roots` (PEM, may be empty).
    pub fn new(allow: Allowlist, limits: Limits, extra_roots: &[u8]) -> Result<Self, Error> {
        Ok(Self {
            allow: Arc::new(allow),
            resolver: Arc::new(SystemResolver),
            tls: TlsConnector::from(Arc::new(tls_config(extra_roots)?)),
            limits,
            user_agent: HeaderValue::from_static(concat!("BiGit/", env!("CARGO_PKG_VERSION"))),
        })
    }

    /// The same client with another allowlist (cheap: the TLS configuration is shared).
    pub fn with_allowlist(&self, allow: Allowlist) -> Self {
        Self {
            allow: Arc::new(allow),
            ..self.clone()
        }
    }

    /// The same client with another resolver (tests).
    pub fn with_resolver(&self, resolver: Arc<dyn Resolve>) -> Self {
        Self {
            resolver,
            ..self.clone()
        }
    }

    pub fn with_user_agent(&self, agent: &'static str) -> Self {
        Self {
            user_agent: HeaderValue::from_static(agent),
            ..self.clone()
        }
    }

    pub fn allowlist(&self) -> &Allowlist {
        &self.allow
    }

    pub async fn send(&self, request: Request) -> Result<Response, Error> {
        match tokio::time::timeout(self.limits.timeout, self.follow(request)).await {
            Ok(result) => result,
            Err(_) => Err(Error::Timeout),
        }
    }

    async fn follow(&self, mut request: Request) -> Result<Response, Error> {
        let mut hops = 0u8;
        loop {
            let (response, location) = self.once(&request).await?;
            let redirect = matches!(response.status, 301 | 302 | 303 | 307 | 308);
            let Some(location) = location.filter(|_| redirect && self.limits.max_redirects > 0)
            else {
                return Ok(response);
            };
            if hops == self.limits.max_redirects {
                return Err(Error::Redirects);
            }
            hops += 1;
            let joined = request
                .url
                .join(&location)
                .map_err(|_| Error::Url(UrlError::Invalid))?;
            let next = target::parse(joined.as_str()).map_err(Error::Url)?;
            if next.origin() != request.url.origin() {
                for name in [
                    header::AUTHORIZATION,
                    header::COOKIE,
                    header::PROXY_AUTHORIZATION,
                ] {
                    request.headers.remove(name);
                }
            }
            if response.status == 303
                || (matches!(response.status, 301 | 302) && request.method == Method::POST)
            {
                request.method = Method::GET;
                request.body = Bytes::new();
                request.headers.remove(header::CONTENT_TYPE);
            }
            request.url = next;
        }
    }

    /// Resolve and vet `url` exactly as a request would, without sending anything: the
    /// port and the addresses a subprocess that cannot use this client (`git` for mirrors
    /// and imports) must be pinned to. The caller must also forbid redirects there.
    pub async fn vet(&self, url: &Url) -> Result<(u16, Vec<IpAddr>), Error> {
        let check = async {
            target::precheck(url, &self.allow).map_err(Error::Url)?;
            let port = url
                .port_or_known_default()
                .ok_or(Error::Url(UrlError::Invalid))?;
            Ok((port, self.destinations(url, port).await?))
        };
        match tokio::time::timeout(self.limits.timeout, check).await {
            Ok(result) => result,
            Err(_) => Err(Error::Timeout),
        }
    }

    /// Resolve and vet every address of the URL's host.
    async fn destinations(&self, url: &Url, port: u16) -> Result<Vec<IpAddr>, Error> {
        let host = url.host_str().ok_or(Error::Url(UrlError::Invalid))?;
        let literal = target::literal(url);
        let addresses = match literal {
            Some(ip) => vec![ip],
            None => {
                let lookup = self.resolver.resolve(host, port);
                match tokio::time::timeout(self.limits.connect_timeout, lookup).await {
                    Ok(Ok(list)) if !list.is_empty() => list,
                    Ok(_) => return Err(Error::Dns),
                    Err(_) => return Err(Error::Timeout),
                }
            }
        };
        let name = literal.is_none().then_some(host);
        for ip in &addresses {
            let listed = self.allow.allows(name, *ip, port);
            match addr::classify(*ip) {
                Some(b) if b.always() || !listed => return Err(Error::Blocked(b.as_str())),
                _ => {}
            }
            if !listed && url.scheme() != "https" {
                return Err(Error::Blocked("plain_http"));
            }
            if !listed && !target::default_port_allowed(port) {
                return Err(Error::Blocked("port"));
            }
        }
        Ok(addresses)
    }

    /// Sends one request and returns its response as soon as the headers are there, with
    /// the body still to be read. No redirect is followed and no response header is cut or
    /// dropped. The checks of the destination are those of [`Self::send`]; the client's
    /// timeout covers the time to the headers, `body_time` the reading of the body. A
    /// `User-Agent` of the request wins over the client's.
    pub async fn open(&self, request: Request, body_time: Duration) -> Result<Streamed, Error> {
        let answer = async {
            let url = &request.url;
            let (stream, remote) = self.connect(url).await?;
            let agent = request
                .headers
                .get(header::USER_AGENT)
                .unwrap_or(&self.user_agent);
            let outgoing = outgoing(&request, agent)?;
            let (response, driver) = if url.scheme() == "https" {
                begin(self.secure(url, stream).await?, outgoing).await?
            } else {
                begin(stream, outgoing).await?
            };
            let (parts, incoming) = response.into_parts();
            Ok(Streamed {
                status: parts.status.as_u16(),
                headers: parts.headers,
                body: StreamedBody {
                    incoming,
                    _driver: driver,
                    deadline: Box::pin(tokio::time::sleep(body_time)),
                },
                remote,
            })
        };
        match tokio::time::timeout(self.limits.timeout, answer).await {
            Ok(result) => result,
            Err(_) => Err(Error::Timeout),
        }
    }

    /// Vets the URL and its addresses and connects to one of them.
    async fn connect(&self, url: &Url) -> Result<(TcpStream, SocketAddr), Error> {
        target::precheck(url, &self.allow).map_err(Error::Url)?;
        let port = url
            .port_or_known_default()
            .ok_or(Error::Url(UrlError::Invalid))?;
        for ip in self.destinations(url, port).await? {
            let remote = SocketAddr::new(ip, port);
            let attempt = TcpStream::connect(remote);
            if let Ok(Ok(stream)) = tokio::time::timeout(self.limits.connect_timeout, attempt).await
            {
                let _ = stream.set_nodelay(true);
                return Ok((stream, remote));
            }
        }
        Err(Error::Connect)
    }

    async fn secure(
        &self,
        url: &Url,
        stream: TcpStream,
    ) -> Result<tokio_rustls::client::TlsStream<TcpStream>, Error> {
        let host = url.host_str().ok_or(Error::Url(UrlError::Invalid))?;
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let name = ServerName::try_from(bare.to_owned()).map_err(|_| Error::Tls)?;
        self.tls.connect(name, stream).await.map_err(|_| Error::Tls)
    }

    async fn once(&self, request: &Request) -> Result<(Response, Option<String>), Error> {
        let url = &request.url;
        let (stream, remote) = self.connect(url).await?;
        let (status, headers, body, truncated, location) = if url.scheme() == "https" {
            let tls = self.secure(url, stream).await?;
            self.exchange(tls, request).await?
        } else {
            self.exchange(stream, request).await?
        };
        Ok((
            Response {
                status,
                headers,
                body,
                truncated,
                url: url.clone(),
                remote,
            },
            location,
        ))
    }

    #[allow(clippy::type_complexity)]
    async fn exchange<S>(
        &self,
        io: S,
        request: &Request,
    ) -> Result<(u16, Vec<(String, String)>, Bytes, bool, Option<String>), Error>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (mut sender, connection) = http1::handshake(TokioIo::new(io))
            .await
            .map_err(|_| Error::Protocol)?;
        let driver = tokio::spawn(async move {
            let _ = connection.await;
        });
        let result = async {
            let response = sender
                .send_request(outgoing(request, &self.user_agent)?)
                .await
                .map_err(|_| Error::Protocol)?;
            let (parts, mut body) = response.into_parts();
            let mut kept = Vec::new();
            for (name, value) in parts.headers.iter().take(self.limits.max_headers) {
                let text = String::from_utf8_lossy(value.as_bytes());
                kept.push((
                    name.as_str().to_owned(),
                    text.chars().take(1024).collect::<String>(),
                ));
            }
            let location = parts
                .headers
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let max = self.limits.max_response_bytes;
            let mut buffer = BytesMut::new();
            let mut truncated = false;
            while let Some(frame) = body.frame().await {
                let Ok(data) = frame.map_err(|_| Error::Protocol)?.into_data() else {
                    continue;
                };
                let room = max - buffer.len();
                if data.len() > room {
                    buffer.extend_from_slice(&data[..room]);
                    truncated = true;
                    break;
                }
                buffer.extend_from_slice(&data);
            }
            Ok((
                parts.status.as_u16(),
                kept,
                buffer.freeze(),
                truncated,
                location,
            ))
        }
        .await;
        // The connection is never reused: the next request vets its destination again.
        driver.abort();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        sync::mpsc,
    };

    /// A tiny HTTP/1.1 server: `reply` maps the request head to raw response bytes
    /// (`None` keeps the connection open without answering). Each request head is sent
    /// to the returned channel.
    async fn server(
        reply: impl Fn(&str) -> Option<Vec<u8>> + Send + Sync + 'static,
    ) -> (u16, mpsc::UnboundedReceiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::unbounded_channel();
        let reply = Arc::new(reply);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let tx = tx.clone();
                let reply = reply.clone();
                tokio::spawn(async move {
                    let mut data = Vec::new();
                    let mut buf = [0u8; 4096];
                    while !data.windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => data.extend_from_slice(&buf[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&data).into_owned();
                    let _ = tx.send(head.clone());
                    match reply(&head) {
                        Some(bytes) => {
                            let _ = socket.write_all(&bytes).await;
                            let _ = socket.shutdown().await;
                        }
                        None => tokio::time::sleep(Duration::from_secs(30)).await,
                    }
                });
            }
        });
        (port, rx)
    }

    fn ok_body(body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nx-test: yes\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn client(allow: &[&str]) -> SafeClient {
        SafeClient::new(
            Allowlist::parse(allow.iter().copied()).unwrap(),
            Limits {
                timeout: Duration::from_secs(3),
                ..Limits::default()
            },
            &[],
        )
        .unwrap()
    }

    fn post(url: &str) -> Request {
        Request::post(target::parse(url).unwrap(), "{}")
            .header("content-type", "application/json")
            .unwrap()
    }

    /// Resolves every name through a table; counts lookups.
    struct Table {
        answers: Mutex<Vec<Vec<IpAddr>>>,
        calls: AtomicUsize,
    }
    impl Resolve for Table {
        fn resolve<'a>(
            &'a self,
            _host: &'a str,
            _port: u16,
        ) -> Pin<Box<dyn Future<Output = io::Result<Vec<IpAddr>>> + Send + 'a>> {
            Box::pin(async move {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                let answers = self.answers.lock().unwrap();
                Ok(answers[n.min(answers.len() - 1)].clone())
            })
        }
    }
    fn table(answers: &[&[&str]]) -> Arc<Table> {
        Arc::new(Table {
            answers: Mutex::new(
                answers
                    .iter()
                    .map(|a| a.iter().map(|s| s.parse().unwrap()).collect())
                    .collect(),
            ),
            calls: AtomicUsize::new(0),
        })
    }

    async fn silent(rx: &mut mpsc::UnboundedReceiver<String>) -> bool {
        tokio::time::timeout(Duration::from_millis(200), rx.recv())
            .await
            .is_err()
    }

    #[tokio::test]
    async fn loopback_is_blocked_unless_allowlisted() {
        let (port, mut rx) = server(|_| Some(ok_body("hello"))).await;
        let url = format!("http://127.0.0.1:{port}/hook?x=1");
        let err = client(&[]).send(post(&url)).await.unwrap_err();
        assert_eq!(err.class(), "blocked");
        assert!(silent(&mut rx).await, "no request may leave");

        let allowed = client(&[&format!("127.0.0.1:{port}")]);
        let res = allowed.send(post(&url)).await.unwrap();
        assert_eq!(res.status, 200);
        assert_eq!(&res.body[..], b"hello");
        assert!(!res.truncated);
        assert!(res.headers.iter().any(|(k, v)| k == "x-test" && v == "yes"));
        let head = rx.recv().await.unwrap();
        assert!(head.starts_with("POST /hook?x=1 HTTP/1.1\r\n"), "{head}");
        assert!(
            head.to_ascii_lowercase()
                .contains(&format!("host: 127.0.0.1:{port}"))
        );
        // The allowlist entry is per port.
        let other = client(&["127.0.0.1:1"]);
        assert_eq!(other.send(post(&url)).await.unwrap_err().class(), "blocked");
    }

    #[tokio::test]
    async fn names_resolving_to_internal_addresses_are_blocked() {
        let (port, mut rx) = server(|_| Some(ok_body("x"))).await;
        for answers in [
            &["127.0.0.1"][..],
            &["::1"],
            &["::ffff:127.0.0.1"],
            &["169.254.169.254"],
            &["10.1.2.3"],
            // One bad address in the answer refuses the whole name.
            &["93.184.216.34", "127.0.0.1"],
        ] {
            let c = client(&[]).with_resolver(table(&[answers]));
            let err = c
                .send(post(&format!("https://hooks.example.com:{port}/")))
                .await
                .unwrap_err();
            assert!(matches!(err, Error::Blocked(_)), "{answers:?}: {err:?}");
        }
        assert!(silent(&mut rx).await);
        // Name allowlisted: its internal addresses are reachable, plain HTTP too.
        let c = client(&["hooks.internal"]).with_resolver(table(&[&["127.0.0.1"]]));
        let res = c
            .send(post(&format!("http://hooks.internal:{port}/")))
            .await
            .unwrap();
        assert_eq!(res.status, 200);
    }

    #[tokio::test]
    async fn the_vetted_address_is_the_one_connected_to() {
        let (port, mut rx) = server(|_| Some(ok_body("pinned"))).await;
        // DNS rebinding: the first answer passes the check, every later answer points at
        // the metadata service. One lookup per request, and the connection goes to the
        // address that was checked.
        let dns = table(&[&["127.0.0.1"], &["169.254.169.254"]]);
        let c = client(&[&format!("127.0.0.1:{port}")]).with_resolver(dns.clone());
        let url = format!("http://rebind.example.com:{port}/");
        let res = c.send(post(&url)).await.unwrap();
        assert_eq!(&res.body[..], b"pinned");
        assert_eq!(res.remote, SocketAddr::from(([127, 0, 0, 1], port)));
        assert_eq!(dns.calls.load(Ordering::SeqCst), 1);
        assert!(rx.recv().await.is_some());
        let err = c.send(post(&url)).await.unwrap_err();
        assert!(matches!(err, Error::Blocked("link_local")), "{err:?}");
        assert_eq!(dns.calls.load(Ordering::SeqCst), 2);
        assert!(silent(&mut rx).await);
    }

    #[tokio::test]
    async fn redirects_are_checked_on_every_hop() {
        let (port, mut rx) = server(|head| {
            let to = if head.starts_with("POST /meta") {
                "http://169.254.169.254/latest/meta-data/"
            } else if head.starts_with("POST /loop") {
                "/loop"
            } else if head.starts_with("POST /local-name") {
                "http://localhost/"
            } else if head.starts_with("POST /alt") {
                "http://0x7f.1/"
            } else {
                return Some(ok_body("done"));
            };
            Some(
                format!(
                    "HTTP/1.1 307 Temporary Redirect\r\nlocation: {to}\r\ncontent-length: 0\r\n\r\n"
                )
                .into_bytes(),
            )
        })
        .await;
        let c = client(&[&format!("127.0.0.1:{port}")]);
        for path in ["meta", "local-name"] {
            let err = c
                .send(post(&format!("http://127.0.0.1:{port}/{path}")))
                .await
                .unwrap_err();
            assert_eq!(err.class(), "blocked", "{path}: {err:?}");
            assert!(rx.recv().await.unwrap().starts_with("POST /"));
        }
        // `0x7f.1` is normalised by URL joining and then checked as 127.0.0.1 on port 80.
        let err = c
            .send(post(&format!("http://127.0.0.1:{port}/alt")))
            .await
            .unwrap_err();
        assert_eq!(err.class(), "blocked", "{err:?}");
        let err = c
            .send(post(&format!("http://127.0.0.1:{port}/loop")))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Redirects), "{err:?}");
        while rx.try_recv().is_ok() {}
        assert!(silent(&mut rx).await);
    }

    #[tokio::test]
    async fn credentials_do_not_follow_a_redirect_to_another_origin() {
        let (b_port, mut b_rx) = server(|_| Some(ok_body("b"))).await;
        let (a_port, _a_rx) = server(move |_| {
            Some(
                format!(
                    "HTTP/1.1 308 Permanent Redirect\r\nlocation: http://127.0.0.1:{b_port}/b\r\ncontent-length: 0\r\n\r\n"
                )
                .into_bytes(),
            )
        })
        .await;
        let c = client(&[
            &format!("127.0.0.1:{a_port}"),
            &format!("127.0.0.1:{b_port}"),
        ]);
        let req = post(&format!("http://127.0.0.1:{a_port}/a"))
            .header("authorization", "Bearer secret")
            .unwrap();
        let res = c.send(req).await.unwrap();
        assert_eq!(&res.body[..], b"b");
        let head = b_rx.recv().await.unwrap().to_ascii_lowercase();
        assert!(head.starts_with("post /b "), "{head}");
        assert!(!head.contains("authorization"), "{head}");
    }

    #[tokio::test]
    async fn bodies_are_capped_and_slow_servers_time_out() {
        let big = "x".repeat(1 << 20);
        let (port, _rx) = server(move |head| {
            if head.starts_with("POST /slow") {
                None
            } else {
                Some(ok_body(&big))
            }
        })
        .await;
        let c = SafeClient::new(
            Allowlist::parse([format!("127.0.0.1:{port}").as_str()]).unwrap(),
            Limits {
                timeout: Duration::from_millis(500),
                max_response_bytes: 1024,
                ..Limits::default()
            },
            &[],
        )
        .unwrap();
        let res = c
            .send(post(&format!("http://127.0.0.1:{port}/big")))
            .await
            .unwrap();
        assert_eq!(res.body.len(), 1024);
        assert!(res.truncated);
        let err = c
            .send(post(&format!("http://127.0.0.1:{port}/slow")))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Timeout), "{err:?}");
        // TLS to a plain HTTP server fails the handshake.
        let err = c
            .send(post(&format!("https://127.0.0.1:{port}/")))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Tls | Error::Timeout), "{err:?}");
    }

    #[tokio::test]
    async fn vetting_applies_the_request_rules_without_sending() {
        let url = |s: &str| target::parse(s).unwrap();
        // A name resolving to loopback, a metadata literal, plain HTTP: all refused.
        let c = client(&[]).with_resolver(table(&[&["127.0.0.1"]]));
        for raw in [
            "https://git.example.com/a.git",
            "https://169.254.169.254/a.git",
            "http://93.184.216.34/a.git",
        ] {
            assert_eq!(
                c.vet(&url(raw)).await.unwrap_err().class(),
                "blocked",
                "{raw}"
            );
        }
        // A public answer is returned for pinning, with the default port.
        let c = client(&[]).with_resolver(table(&[&["93.184.216.34"]]));
        let (port, addrs) = c.vet(&url("https://git.example.com/a.git")).await.unwrap();
        assert_eq!(port, 443);
        assert_eq!(addrs, vec!["93.184.216.34".parse::<IpAddr>().unwrap()]);
        // An allowlisted internal destination may be pinned.
        let c = client(&["git.internal"]).with_resolver(table(&[&["10.0.0.7"]]));
        let (port, addrs) = c.vet(&url("http://git.internal:8080/a.git")).await.unwrap();
        assert_eq!((port, addrs.len()), (8080, 1));
    }

    #[tokio::test]
    async fn header_injection_and_unsafe_urls_are_refused() {
        let req = post("https://example.com/");
        assert!(req.header("x-a", "b\r\nhost: evil").is_err());
        let req = post("https://example.com/");
        assert!(req.header("bad name", "v").is_err());
        let c = client(&[]);
        for url in [
            "https://localhost./",
            "https://[::ffff:127.0.0.1]/",
            "https://0.0.0.0/",
            "https://intranet/",
            "http://93.184.216.34/",
            "https://93.184.216.34:22/",
        ] {
            let err = c
                .send(Request::post(target::parse(url).unwrap(), ""))
                .await
                .unwrap_err();
            assert_eq!(err.class(), "blocked", "{url}: {err:?}");
        }
    }

    #[tokio::test]
    async fn open_streams_and_keeps_the_checks() {
        let (port, mut seen) = server(|_| {
            Some(
                b"HTTP/1.1 302 Found\r\nlocation: /next\r\nset-cookie: a=1\r\nset-cookie: b=2\r\ncontent-length: 5\r\nconnection: close\r\n\r\nhello"
                    .to_vec(),
            )
        })
        .await;
        let url = format!("http://127.0.0.1:{port}/a?b=c");
        let request = || {
            let mut r = Request::post(target::parse(&url).unwrap(), "x=1")
                .header("user-agent", "Browser/1")
                .unwrap();
            r.method = Method::PUT;
            r
        };
        let minute = Duration::from_secs(60);
        // The destination is vetted as for every request.
        assert!(client(&[]).open(request(), minute).await.is_err());
        let r = client(&["127.0.0.1"])
            .open(request(), minute)
            .await
            .unwrap();
        assert_eq!(r.status, 302, "redirects are the caller's");
        assert_eq!(r.headers.get_all("set-cookie").iter().count(), 2);
        assert_eq!(&r.body.collect().await.unwrap().to_bytes()[..], b"hello");
        let head = seen.recv().await.unwrap();
        assert!(head.starts_with("PUT /a?b=c HTTP/1.1\r\n"), "{head}");
        assert!(head.contains("Browser/1") && !head.contains("BiGit/"));
        // A body that takes too long ends with an error.
        let late = client(&["127.0.0.1"]).open(request(), Duration::ZERO).await;
        let late = late.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(matches!(late.body.collect().await, Err(Error::Timeout)));
    }
}
