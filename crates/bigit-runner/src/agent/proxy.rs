//! The egress proxy of an agent job (`bigit-runner egress-proxy`). The sandbox sits on
//! an internal Docker network with no route out; the proxy is its only way out. It
//! accepts HTTP `CONNECT host:port` for the allowlisted destinations only and tunnels
//! bytes; everything else gets `403` (any other method: `405`, so plain HTTP is never
//! forwarded). TLS stays end to end between the client and the destination.
//!
//! * Destinations are DNS names compared exactly (case-insensitively) with the
//!   allowlist; IP literals are refused.
//! * The proxy resolves the name itself and connects only to an address it checked:
//!   never loopback, link-local (cloud metadata), unspecified, multicast or other
//!   special-purpose addresses, and private ones (RFC 1918, unique-local, CGNAT) only for
//!   entries the operator listed in `egress_allow_private`. The address checked is the
//!   address connected to, so a DNS answer cannot change between check and use.
//! * The request head is bounded in size and time, tunnels in number and idle time.
//! * Logs name the destination host only (never the rest of a request).
//!
//! With `--gateway-listen` the same process also serves the job's credential gateway
//! (`gateway.rs`), configured through stdin.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

/// Largest CONNECT request head.
const MAX_HEAD: usize = 8 * 1024;
/// Time to send the request head.
const HEAD_TIME: Duration = Duration::from_secs(15);
/// Concurrent tunnels.
const MAX_TUNNELS: usize = 64;
/// A tunnel with no traffic in either direction for this long is closed.
const IDLE: Duration = Duration::from_secs(600);
/// Time to resolve and connect.
const CONNECT_TIME: Duration = Duration::from_secs(15);

/// An allowlisted destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Allowed {
    host: String,
    port: u16,
    /// May resolve to a private address (`egress_allow_private`).
    private_ok: bool,
}

fn parse_entry(e: &str, private_ok: bool) -> Result<Allowed, String> {
    if !crate::config::valid_egress(e) {
        return Err(format!("invalid destination `{e}`"));
    }
    let (h, p) = e.rsplit_once(':').ok_or("invalid destination")?;
    Ok(Allowed {
        host: h.to_ascii_lowercase(),
        port: p.parse().map_err(|_| "invalid port")?,
        private_ok,
    })
}

/// Parses `host:port` entries (see `config::valid_egress`): `public` must resolve to
/// public addresses, `private` may also resolve to private ones.
pub fn allowlist(public: &[String], private: &[String]) -> Result<Vec<Allowed>, String> {
    let mut out: Vec<Allowed> = Vec::new();
    for (entries, private_ok) in [(private, true), (public, false)] {
        for e in entries {
            let a = parse_entry(e, private_ok)?;
            if !out.iter().any(|o| o.host == a.host && o.port == a.port) {
                out.push(a);
            }
        }
    }
    Ok(out)
}

/// A checked `CONNECT` target: the host name, the port and whether private addresses
/// are acceptable for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub private_ok: bool,
}

/// The `CONNECT` target of a request head, if it is one and is allowed.
pub fn decide(head: &str, allow: &[Allowed]) -> Result<Target, u16> {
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
    // Names only: an IP literal (v4, or v6 in brackets) is never on the allowlist.
    if !crate::config::valid_egress(target) {
        return Err(403);
    }
    let host = host.to_ascii_lowercase();
    match allow.iter().find(|a| a.host == host && a.port == port) {
        Some(a) => Ok(Target {
            host,
            port,
            private_ok: a.private_ok,
        }),
        None => Err(403),
    }
}

/// Whether the proxy may connect to `ip`. Private ranges only with `private_ok`;
/// loopback, link-local, unspecified, multicast, broadcast, documentation, benchmarking
/// and reserved ranges never.
pub fn reachable(ip: IpAddr, private_ok: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => reachable_v4(v4, private_ok),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return reachable_v4(v4, private_ok);
            }
            let seg = v6.segments();
            let never = v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xffc0) == 0xfe80 // link-local
                || (seg[0] & 0xffc0) == 0xfec0 // site-local (deprecated)
                || (seg[0] == 0x2001 && seg[1] == 0x0db8) // documentation
                || (seg[0] == 0x0064 && seg[1] == 0xff9b) // NAT64
                || (seg[0] == 0x2002) // 6to4
                || (seg[0] == 0x2001 && seg[1] < 0x0200) // IETF protocol assignments, Teredo
                || seg[..5] == [0, 0, 0, 0, 0]; // IPv4-compatible and other reserved
            let private = (seg[0] & 0xfe00) == 0xfc00; // unique local
            !never && (!private || private_ok)
        }
    }
}

fn reachable_v4(ip: Ipv4Addr, private_ok: bool) -> bool {
    let o = ip.octets();
    let never = ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || o[0] == 0
        || o[0] >= 240
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // IETF protocol assignments
        || (o[0] == 198 && (o[1] & 0xfe) == 18); // benchmarking
    let private = ip.is_private() || (o[0] == 100 && (o[1] & 0xc0) == 64); // + CGNAT
    !never && (!private || private_ok)
}

/// How the proxy decides which resolved addresses it may use (tests replace it).
#[derive(Clone, Copy)]
pub struct AddressPolicy(pub fn(IpAddr, bool) -> bool);

impl Default for AddressPolicy {
    fn default() -> Self {
        AddressPolicy(reachable)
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
    let read = async {
        let mut buf = Vec::with_capacity(512);
        let mut byte = [0u8; 1];
        // Byte by byte so nothing after the head (the client's TLS hello) is consumed.
        while buf.len() < MAX_HEAD {
            match stream.read(&mut byte).await {
                Ok(1) => {
                    buf.push(byte[0]);
                    if buf.ends_with(b"\r\n\r\n") {
                        return String::from_utf8(buf).ok();
                    }
                }
                _ => return None,
            }
        }
        None
    };
    tokio::time::timeout(HEAD_TIME, read).await.ok().flatten()
}

/// A loggable form of a requested destination: the host when it is a plain name.
fn shown(head: &str) -> String {
    let target = head
        .lines()
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .unwrap_or_default();
    match target.rsplit_once(':') {
        Some((host, _)) if crate::config::valid_egress(target) => host.to_ascii_lowercase(),
        _ => "(not a host name)".to_owned(),
    }
}

/// Resolves `t` and connects to the first address the policy allows.
async fn connect(t: &Target, policy: AddressPolicy) -> Result<TcpStream, &'static str> {
    let attempt = async {
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((t.host.as_str(), t.port))
            .await
            .map_err(|_| "cannot resolve")?
            .collect();
        let permitted: Vec<SocketAddr> = addrs
            .into_iter()
            .filter(|a| (policy.0)(a.ip(), t.private_ok))
            .collect();
        if permitted.is_empty() {
            return Err("resolves to no permitted address");
        }
        for addr in permitted {
            // The checked address is the one connected to.
            if let Ok(s) = TcpStream::connect(addr).await {
                return Ok(s);
            }
        }
        Err("cannot connect")
    };
    tokio::time::timeout(CONNECT_TIME, attempt)
        .await
        .unwrap_or(Err("timed out"))
}

async fn handle(mut client: TcpStream, allow: Arc<Vec<Allowed>>, policy: AddressPolicy) {
    let Some(head) = read_head(&mut client).await else {
        reply(&mut client, 400).await;
        return;
    };
    let target = match decide(&head, &allow) {
        Ok(t) => t,
        Err(code) => {
            tracing::warn!(host = %shown(&head), code, "egress refused");
            reply(&mut client, code).await;
            return;
        }
    };
    let mut upstream = match connect(&target, policy).await {
        Ok(s) => s,
        Err(why) => {
            tracing::warn!(host = %target.host, port = target.port, reason = why, "egress refused");
            reply(
                &mut client,
                if why == "resolves to no permitted address" {
                    403
                } else {
                    502
                },
            )
            .await;
            return;
        }
    };
    reply(&mut client, 200).await;
    tracing::info!(host = %target.host, port = target.port, "egress tunnel");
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
pub async fn serve(listener: TcpListener, allow: Vec<Allowed>, policy: AddressPolicy) {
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
            handle(stream, allow, policy).await;
            drop(permit);
        });
    }
}

/// Entry point of `bigit-runner egress-proxy`.
pub async fn main(
    listen: &str,
    allow: &[String],
    allow_private: &[String],
    gateway_listen: Option<&str>,
) -> i32 {
    let allow = match allowlist(allow, allow_private) {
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
    let Some(gateway_listen) = gateway_listen else {
        serve(listener, allow, AddressPolicy::default()).await;
        return 0;
    };
    let gateway = match TcpListener::bind(gateway_listen).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("egress-proxy: cannot listen on {gateway_listen}: {e}");
            return 2;
        }
    };
    tokio::select! {
        () = serve(listener, allow, AddressPolicy::default()) => 0,
        r = super::gateway::serve_from(gateway, tokio::io::stdin()) => {
            if let Err(e) = r {
                eprintln!("egress-proxy: {e}");
            }
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(t: Result<Target, u16>) -> Result<u16, u16> {
        t.map(|t| t.port)
    }

    #[test]
    fn decisions() {
        let allow = allowlist(
            &["api.example.com:443".into(), "Example.org:8080".into()],
            &["npm.internal:443".into()],
        )
        .unwrap();
        assert_eq!(
            decide(
                "CONNECT api.example.com:443 HTTP/1.1\r\nHost: x\r\n\r\n",
                &allow
            ),
            Ok(Target {
                host: "api.example.com".into(),
                port: 443,
                private_ok: false
            })
        );
        assert_eq!(
            port(decide(
                "CONNECT API.EXAMPLE.COM:443 HTTP/1.1\r\n\r\n",
                &allow
            )),
            Ok(443)
        );
        assert_eq!(
            port(decide("CONNECT example.org:8080 HTTP/1.0\r\n\r\n", &allow)),
            Ok(8080)
        );
        assert!(
            decide("CONNECT npm.internal:443 HTTP/1.1\r\n\r\n", &allow)
                .unwrap()
                .private_ok
        );
        for (head, code) in [
            ("CONNECT api.example.com:80 HTTP/1.1\r\n\r\n", 403),
            ("CONNECT evil.com:443 HTTP/1.1\r\n\r\n", 403),
            ("CONNECT api.example.com.evil.com:443 HTTP/1.1\r\n\r\n", 403),
            // The provider APIs are not on the list: the gateway reaches them.
            ("CONNECT api.anthropic.com:443 HTTP/1.1\r\n\r\n", 403),
            ("CONNECT 169.254.169.254:80 HTTP/1.1\r\n\r\n", 403),
            ("CONNECT 127.0.0.1:443 HTTP/1.1\r\n\r\n", 403),
            ("CONNECT [::1]:443 HTTP/1.1\r\n\r\n", 403),
            ("CONNECT 0x7f.1:443 HTTP/1.1\r\n\r\n", 403),
            ("CONNECT api.example.com.:443 HTTP/1.1\r\n\r\n", 403),
            ("CONNECT user@api.example.com:443 HTTP/1.1\r\n\r\n", 403),
            ("GET http://api.example.com/ HTTP/1.1\r\n\r\n", 405),
            ("POST /v1/messages HTTP/1.1\r\n\r\n", 405),
            ("CONNECT api.example.com HTTP/1.1\r\n\r\n", 400),
            ("CONNECT api.example.com:99999 HTTP/1.1\r\n\r\n", 400),
            ("garbage", 400),
        ] {
            assert_eq!(port(decide(head, &allow)), Err(code), "{head}");
        }
        assert!(allowlist(&["no-port".into()], &[]).is_err());
        assert!(allowlist(&["10.1.2.3:443".into()], &[]).is_err());
        assert!(allowlist(&[], &["192.168.1.1:80".into()]).is_err());
    }

    #[test]
    fn address_policy() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        for public in ["1.1.1.1", "160.79.104.10", "2606:4700::1111"] {
            assert!(reachable(ip(public), false), "{public}");
        }
        for never in [
            "127.0.0.1",
            "127.8.9.10",
            "0.0.0.0",
            "169.254.169.254",
            "224.0.0.1",
            "255.255.255.255",
            "240.0.0.1",
            "192.0.2.1",
            "198.18.0.1",
            "::1",
            "::",
            "fe80::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "64:ff9b::a9fe:a9fe",
            "2002:7f00:1::",
            "::127.0.0.1",
        ] {
            assert!(!reachable(ip(never), true), "{never}");
        }
        for private in [
            "10.0.0.1",
            "172.16.5.4",
            "192.168.1.1",
            "100.64.0.1",
            "fd00::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!reachable(ip(private), false), "{private}");
            assert!(reachable(ip(private), true), "{private}");
        }
    }

    fn loopback_too(ip: IpAddr, _: bool) -> bool {
        ip.is_loopback()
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
        let allow = allowlist(&[format!("localhost:{}", up.port())], &[]).unwrap();
        // Loopback stands in for a public address here.
        tokio::spawn(serve(proxy, allow.clone(), AddressPolicy(loopback_too)));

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

        let refused = |head: String, addr: SocketAddr| async move {
            let mut c = TcpStream::connect(addr).await.unwrap();
            c.write_all(head.as_bytes()).await.unwrap();
            let mut got = String::new();
            c.read_to_string(&mut got).await.unwrap();
            got
        };
        let got = refused(
            format!("CONNECT 127.0.0.1:{} HTTP/1.1\r\n\r\n", up.port()),
            addr,
        )
        .await;
        assert!(got.starts_with("HTTP/1.1 403"), "{got}");

        // With the real address policy an allowlisted name that resolves to loopback
        // (DNS rebinding, a hostile resolver) is refused after resolution.
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let strict = proxy.local_addr().unwrap();
        tokio::spawn(serve(proxy, allow, AddressPolicy::default()));
        let got = refused(
            format!("CONNECT localhost:{} HTTP/1.1\r\n\r\n", up.port()),
            strict,
        )
        .await;
        assert!(got.starts_with("HTTP/1.1 403"), "{got}");
    }

    #[test]
    fn logged_destinations_are_names_only() {
        assert_eq!(
            shown("CONNECT Evil.Example:443 HTTP/1.1\r\n"),
            "evil.example"
        );
        assert_eq!(
            shown("CONNECT c2stYW50LXNlY3JldA==/x:443 HTTP/1.1\r\n"),
            "(not a host name)"
        );
        assert_eq!(
            shown("GET http://x/?token=abc HTTP/1.1"),
            "(not a host name)"
        );
    }
}
