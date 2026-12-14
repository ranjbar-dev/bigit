//! Syntax rules for outbound URLs (webhook targets, redirect locations). Only canonical
//! ASCII hosts are accepted, so the host that is checked is exactly the host that is
//! connected to: alternative IPv4 spellings (`127.1`, `0x7f.0.0.1`, `2130706433`),
//! Unicode host names and userinfo are refused instead of being normalised.
use super::{addr, allow::Allowlist};
use std::net::{IpAddr, SocketAddr};
pub use url::Url;

/// Longest accepted URL (GitLab: 2048 for hook URLs).
pub const MAX_URL_LEN: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum UrlError {
    #[error("the URL is not valid")]
    Invalid,
    #[error("only http and https URLs are supported")]
    Scheme,
    #[error("credentials in the URL are not allowed")]
    Userinfo,
    #[error("the host must be written in canonical ASCII form")]
    NonCanonical,
    #[error("requests to the local network are not allowed")]
    Local,
    #[error("the port is not allowed")]
    Port,
    #[error("plain HTTP is only allowed to allowlisted destinations")]
    PlainHttp,
}

impl UrlError {
    pub fn class(self) -> &'static str {
        match self {
            Self::Local | Self::Port | Self::PlainHttp => "blocked",
            _ => "invalid_url",
        }
    }
}

/// The host part as written in `raw` (between `scheme://` and the path), without a port.
fn raw_host(raw: &str) -> Option<&str> {
    let rest = raw.split_once("://")?.1;
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.contains('@') {
        return None;
    }
    if authority.starts_with('[') {
        let close = authority.find(']')?;
        return Some(&authority[..=close]);
    }
    Some(match authority.rsplit_once(':') {
        Some((h, _)) => h,
        None => authority,
    })
}

/// Parse and validate a URL for an outbound request. The fragment is dropped.
pub fn parse(raw: &str) -> Result<Url, UrlError> {
    if raw.is_empty()
        || raw.len() > MAX_URL_LEN
        || raw
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || !c.is_ascii())
    {
        return Err(UrlError::Invalid);
    }
    let mut url = Url::parse(raw).map_err(|_| UrlError::Invalid)?;
    if !matches!(url.scheme(), "http" | "https") || !raw.contains("://") {
        return Err(UrlError::Scheme);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(UrlError::Userinfo);
    }
    let host = url.host_str().ok_or(UrlError::Invalid)?;
    let written = raw_host(raw).ok_or(UrlError::Userinfo)?;
    let same = match url.host() {
        // IPv6 has many equivalent spellings; the parsed address is what gets checked.
        Some(url::Host::Ipv6(v6)) => {
            written
                .strip_prefix('[')
                .and_then(|w| w.strip_suffix(']'))
                .and_then(|w| w.parse::<std::net::Ipv6Addr>().ok())
                == Some(v6)
        }
        _ => written.eq_ignore_ascii_case(host),
    };
    if !same {
        return Err(UrlError::NonCanonical);
    }
    if url.port() == Some(0) {
        return Err(UrlError::Port);
    }
    url.set_fragment(None);
    Ok(url)
}

/// The IP address of a literal host (`None` for a name).
pub fn literal(url: &Url) -> Option<IpAddr> {
    match url.host()? {
        url::Host::Ipv4(v4) => Some(IpAddr::V4(v4)),
        url::Host::Ipv6(v6) => Some(IpAddr::V6(v6)),
        url::Host::Domain(_) => None,
    }
}

/// Ports reachable without an allowlist entry: the web ports and unprivileged ports, so
/// a hook cannot talk to SSH, SMTP or other well-known services.
pub fn default_port_allowed(port: u16) -> bool {
    port == 80 || port == 443 || port >= 1024
}

/// Names that never leave the host or resolve through search domains: `localhost`,
/// `*.localhost` and single-label names.
pub fn local_name(host: &str) -> bool {
    let h = super::allow::normalize_host(host);
    h == "localhost" || h.ends_with(".localhost") || !h.contains('.')
}

/// Checks that need no DNS (at creation time and before every request): literal
/// addresses, local names, ports and plain HTTP. Allowlisted destinations pass.
pub fn precheck(url: &Url, allow: &Allowlist) -> Result<(), UrlError> {
    let port = url.port_or_known_default().ok_or(UrlError::Invalid)?;
    let host = url.host_str().ok_or(UrlError::Invalid)?;
    match literal(url) {
        Some(ip) => {
            let listed = allow.allows(None, ip, port);
            match addr::classify(ip) {
                Some(b) if b.always() => return Err(UrlError::Local),
                Some(_) if !listed => return Err(UrlError::Local),
                _ => {}
            }
            if !listed && (url.scheme() != "https" || !default_port_allowed(port)) {
                return Err(if url.scheme() == "https" {
                    UrlError::Port
                } else {
                    UrlError::PlainHttp
                });
            }
        }
        None => {
            let named = allow.names(host);
            if local_name(host) && !named {
                return Err(UrlError::Local);
            }
            // Plain HTTP and other ports need an allowlist entry for the name or for the
            // address it resolves to; the address case is decided after resolution.
            if !named && !default_port_allowed(port) && url.scheme() == "https" {
                return Err(UrlError::Port);
            }
        }
    }
    Ok(())
}

/// Whether `url`, answered from `remote`, is a destination `SafeClient` reaches without
/// any allowlist exception: HTTPS on a default port, to a public address, through a host
/// that passes the checks of an empty allowlist. Anything else was reachable only because
/// an administrator allowlisted it, so what it answered must not be shown to the owners of
/// a hook or integration (they could read internal services through the delivery log).
pub fn public_destination(url: &Url, remote: SocketAddr) -> bool {
    url.scheme() == "https"
        && url
            .port_or_known_default()
            .is_some_and(default_port_allowed)
        && default_port_allowed(remote.port())
        && precheck(url, &Allowlist::default()).is_ok()
        && addr::classify(addr::canonical(remote.ip())).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_spellings() {
        let cases: &[(&str, UrlError)] = &[
            ("ftp://example.com/", UrlError::Scheme),
            ("file:///etc/passwd", UrlError::Scheme),
            ("gopher://example.com/", UrlError::Scheme),
            ("http:example.com", UrlError::Scheme),
            ("https://user:pw@example.com/", UrlError::Userinfo),
            ("https://user@example.com/", UrlError::Userinfo),
            ("https://127.1/", UrlError::NonCanonical),
            ("https://0x7f.0.0.1/", UrlError::NonCanonical),
            ("https://0177.0.0.1/", UrlError::NonCanonical),
            ("https://2130706433/", UrlError::NonCanonical),
            ("https://0x7f000001/", UrlError::NonCanonical),
            ("https://exa mple.com/", UrlError::Invalid),
            ("https://exämple.com/", UrlError::Invalid),
            ("https://１２７.０.０.１/", UrlError::Invalid),
            ("https://xn--exmple-cua.com:0/", UrlError::Port),
            ("https://example.com\r\nHost: evil/", UrlError::Invalid),
            ("https:///path", UrlError::NonCanonical),
            ("", UrlError::Invalid),
        ];
        for (raw, expected) in cases {
            assert_eq!(parse(raw).err(), Some(*expected), "{raw}");
        }
        let long = format!("https://example.com/{}", "a".repeat(MAX_URL_LEN));
        assert_eq!(parse(&long).err(), Some(UrlError::Invalid));
    }

    #[test]
    fn accepts_canonical_urls_and_drops_fragments() {
        let url = parse("https://Hooks.Example.com:8443/x?y=1#frag").unwrap();
        assert_eq!(url.as_str(), "https://hooks.example.com:8443/x?y=1");
        assert!(parse("https://[2606:4700::1111]/x").is_ok());
        assert!(parse("http://93.184.216.34/").is_ok());
        assert!(parse("https://xn--exmple-cua.com/").is_ok());
        // A backslash ends the authority (WHATWG): the host checked is the host used.
        let tricky = parse("https://evil.example\\@good.example/").unwrap();
        assert_eq!(tricky.host_str(), Some("evil.example"));
        assert!(parse("https://[2606:4700:0:0::1111]/").is_ok());
        // A trailing dot is a valid absolute name; it resolves like the name without it.
        assert!(parse("https://example.com./x").is_ok());
    }

    #[test]
    fn prechecks_local_targets() {
        let none = Allowlist::default();
        for raw in [
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://[::ffff:127.0.0.1]/",
            "https://[::ffff:a9fe:a9fe]/",
            "https://169.254.169.254/latest/meta-data/",
            "https://10.0.0.1/",
            "https://localhost/",
            "https://localhost./",
            "https://api.localhost/",
            "https://intranet/",
            "https://0.0.0.0/",
        ] {
            assert_eq!(
                precheck(&parse(raw).unwrap(), &none),
                Err(UrlError::Local),
                "{raw}"
            );
        }
        assert_eq!(
            precheck(&parse("http://93.184.216.34/").unwrap(), &none),
            Err(UrlError::PlainHttp)
        );
        assert_eq!(
            precheck(&parse("https://93.184.216.34:22/").unwrap(), &none),
            Err(UrlError::Port)
        );
        assert_eq!(
            precheck(&parse("https://example.com:25/").unwrap(), &none),
            Err(UrlError::Port)
        );
        assert!(precheck(&parse("https://93.184.216.34:8443/").unwrap(), &none).is_ok());
        assert!(precheck(&parse("https://example.com/").unwrap(), &none).is_ok());
        let allow = Allowlist::parse(["127.0.0.1:9000", "intranet"]).unwrap();
        assert!(precheck(&parse("http://127.0.0.1:9000/").unwrap(), &allow).is_ok());
        assert_eq!(
            precheck(&parse("http://127.0.0.1:9001/").unwrap(), &allow),
            Err(UrlError::Local)
        );
        assert!(precheck(&parse("http://intranet/").unwrap(), &allow).is_ok());
        // Never: the unspecified address, even when listed.
        let any = Allowlist::parse(["0.0.0.0/0"]).unwrap();
        assert_eq!(
            precheck(&parse("https://0.0.0.0/").unwrap(), &any),
            Err(UrlError::Local)
        );
    }

    #[test]
    fn public_destinations_need_no_allowlist_entry() {
        let at = |u: &str, a: &str| public_destination(&parse(u).unwrap(), a.parse().unwrap());
        assert!(at("https://hooks.example.com/x", "93.184.216.34:443"));
        assert!(at("https://hooks.example.com:8443/x", "93.184.216.34:8443"));
        // Only reachable through an allowlist entry: private or loopback answers, plain
        // HTTP, privileged ports, local names and literal private addresses.
        assert!(!at("https://hooks.example.com/x", "10.0.0.5:443"));
        assert!(!at("https://hooks.example.com/x", "127.0.0.1:443"));
        assert!(!at(
            "https://hooks.example.com/x",
            "[::ffff:192.168.1.1]:443"
        ));
        assert!(!at("https://hooks.example.com/x", "[fd00::1]:443"));
        assert!(!at("http://hooks.example.com/x", "93.184.216.34:80"));
        assert!(!at("https://hooks.example.com:22/x", "93.184.216.34:22"));
        assert!(!at("https://intranet/x", "93.184.216.34:443"));
        assert!(!at("https://10.0.0.5/x", "10.0.0.5:443"));
    }
}
