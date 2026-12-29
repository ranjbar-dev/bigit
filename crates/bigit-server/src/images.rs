//! The image proxy: `GET /api/v1/markdown/image?url=` serves the remote images of rendered
//! Markdown (README logos, badges).
//!
//! The browser never contacts a third party (CSP `img-src 'self'`), so a remote image can
//! neither learn who reads a page nor from where. The server fetches it through
//! `SafeClient` without anything about the reader. Public addresses only: the
//! administrator's allowlist of private destinations does not apply here, because every
//! signed-in user can name an address. Whatever goes wrong is the same 404, and only
//! images are ever returned, recognised by their bytes.
use crate::namespaces::{Authorized, Bucket};
use axum::{
    Router,
    body::Bytes,
    extract::Query,
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use bigit_core::net::{
    Allowlist, SafeClient,
    client::{Limits, Request},
    target,
};
use bigit_storage::upload::{self, ContentKind};
use serde::Deserialize;
use std::{borrow::Cow, fmt::Write as _, sync::OnceLock, time::Duration};
use tokio::sync::Semaphore;

type Result<T> = std::result::Result<T, Status>;
const MISSING: Status = Status::NOT_FOUND;

/// What rendered Markdown puts before the percent-encoded address of a remote image.
pub(crate) const PROXY: &str = "/api/v1/markdown/image?url=";
/// Largest image served, as other hosts' image proxies allow.
const MAX_BYTES: usize = 5 * 1024 * 1024;

/// For SVG images: styles only, no script, no requests, an opaque origin when opened.
pub(crate) const SVG_CSP: &str =
    "default-src 'none'; img-src data:; style-src 'unsafe-inline'; sandbox";

pub fn register(router: Router) -> Router {
    bigit_server::planning::markdown_image(router, serve)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    url: String,
}

fn client() -> Result<SafeClient> {
    static CLIENT: OnceLock<SafeClient> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client.clone());
    }
    let limits = Limits {
        connect_timeout: Duration::from_secs(5),
        timeout: Duration::from_secs(15),
        max_response_bytes: MAX_BYTES,
        max_redirects: 4,
        max_headers: 50,
    };
    let created = SafeClient::new(Allowlist::default(), limits, &[])
        .map_err(|_| Status::INTERNAL_SERVER_ERROR)?
        .with_user_agent("BGit-Image-Proxy");
    Ok(CLIENT.get_or_init(|| created).clone())
}

/// The address as written in a document, in the form the client takes: spaces and
/// non-ASCII characters encoded, and always over TLS.
fn address(raw: &str) -> Result<target::Url> {
    let mut ascii = Cow::Borrowed(raw.trim());
    if ascii.bytes().any(|b| b == b' ' || !b.is_ascii()) {
        let mut encoded = String::with_capacity(ascii.len() + 16);
        for b in ascii.bytes() {
            if b == b' ' || !b.is_ascii() {
                let _ = write!(encoded, "%{b:02X}");
            } else {
                encoded.push(char::from(b));
            }
        }
        ascii = Cow::Owned(encoded);
    }
    let mut url = target::parse(&ascii).map_err(|_| Status::BAD_REQUEST)?;
    if url.scheme() == "http" {
        url.set_scheme("https").map_err(|()| Status::BAD_REQUEST)?;
    }
    Ok(url)
}

/// The type to serve `body` as, if it is an image browsers show.
fn image_type(body: &[u8]) -> Option<&'static str> {
    let head = &body[..body.len().min(upload::SNIFF_LEN)];
    match upload::sniff(head) {
        kind if kind.is_inline_image() => Some(kind.content_type()),
        ContentKind::Markup => {
            let start = String::from_utf8_lossy(&body[..body.len().min(4096)]).to_ascii_lowercase();
            // An HTML page may hold an <svg> too.
            (start.contains("<svg")
                && !start.contains("<html")
                && !start.contains("<!doctype html"))
            .then_some("image/svg+xml")
        }
        _ => None,
    }
}

async fn fetch(client: &SafeClient, url: target::Url) -> Result<(&'static str, Bytes)> {
    let request = Request {
        method: Method::GET,
        url,
        headers: HeaderMap::new(),
        body: Bytes::new(),
    }
    .header("accept", "image/svg+xml,image/webp,image/png,image/*;q=0.8")
    .map_err(|_| MISSING)?;
    let response = client.send(request).await.map_err(|_| MISSING)?;
    if response.status != 200 || response.truncated {
        return Err(MISSING);
    }
    let kind = image_type(&response.body).ok_or(MISSING)?;
    Ok((kind, response.body))
}

async fn serve(a: Authorized, Query(source): Query<Source>) -> Result<Response> {
    // Few at a time: a page of badges waits its turn instead of failing.
    static FETCHES: Semaphore = Semaphore::const_new(24);
    let url = address(&source.url)?;
    a.limit(Bucket::Image).await?;
    let _permit = FETCHES.acquire().await.map_err(|_| MISSING)?;
    let (kind, body) = fetch(&client()?, url).await?;
    let mut headers = image_headers(kind);
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    Ok((headers, body).into_response())
}

/// Headers of an image from outside BGit's control: never sniffed, inert when opened on its
/// own.
fn image_headers(kind: &'static str) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(SVG_CSP),
    );
    h.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{authorization_tests::request, identity::tests::signed_in};
    use axum::routing::get;
    use bigit_db::PgPool;
    use serde_json::Value;

    const SVG: &str = "<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"/>";

    #[test]
    fn addresses_are_encoded_and_use_tls() {
        assert_eq!(
            address("http://x.test/a b/é.png?c=%20").unwrap().as_str(),
            "https://x.test/a%20b/%C3%A9.png?c=%20"
        );
        for bad in ["", "ftp://x.test/a", "/a.png", "data:image/png;base64,x"] {
            assert!(address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_images_are_images() {
        assert_eq!(image_type(b"\x89PNG\r\n\x1a\n"), Some("image/png"));
        assert_eq!(image_type(SVG.as_bytes()), Some("image/svg+xml"));
        for bad in [
            "<!DOCTYPE html><html><svg></svg></html>",
            "{\"secret\":1}",
            "%PDF-1.7",
            "",
        ] {
            assert_eq!(image_type(bad.as_bytes()), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn fetches_images_and_nothing_else() {
        let app = Router::new()
            .route("/ok.svg", get(|| async { SVG }))
            .route("/page", get(|| async { "<html>private</html>" }))
            .route("/big", get(|| async { vec![0u8; MAX_BYTES + 1] }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        let url = |path: &str| target::parse(&format!("{origin}{path}")).unwrap();
        let allow = Allowlist::parse(["127.0.0.1"].into_iter()).unwrap();
        let open = client().unwrap().with_allowlist(allow);
        let (kind, body) = fetch(&open, url("/ok.svg")).await.unwrap();
        assert_eq!((kind, &body[..]), ("image/svg+xml", SVG.as_bytes()));
        for path in ["/page", "/big", "/missing"] {
            assert_eq!(fetch(&open, url(path)).await.err(), Some(MISSING), "{path}");
        }
        // The proxy itself has no private destinations, whatever the allowlist says.
        let own = client().unwrap();
        assert_eq!(fetch(&own, url("/ok.svg")).await.err(), Some(MISSING));
    }

    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn needs_a_signed_in_user(pool: PgPool) {
        let user = signed_in(&pool, false, false).await;
        for (session, url, status) in [
            (None, "https%3A%2F%2F127.0.0.1%2Fa.png", 404),
            (Some(&user), "https%3A%2F%2F127.0.0.1%2Fa.png", 404),
            (Some(&user), "https%3A%2F%2Flocalhost%2Fa.png", 404),
            (Some(&user), "file%3A%2F%2F%2Fetc%2Fpasswd", 400),
        ] {
            let path = format!("/markdown/image?url={url}");
            let response = request(&pool, "GET", &path, session, None, Value::Null).await;
            assert_eq!(response.status().as_u16(), status, "{url}");
        }
    }
}
