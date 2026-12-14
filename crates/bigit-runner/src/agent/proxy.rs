//! The egress proxy of an agent job (`bigit-runner egress-proxy`). The sandbox sits on
//! an internal Docker network with no route out; the proxy is its only way out. It
//! accepts HTTP `CONNECT host:port` for the allowlisted destinations only (exact host
//! names, case-insensitive) and tunnels bytes; everything else gets `403`. TLS stays
//! end to end between the CLI and the provider.

use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

/// Largest CONNECT request head.
const MAX_HEAD: usize = 8 * 1024;
/// Concurrent tunnels.
const MAX_TUNNELS: usize = 64;
/// A tunnel with no traffic in either direction for this long is closed.
const IDLE: Duration = Duration::from_secs(600);

/// An allowlisted destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Allowed {
    host: String,
    port: u16,
}

/// Parses `host:port` entries (see `config::valid_egress`).
pub fn allowlist(entries: &[String]) -> Result<Vec<Allowed>, String> {
    entries
        .iter()
        .map(|e| {
            if !crate::config::valid_egress(e) {
                return Err(format!("invalid destination `{e}`"));
            }
            let (h, p) = e.rsplit_once(':').ok_or("invalid destination")?;
            Ok(Allowed {
                host: h.to_ascii_lowercase(),
                port: p.parse().map_err(|_| "invalid port")?,
            })
        })
        .collect()
}

/// The `CONNECT` target of a request head, if it is one and is allowed.
pub fn decide(head: &str, allow: &[Allowed]) -> Result<(String, u16), u16> {
    let line = head.lines().next().unwrap_or_default();
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(400);
    };
    if method != "CONNECT" || !version.starts_with("HTTP/1.") || parts.next().is_some() {
        return Err(405);
    }
    let Some((host, port)) = target.rsplit_once(':') else {
        return Err(400);
    };
    let Ok(port) = port.parse::<u16>() else {
        return Err(400);
    };
    let host = host.to_ascii_lowercase();
    if allow.iter().any(|a| a.host == host && a.port == port) {
        Ok((host, port))
    } else {
        Err(403)
    }
}

async fn reply(stream: &mut TcpStream, code: u16) {
    let reason = match code {
        200 => "Connection Established",
        400 => "Bad Request",
        403 => "Forbidden",
        405 => "Method Not Allowed",
        _ => "Bad Gateway",
    };
    let _ = stream
        .write_all(
            format!("HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await;
}

async fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    // Byte by byte so nothing after the head (the client's TLS hello) is consumed.
    while buf.len() < MAX_HEAD {
        match tokio::time::timeout(Duration::from_secs(10), stream.read(&mut byte)).await {
            Ok(Ok(1)) => {
                buf.push(byte[0]);
                if buf.ends_with(b"\r\n\r\n") {
                    return String::from_utf8(buf).ok();
                }
            }
            _ => return None,
        }
    }
    None
}

async fn handle(mut client: TcpStream, allow: Arc<Vec<Allowed>>) {
    let Some(head) = read_head(&mut client).await else {
        reply(&mut client, 400).await;
        return;
    };
    let (host, port) = match decide(&head, &allow) {
        Ok(t) => t,
        Err(code) => {
            let target = head
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect::<String>();
            tracing::warn!(request = %target, code, "egress refused");
            reply(&mut client, code).await;
            return;
        }
    };
    let upstream = tokio::time::timeout(
        Duration::from_secs(15),
        TcpStream::connect((host.as_str(), port)),
    )
    .await;
    let mut upstream = match upstream {
        Ok(Ok(s)) => s,
        _ => {
            reply(&mut client, 502).await;
            return;
        }
    };
    reply(&mut client, 200).await;
    tracing::info!(host = %host, port, "egress tunnel");
    let (mut cr, mut cw) = client.split();
    let (mut ur, mut uw) = upstream.split();
    let up = pump(&mut cr, &mut uw);
    let down = pump(&mut ur, &mut cw);
    tokio::select! {
        _ = up => {}
        _ = down => {}
    }
}

async fn pump<R, W>(r: &mut R, w: &mut W)
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        match tokio::time::timeout(IDLE, r.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => {
                if w.write_all(&buf[..n]).await.is_err() {
                    return;
                }
            }
            _ => {
                let _ = w.shutdown().await;
                return;
            }
        }
    }
}

/// Serves until the process is stopped.
pub async fn serve(listener: TcpListener, allow: Vec<Allowed>) {
    let allow = Arc::new(allow);
    let slots = Arc::new(Semaphore::new(MAX_TUNNELS));
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            drop(stream);
            continue;
        };
        let allow = allow.clone();
        tokio::spawn(async move {
            handle(stream, allow).await;
            drop(permit);
        });
    }
}

/// Entry point of `bigit-runner egress-proxy`.
pub async fn main(listen: &str, allow: &[String]) -> i32 {
    let allow = match allowlist(allow) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("egress-proxy: {e}");
            return 2;
        }
    };
    let listener = match TcpListener::bind(listen).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("egress-proxy: cannot listen on {listen}: {e}");
            return 2;
        }
    };
    println!(
        "egress-proxy: listening on {listen}, {} destinations allowed",
        allow.len()
    );
    serve(listener, allow).await;
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decisions() {
        let allow =
            allowlist(&["api.anthropic.com:443".into(), "Example.org:8080".into()]).unwrap();
        assert_eq!(
            decide(
                "CONNECT api.anthropic.com:443 HTTP/1.1\r\nHost: x\r\n\r\n",
                &allow
            ),
            Ok(("api.anthropic.com".into(), 443))
        );
        assert_eq!(
            decide("CONNECT API.ANTHROPIC.COM:443 HTTP/1.1\r\n\r\n", &allow).map(|t| t.1),
            Ok(443)
        );
        assert_eq!(
            decide("CONNECT example.org:8080 HTTP/1.0\r\n\r\n", &allow).map(|t| t.1),
            Ok(8080)
        );
        for (head, code) in [
            ("CONNECT api.anthropic.com:80 HTTP/1.1\r\n\r\n", 403),
            ("CONNECT evil.com:443 HTTP/1.1\r\n\r\n", 403),
            (
                "CONNECT api.anthropic.com.evil.com:443 HTTP/1.1\r\n\r\n",
                403,
            ),
            ("CONNECT 169.254.169.254:80 HTTP/1.1\r\n\r\n", 403),
            ("GET http://api.anthropic.com/ HTTP/1.1\r\n\r\n", 405),
            ("CONNECT api.anthropic.com HTTP/1.1\r\n\r\n", 400),
            ("garbage", 400),
        ] {
            assert_eq!(decide(head, &allow), Err(code), "{head}");
        }
        assert!(allowlist(&["no-port".into()]).is_err());
    }

    #[tokio::test]
    async fn tunnels_allowed_destinations_only() {
        // An upstream that answers one line.
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up = upstream.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = upstream.accept().await {
                let _ = s.write_all(b"hello from upstream").await;
            }
        });
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = proxy.local_addr().unwrap();
        let allow = allowlist(&[format!("localhost:{}", up.port())]).unwrap();
        tokio::spawn(serve(proxy, allow));

        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(format!("CONNECT localhost:{} HTTP/1.1\r\n\r\n", up.port()).as_bytes())
            .await
            .unwrap();
        let mut got = Vec::new();
        let mut buf = [0u8; 256];
        while !String::from_utf8_lossy(&got).contains("hello from upstream") {
            let n = c.read(&mut buf).await.unwrap();
            assert!(n > 0, "{}", String::from_utf8_lossy(&got));
            got.extend_from_slice(&buf[..n]);
        }
        assert!(String::from_utf8_lossy(&got).starts_with("HTTP/1.1 200"));

        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(format!("CONNECT 127.0.0.1:{} HTTP/1.1\r\n\r\n", up.port()).as_bytes())
            .await
            .unwrap();
        let mut got = String::new();
        c.read_to_string(&mut got).await.unwrap();
        assert!(got.starts_with("HTTP/1.1 403"), "{got}");
    }
}
