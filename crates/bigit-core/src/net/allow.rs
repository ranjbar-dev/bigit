//! The administrator's allowlist of internal destinations (GitLab's "Local IP addresses
//! and domain names that hooks and integrations can access"). Nothing is allowed by
//! default. Entries:
//!
//! * an IP address or CIDR range: `10.0.0.5`, `10.0.0.0/8`, `fd00::/8`, `::1`;
//! * a host name, or every subdomain with `*.`: `hooks.internal`, `*.corp.example`;
//! * any of those with a port: `127.0.0.1:9000`, `[::1]:9000`, `hooks.internal:8443`.
//!
//! A host-name entry admits the addresses that name resolves to; an address entry admits
//! that address whatever name led to it.
use super::addr::canonical;
use std::net::IpAddr;

/// At most this many entries (GitLab allows 1000).
pub const MAX_ENTRIES: usize = 1000;
/// Each entry is at most this long.
pub const MAX_ENTRY_LEN: usize = 255;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Net { ip: IpAddr, bits: u8 },
    Host { name: String, subdomains: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    target: Target,
    port: Option<u16>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Allowlist(Vec<Entry>);

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid allowlist entry")]
pub struct InvalidEntry;

/// A host name in canonical form: lowercase ASCII, without a trailing dot.
pub fn normalize_host(host: &str) -> String {
    host.trim_end_matches('.').to_ascii_lowercase()
}

fn host_name(s: &str) -> bool {
    // A numeric last label makes the name an IPv4 spelling (WHATWG), e.g. `0x7f.0.0.1`.
    let last = s.rsplit('.').next().unwrap_or("");
    let numeric = last.bytes().all(|b| b.is_ascii_digit())
        || last
            .strip_prefix("0x")
            .or_else(|| last.strip_prefix("0X"))
            .is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
    !s.is_empty()
        && !numeric
        && s.len() <= 253
        && s.split('.').all(|l| {
            (1..=63).contains(&l.len())
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !l.starts_with('-')
                && !l.ends_with('-')
        })
}

fn port(s: &str) -> Result<u16, InvalidEntry> {
    match s.parse::<u16>() {
        Ok(p) if p > 0 && s.bytes().all(|b| b.is_ascii_digit()) => Ok(p),
        _ => Err(InvalidEntry),
    }
}

fn parse_entry(raw: &str) -> Result<Entry, InvalidEntry> {
    let s = raw.trim();
    if s.is_empty() || s.len() > MAX_ENTRY_LEN || s.chars().any(|c| c.is_control()) {
        return Err(InvalidEntry);
    }
    // `[v6]:port` or `[v6]`.
    if let Some(rest) = s.strip_prefix('[') {
        let (inner, tail) = rest.split_once(']').ok_or(InvalidEntry)?;
        let ip: std::net::Ipv6Addr = inner.parse().map_err(|_| InvalidEntry)?;
        let port = match tail {
            "" => None,
            t => Some(port(t.strip_prefix(':').ok_or(InvalidEntry)?)?),
        };
        return Ok(Entry {
            target: Target::Net {
                ip: canonical(IpAddr::V6(ip)),
                bits: if ip.to_ipv4_mapped().is_some() {
                    32
                } else {
                    128
                },
            },
            port,
        });
    }
    // A bare IPv6 address or range (no port form without brackets).
    if s.matches(':').count() > 1 {
        let (addr, bits) = match s.split_once('/') {
            Some((a, b)) => (a, Some(b)),
            None => (s, None),
        };
        let ip: std::net::Ipv6Addr = addr.parse().map_err(|_| InvalidEntry)?;
        let bits = bits
            .map(|b| b.parse::<u8>().map_err(|_| InvalidEntry))
            .transpose()?
            .unwrap_or(128);
        if bits > 128 {
            return Err(InvalidEntry);
        }
        if let Some(v4) = ip.to_ipv4_mapped().filter(|_| bits >= 96) {
            return Ok(Entry {
                target: Target::Net {
                    ip: IpAddr::V4(v4),
                    bits: bits - 96,
                },
                port: None,
            });
        }
        return Ok(Entry {
            target: Target::Net {
                ip: IpAddr::V6(ip),
                bits,
            },
            port: None,
        });
    }
    let (body, port) = match s.rsplit_once(':') {
        Some((b, p)) => (b, Some(port(p)?)),
        None => (s, None),
    };
    if let Some((addr, bits)) = body.split_once('/') {
        let ip: std::net::Ipv4Addr = canonical_v4(addr)?;
        let bits: u8 = bits.parse().map_err(|_| InvalidEntry)?;
        if bits > 32 || port.is_some() {
            return Err(InvalidEntry);
        }
        return Ok(Entry {
            target: Target::Net {
                ip: IpAddr::V4(ip),
                bits,
            },
            port: None,
        });
    }
    if body.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return Ok(Entry {
            target: Target::Net {
                ip: IpAddr::V4(canonical_v4(body)?),
                bits: 32,
            },
            port,
        });
    }
    let (name, subdomains) = match body.strip_prefix("*.") {
        Some(rest) => (rest, true),
        None => (body, false),
    };
    let name = normalize_host(name);
    if !host_name(&name) {
        return Err(InvalidEntry);
    }
    Ok(Entry {
        target: Target::Host { name, subdomains },
        port,
    })
}

/// Only the canonical dotted quad: `127.1`, `0x7f.0.0.1` or `0177.0.0.1` are refused.
fn canonical_v4(s: &str) -> Result<std::net::Ipv4Addr, InvalidEntry> {
    let ip: std::net::Ipv4Addr = s.parse().map_err(|_| InvalidEntry)?;
    if ip.to_string() == s {
        Ok(ip)
    } else {
        Err(InvalidEntry)
    }
}

fn contains(net: IpAddr, bits: u8, ip: IpAddr) -> bool {
    match (net, canonical(ip)) {
        (IpAddr::V4(n), IpAddr::V4(i)) => {
            let mask = if bits == 0 {
                0
            } else {
                u32::MAX << (32 - u32::from(bits))
            };
            u32::from(n) & mask == u32::from(i) & mask
        }
        (IpAddr::V6(n), IpAddr::V6(i)) => {
            let mask = if bits == 0 {
                0
            } else {
                u128::MAX << (128 - u32::from(bits))
            };
            u128::from(n) & mask == u128::from(i) & mask
        }
        _ => false,
    }
}

/// `*.name` matches subdomains only; a plain name matches itself only.
fn host_matches(host: &str, name: &str, subdomains: bool) -> bool {
    if subdomains {
        host.len() > name.len() + 1
            && host.ends_with(name)
            && host.as_bytes()[host.len() - name.len() - 1] == b'.'
    } else {
        host == name
    }
}

impl Allowlist {
    /// Parse entries; every entry must be valid.
    pub fn parse<'a>(entries: impl IntoIterator<Item = &'a str>) -> Result<Self, InvalidEntry> {
        let mut out = Vec::new();
        for raw in entries {
            if raw.trim().is_empty() {
                continue;
            }
            if out.len() == MAX_ENTRIES {
                return Err(InvalidEntry);
            }
            out.push(parse_entry(raw)?);
        }
        Ok(Self(out))
    }

    /// Entries separated by commas, semicolons or whitespace (environment form).
    pub fn parse_list(text: &str) -> Result<Self, InvalidEntry> {
        Self::parse(text.split(|c: char| c == ',' || c == ';' || c.is_whitespace()))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Both lists together.
    pub fn merged(&self, other: &Allowlist) -> Allowlist {
        let mut all = self.0.clone();
        all.extend(other.0.iter().cloned());
        Allowlist(all)
    }

    /// Whether a connection to `ip:port`, reached through `host` (a name or `None` for an
    /// IP literal), was explicitly allowed.
    pub fn allows(&self, host: Option<&str>, ip: IpAddr, port: u16) -> bool {
        let host = host.map(normalize_host);
        self.0.iter().any(|e| {
            e.port.is_none_or(|p| p == port)
                && match &e.target {
                    Target::Net { ip: net, bits } => contains(*net, *bits, ip),
                    Target::Host { name, subdomains } => host
                        .as_deref()
                        .is_some_and(|h| host_matches(h, name, *subdomains)),
                }
        })
    }

    /// Whether `host` itself (before resolution) is named by an entry; single-label and
    /// `localhost` names are refused unless they are.
    pub fn names(&self, host: &str) -> bool {
        let host = normalize_host(host);
        self.0.iter().any(|e| match &e.target {
            Target::Host { name, subdomains } => host_matches(&host, name, *subdomains),
            Target::Net { .. } => false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn parses_entries() {
        for ok in [
            "10.0.0.0/8",
            "127.0.0.1",
            "127.0.0.1:9000",
            "[::1]:9000",
            "[::1]",
            "::1",
            "fd00::/8",
            "hooks.internal",
            "*.corp.example",
            "hooks.internal:8443",
            "trivy",
        ] {
            assert!(Allowlist::parse([ok]).is_ok(), "{ok}");
        }
        for bad in [
            "127.1",
            "0x7f.0.0.1",
            "0177.0.0.1",
            "10.0.0.0/33",
            "10.0.0.0/8:80",
            "host:0",
            "host:99999",
            "-bad.example",
            "a..b",
            "*.",
            "under_score.example",
            "[::1]x",
            "ex ample",
            "http://example.com",
        ] {
            assert!(Allowlist::parse([bad]).is_err(), "{bad}");
        }
        let many: Vec<String> = (0..=MAX_ENTRIES).map(|i| format!("h{i}.example")).collect();
        assert!(Allowlist::parse(many.iter().map(String::as_str)).is_err());
    }

    #[test]
    fn matches_addresses_hosts_and_ports() {
        let list = Allowlist::parse_list(
            "10.0.0.0/8, 127.0.0.1:9000 [::1]:7000;hooks.internal *.corp.example:8443",
        )
        .unwrap();
        assert!(list.allows(None, ip("10.1.2.3"), 80));
        assert!(list.allows(None, ip("::ffff:10.1.2.3"), 80));
        assert!(!list.allows(None, ip("11.0.0.1"), 80));
        assert!(list.allows(None, ip("127.0.0.1"), 9000));
        assert!(!list.allows(None, ip("127.0.0.1"), 9001));
        assert!(list.allows(None, ip("::1"), 7000));
        assert!(!list.allows(None, ip("::1"), 7001));
        assert!(list.allows(Some("HOOKS.internal."), ip("192.168.0.9"), 443));
        assert!(!list.allows(Some("x.hooks.internal"), ip("192.168.0.9"), 443));
        assert!(list.allows(Some("a.corp.example"), ip("172.16.0.1"), 8443));
        assert!(!list.allows(Some("a.corp.example"), ip("172.16.0.1"), 443));
        assert!(!list.allows(Some("corp.example"), ip("172.16.0.1"), 8443));
        assert!(!list.allows(Some("evilcorp.example"), ip("172.16.0.1"), 8443));
        assert!(list.names("hooks.internal"));
        assert!(!list.names("other.internal"));
        assert!(!Allowlist::default().allows(Some("x"), ip("127.0.0.1"), 80));
    }
}
