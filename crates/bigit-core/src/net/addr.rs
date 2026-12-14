//! Address classification for the SSRF guard (SECURITY.md §4): only public unicast
//! addresses are reachable by default. IPv4-mapped, IPv4-compatible, NAT64 and 6to4 IPv6
//! forms are judged by the IPv4 address they carry.
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Why an address is not a public unicast destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block {
    Unspecified,
    Loopback,
    /// RFC 1918 and IPv6 unique local addresses (fc00::/7).
    Private,
    /// 100.64.0.0/10 (RFC 6598).
    CarrierNat,
    /// 169.254.0.0/16 (including the 169.254.169.254 metadata service) and fe80::/10.
    LinkLocal,
    /// Deprecated IPv6 site-local fec0::/10.
    SiteLocal,
    Multicast,
    Broadcast,
    /// Documentation and benchmarking ranges.
    Documentation,
    /// Protocol assignments, tunnels and every other special-purpose or unallocated range.
    Reserved,
}

impl Block {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Loopback => "loopback",
            Self::Private => "private",
            Self::CarrierNat => "carrier_nat",
            Self::LinkLocal => "link_local",
            Self::SiteLocal => "site_local",
            Self::Multicast => "multicast",
            Self::Broadcast => "broadcast",
            Self::Documentation => "documentation",
            Self::Reserved => "reserved",
        }
    }

    /// Never a valid destination, even when an administrator allowlists it.
    pub fn always(self) -> bool {
        matches!(self, Self::Unspecified | Self::Multicast | Self::Broadcast)
    }
}

fn in_v4(ip: u32, net: [u8; 4], bits: u32) -> bool {
    let net = u32::from_be_bytes(net);
    let mask = if bits == 0 {
        0
    } else {
        u32::MAX << (32 - bits)
    };
    ip & mask == net & mask
}

/// `None` for a public unicast IPv4 address.
pub fn classify_v4(ip: Ipv4Addr) -> Option<Block> {
    let n = u32::from(ip);
    if n == u32::MAX {
        return Some(Block::Broadcast);
    }
    const TABLE: [([u8; 4], u32, Block); 18] = [
        ([0, 0, 0, 0], 8, Block::Unspecified),
        ([10, 0, 0, 0], 8, Block::Private),
        ([100, 64, 0, 0], 10, Block::CarrierNat),
        ([127, 0, 0, 0], 8, Block::Loopback),
        ([169, 254, 0, 0], 16, Block::LinkLocal),
        ([172, 16, 0, 0], 12, Block::Private),
        ([192, 0, 0, 0], 24, Block::Reserved),
        ([192, 0, 2, 0], 24, Block::Documentation),
        ([192, 31, 196, 0], 24, Block::Reserved),
        ([192, 52, 193, 0], 24, Block::Reserved),
        ([192, 88, 99, 0], 24, Block::Reserved),
        ([192, 168, 0, 0], 16, Block::Private),
        ([192, 175, 48, 0], 24, Block::Reserved),
        ([198, 18, 0, 0], 15, Block::Documentation),
        ([198, 51, 100, 0], 24, Block::Documentation),
        ([203, 0, 113, 0], 24, Block::Documentation),
        ([224, 0, 0, 0], 4, Block::Multicast),
        ([240, 0, 0, 0], 4, Block::Reserved),
    ];
    TABLE
        .iter()
        .find(|(net, bits, _)| in_v4(n, *net, *bits))
        .map(|(_, _, b)| *b)
}

fn in_v6(ip: u128, net: u128, bits: u32) -> bool {
    let mask = if bits == 0 {
        0
    } else {
        u128::MAX << (128 - bits)
    };
    ip & mask == net & mask
}

/// `None` for a public unicast IPv6 address (inside 2000::/3 and outside every
/// special-purpose block).
pub fn classify_v6(ip: Ipv6Addr) -> Option<Block> {
    let n = u128::from(ip);
    if n == 0 {
        return Some(Block::Unspecified);
    }
    if n == 1 {
        return Some(Block::Loopback);
    }
    // ::ffff:a.b.c.d (mapped) and ::a.b.c.d (deprecated compatible form).
    if let Some(v4) = ip.to_ipv4_mapped() {
        return classify_v4(v4);
    }
    if n >> 32 == 0 {
        return Some(classify_v4(Ipv4Addr::from(n as u32)).unwrap_or(Block::Reserved));
    }
    // NAT64 well-known prefix 64:ff9b::/96: the embedded IPv4 address decides.
    if in_v6(n, 0x0064_ff9b_0000_0000_0000_0000_0000_0000, 96) {
        return classify_v4(Ipv4Addr::from(n as u32));
    }
    // 6to4 2002::/16 (deprecated) embeds an IPv4 address in bits 16..48; the whole prefix
    // is refused, and the embedded address names the reason when it is special.
    if in_v6(n, 0x2002_0000_0000_0000_0000_0000_0000_0000, 16) {
        let v4 = Ipv4Addr::from(((n >> 80) & 0xffff_ffff) as u32);
        return Some(classify_v4(v4).unwrap_or(Block::Reserved));
    }
    const TABLE: [(u128, u32, Block); 11] = [
        (0xff00 << 112, 8, Block::Multicast),
        (0xfe80 << 112, 10, Block::LinkLocal),
        (0xfec0 << 112, 10, Block::SiteLocal),
        (0xfc00 << 112, 7, Block::Private),
        // NAT64 local-use prefix (RFC 8215).
        (0x0064_ff9b_0001 << 80, 48, Block::Reserved),
        // Discard-only (RFC 6666).
        (0x0100 << 112, 64, Block::Reserved),
        // IETF protocol assignments: Teredo, ORCHID, AS112, AMT, …
        (0x2001 << 112, 23, Block::Reserved),
        (0x2001_0db8 << 96, 32, Block::Documentation),
        (0x3fff << 112, 20, Block::Documentation),
        // SRv6 SIDs (RFC 9602).
        (0x5f00 << 112, 16, Block::Reserved),
        // Everything outside global unicast 2000::/3.
        (0, 0, Block::Reserved),
    ];
    if in_v6(n, 0x2000 << 112, 3) {
        return TABLE[..10]
            .iter()
            .find(|(net, bits, _)| in_v6(n, *net, *bits))
            .map(|(_, _, b)| *b);
    }
    TABLE
        .iter()
        .find(|(net, bits, _)| in_v6(n, *net, *bits))
        .map(|(_, _, b)| *b)
}

/// `None` when `ip` is a public unicast address.
pub fn classify(ip: IpAddr) -> Option<Block> {
    match ip {
        IpAddr::V4(v4) => classify_v4(v4),
        IpAddr::V6(v6) => classify_v6(v6),
    }
}

/// The IPv4 address for mapped IPv6 forms, so allowlist entries match either spelling.
pub fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification_table() {
        let cases: &[(&str, Option<Block>)] = &[
            // Public.
            ("1.1.1.1", None),
            ("8.8.8.8", None),
            ("93.184.216.34", None),
            ("100.63.255.255", None),
            ("100.128.0.0", None),
            ("172.15.255.255", None),
            ("172.32.0.0", None),
            ("192.169.0.1", None),
            ("223.255.255.255", None),
            ("2606:4700:4700::1111", None),
            ("2a00:1450:4001:80b::200e", None),
            ("64:ff9b::808:808", None),
            ("2002:808:808::1", Some(Block::Reserved)),
            // IPv4 special ranges.
            ("0.0.0.0", Some(Block::Unspecified)),
            ("0.1.2.3", Some(Block::Unspecified)),
            ("10.0.0.1", Some(Block::Private)),
            ("10.255.255.255", Some(Block::Private)),
            ("100.64.0.1", Some(Block::CarrierNat)),
            ("100.127.255.255", Some(Block::CarrierNat)),
            ("127.0.0.1", Some(Block::Loopback)),
            ("127.255.255.254", Some(Block::Loopback)),
            ("169.254.169.254", Some(Block::LinkLocal)),
            ("169.254.0.1", Some(Block::LinkLocal)),
            ("172.16.0.1", Some(Block::Private)),
            ("172.31.255.255", Some(Block::Private)),
            ("192.0.0.170", Some(Block::Reserved)),
            ("192.0.2.1", Some(Block::Documentation)),
            ("192.88.99.1", Some(Block::Reserved)),
            ("192.168.1.1", Some(Block::Private)),
            ("198.18.0.1", Some(Block::Documentation)),
            ("198.19.255.255", Some(Block::Documentation)),
            ("198.51.100.7", Some(Block::Documentation)),
            ("203.0.113.9", Some(Block::Documentation)),
            ("224.0.0.1", Some(Block::Multicast)),
            ("239.255.255.250", Some(Block::Multicast)),
            ("240.0.0.1", Some(Block::Reserved)),
            ("255.255.255.255", Some(Block::Broadcast)),
            // IPv6 special ranges.
            ("::", Some(Block::Unspecified)),
            ("::1", Some(Block::Loopback)),
            ("::ffff:127.0.0.1", Some(Block::Loopback)),
            ("::ffff:7f00:1", Some(Block::Loopback)),
            ("::ffff:10.1.2.3", Some(Block::Private)),
            ("::ffff:169.254.169.254", Some(Block::LinkLocal)),
            ("::127.0.0.1", Some(Block::Loopback)),
            ("::8.8.8.8", Some(Block::Reserved)),
            ("64:ff9b::7f00:1", Some(Block::Loopback)),
            ("64:ff9b::a9fe:a9fe", Some(Block::LinkLocal)),
            ("64:ff9b:1::1", Some(Block::Reserved)),
            ("2002:7f00:1::1", Some(Block::Loopback)),
            ("2002:a00:1::", Some(Block::Private)),
            ("fc00::1", Some(Block::Private)),
            ("fd12:3456::1", Some(Block::Private)),
            ("fe80::1", Some(Block::LinkLocal)),
            ("febf::1", Some(Block::LinkLocal)),
            ("fec0::1", Some(Block::SiteLocal)),
            ("ff02::1", Some(Block::Multicast)),
            ("100::1", Some(Block::Reserved)),
            ("2001::1", Some(Block::Reserved)),
            ("2001:10::1", Some(Block::Reserved)),
            ("2001:db8::1", Some(Block::Documentation)),
            ("3fff::1", Some(Block::Documentation)),
            ("5f00::1", Some(Block::Reserved)),
            ("4000::1", Some(Block::Reserved)),
            ("1::1", Some(Block::Reserved)),
        ];
        for (text, expected) in cases {
            let ip: IpAddr = text.parse().unwrap();
            assert_eq!(classify(ip), *expected, "{text}");
        }
    }

    #[test]
    fn always_blocked() {
        assert!(Block::Unspecified.always());
        assert!(Block::Multicast.always());
        assert!(!Block::Loopback.always());
        assert_eq!(
            canonical("::ffff:10.0.0.1".parse().unwrap()),
            "10.0.0.1".parse::<IpAddr>().unwrap()
        );
    }
}
