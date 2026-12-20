//! Fail-closed public-unicast policy, independent of presentation strings.

use std::fmt;
use std::net::IpAddr;

/// An explicitly selected IP, or an observed hostname available only for copy.
/// Row/session/generation validation belongs to the future UI snapshot layer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ResearchTarget {
    Ip(CanonicalIp),
    HostnameForCopy(String),
}

/// An eligible address. The private field prevents bypassing classification.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CanonicalIp(IpAddr);

impl CanonicalIp {
    pub fn is_ipv4(self) -> bool {
        self.0.is_ipv4()
    }
}

impl fmt::Display for CanonicalIp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ineligible {
    InvalidLiteral,
    ZoneId,
    Private,
    Loopback,
    LinkLocal,
    Shared,
    Multicast,
    Unspecified,
    Broadcast,
    Documentation,
    Benchmark,
    Transition,
    Reserved,
    Unclassified,
}

impl Ineligible {
    pub fn reason(self) -> &'static str {
        match self {
            Self::InvalidLiteral => {
                "Research unavailable: choose an unambiguous IP address literal."
            }
            Self::ZoneId => {
                "Research unavailable: scoped addresses with zone IDs are not supported."
            }
            Self::Private => "Research unavailable: this is a private address.",
            Self::Loopback => "Research unavailable: this is a loopback address.",
            Self::LinkLocal => "Research unavailable: this is a link-local address.",
            Self::Shared => "Research unavailable: this is a shared carrier-grade NAT address.",
            Self::Multicast => "Research unavailable: this is a multicast address.",
            Self::Unspecified => "Research unavailable: this is an unspecified address.",
            Self::Broadcast => "Research unavailable: this is a broadcast address.",
            Self::Documentation => {
                "Research unavailable: this address is reserved for documentation."
            }
            Self::Benchmark => "Research unavailable: this address is reserved for benchmarking.",
            Self::Transition => {
                "Research unavailable: transition and translation addresses are excluded."
            }
            Self::Reserved => {
                "Research unavailable: this is a special-purpose or reserved address."
            }
            Self::Unclassified => {
                "Research unavailable: this address is not classified as public unicast."
            }
        }
    }
}

impl fmt::Display for Ineligible {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason())
    }
}

impl std::error::Error for Ineligible {}

// Audited 2026-12-19 against IANA special-purpose registries:
// https://www.iana.org/assignments/iana-ipv4-special-registry/
// https://www.iana.org/assignments/iana-ipv6-special-registry/
// Deliberately deny entire special-purpose prefixes, including globally
// reachable exceptions (PCP/TURN/AS112/AMT/etc.). Multicast and reserved space
// are also excluded. New special allocations require a reviewed table update.
const IPV4_DENY: &[(u32, u32, Ineligible)] = &[
    (0x00000000, 8, Ineligible::Reserved),       // 0.0.0.0/8
    (0x0a000000, 8, Ineligible::Private),        // 10.0.0.0/8
    (0x64400000, 10, Ineligible::Shared),        // 100.64.0.0/10
    (0x7f000000, 8, Ineligible::Loopback),       // 127.0.0.0/8
    (0xa9fe0000, 16, Ineligible::LinkLocal),     // 169.254.0.0/16
    (0xac100000, 12, Ineligible::Private),       // 172.16.0.0/12
    (0xc0000000, 24, Ineligible::Reserved),      // 192.0.0.0/24
    (0xc0000200, 24, Ineligible::Documentation), // 192.0.2.0/24
    (0xc01fc400, 24, Ineligible::Reserved),      // 192.31.196.0/24 AS112
    (0xc034c100, 24, Ineligible::Reserved),      // 192.52.193.0/24 AMT
    (0xc0586300, 24, Ineligible::Transition),    // 192.88.99.0/24 6to4
    (0xc0a80000, 16, Ineligible::Private),       // 192.168.0.0/16
    (0xc0af3000, 24, Ineligible::Reserved),      // 192.175.48.0/24 AS112
    (0xc6120000, 15, Ineligible::Benchmark),     // 198.18.0.0/15
    (0xc6336400, 24, Ineligible::Documentation), // 198.51.100.0/24
    (0xcb007100, 24, Ineligible::Documentation), // 203.0.113.0/24
    (0xe0000000, 4, Ineligible::Multicast),      // 224.0.0.0/4
    (0xf0000000, 4, Ineligible::Reserved),       // 240.0.0.0/4
];

const IPV6_DENY: &[(u128, u32, Ineligible)] = &[
    // 64:ff9b::/96: well-known NAT64 translation prefix.
    (
        0x0064ff9b000000000000000000000000,
        96,
        Ineligible::Transition,
    ),
    // 64:ff9b:1::/48: local-use NAT64 translation prefix.
    (
        0x0064ff9b000100000000000000000000,
        48,
        Ineligible::Transition,
    ),
    (0x01000000000000000000000000000000, 64, Ineligible::Reserved), // 100::/64 discard
    (0x01000000000000010000000000000000, 64, Ineligible::Reserved), // 100:0:0:1::/64 dummy
    (
        0x20010000000000000000000000000000,
        32,
        Ineligible::Transition,
    ), // 2001::/32 Teredo
    (
        0x20010002000000000000000000000000,
        48,
        Ineligible::Benchmark,
    ), // 2001:2::/48 benchmark
    (0x20010000000000000000000000000000, 23, Ineligible::Reserved), // 2001::/23 protocol assignments
    (
        0x20010db8000000000000000000000000,
        32,
        Ineligible::Documentation,
    ), // 2001:db8::/32 documentation
    (
        0x20020000000000000000000000000000,
        16,
        Ineligible::Transition,
    ), // 2002::/16 6to4
    (0x2620004f800000000000000000000000, 48, Ineligible::Reserved), // 2620:4f:8000::/48 AS112
    (
        0x3fff0000000000000000000000000000,
        20,
        Ineligible::Documentation,
    ), // 3fff::/20 documentation
    (0x5f000000000000000000000000000000, 16, Ineligible::Reserved), // 5f00::/16 SRv6
    (0xfc000000000000000000000000000000, 7, Ineligible::Private),   // fc00::/7
    (
        0xfe800000000000000000000000000000,
        10,
        Ineligible::LinkLocal,
    ), // fe80::/10
    (0xff000000000000000000000000000000, 8, Ineligible::Multicast), // ff00::/8
];

/// Parse without trimming, DNS, brackets, ports, zones, integer/hex/octal IPv4,
/// or leading-zero IPv4. IPv6 is normalized to its standard compressed spelling.
pub fn classify_ip(input: &str) -> Result<CanonicalIp, Ineligible> {
    if input.contains('%') {
        return Err(Ineligible::ZoneId);
    }
    if input.is_empty()
        || input.len() > 45
        || !input
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b'.' || b == b':')
    {
        return Err(Ineligible::InvalidLiteral);
    }
    let parsed: IpAddr = input.parse().map_err(|_| Ineligible::InvalidLiteral)?;
    // Map BEFORE policy, so mapped private addresses cannot bypass IPv4 rules.
    let ip = match parsed {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(parsed),
        _ => parsed,
    };
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_unspecified() {
                return Err(Ineligible::Unspecified);
            }
            if v4.is_broadcast() {
                return Err(Ineligible::Broadcast);
            }
            let bits = u32::from(v4);
            for &(base, prefix, reason) in IPV4_DENY {
                if bits >> (32 - prefix) == base >> (32 - prefix) {
                    return Err(reason);
                }
            }
            // The remaining IPv4 unicast space is the explicit public class.
        }
        IpAddr::V6(v6) => {
            if v6.is_unspecified() {
                return Err(Ineligible::Unspecified);
            }
            if v6.is_loopback() {
                return Err(Ineligible::Loopback);
            }
            let bits = u128::from(v6);
            for &(base, prefix, reason) in IPV6_DENY {
                if bits >> (128 - prefix) == base >> (128 - prefix) {
                    return Err(reason);
                }
            }
            // Only currently allocated global unicast 2000::/3 is classified.
            // This also refuses IPv4-compatible, site-local and future space.
            if bits >> 125 != 1 {
                return Err(Ineligible::Unclassified);
            }
        }
    }
    Ok(CanonicalIp(ip))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4_boundaries() {
        // (immediately before, first, last, immediately after).
        for (before, first, last, after) in [
            (None, "0.0.0.0", "0.255.255.255", Some("1.0.0.0")),
            (
                Some("9.255.255.255"),
                "10.0.0.0",
                "10.255.255.255",
                Some("11.0.0.0"),
            ),
            (
                Some("100.63.255.255"),
                "100.64.0.0",
                "100.127.255.255",
                Some("100.128.0.0"),
            ),
            (
                Some("126.255.255.255"),
                "127.0.0.0",
                "127.255.255.255",
                Some("128.0.0.0"),
            ),
            (
                Some("169.253.255.255"),
                "169.254.0.0",
                "169.254.255.255",
                Some("169.255.0.0"),
            ),
            (
                Some("172.15.255.255"),
                "172.16.0.0",
                "172.31.255.255",
                Some("172.32.0.0"),
            ),
            (
                Some("191.255.255.255"),
                "192.0.0.0",
                "192.0.0.255",
                Some("192.0.1.0"),
            ),
            (
                Some("192.0.1.255"),
                "192.0.2.0",
                "192.0.2.255",
                Some("192.0.3.0"),
            ),
            (
                Some("192.31.195.255"),
                "192.31.196.0",
                "192.31.196.255",
                Some("192.31.197.0"),
            ),
            (
                Some("192.52.192.255"),
                "192.52.193.0",
                "192.52.193.255",
                Some("192.52.194.0"),
            ),
            (
                Some("192.88.98.255"),
                "192.88.99.0",
                "192.88.99.255",
                Some("192.88.100.0"),
            ),
            (
                Some("192.167.255.255"),
                "192.168.0.0",
                "192.168.255.255",
                Some("192.169.0.0"),
            ),
            (
                Some("192.175.47.255"),
                "192.175.48.0",
                "192.175.48.255",
                Some("192.175.49.0"),
            ),
            (
                Some("198.17.255.255"),
                "198.18.0.0",
                "198.19.255.255",
                Some("198.20.0.0"),
            ),
            (
                Some("198.51.99.255"),
                "198.51.100.0",
                "198.51.100.255",
                Some("198.51.101.0"),
            ),
            (
                Some("203.0.112.255"),
                "203.0.113.0",
                "203.0.113.255",
                Some("203.0.114.0"),
            ),
            (
                Some("223.255.255.255"),
                "224.0.0.0",
                "239.255.255.255",
                None,
            ),
            (None, "240.0.0.0", "255.255.255.255", None),
        ] {
            for ip in [first, last] {
                assert!(classify_ip(ip).is_err(), "{ip}");
            }
            for ip in [before, after].into_iter().flatten() {
                assert!(classify_ip(ip).is_ok(), "{ip}");
            }
        }
        // Adjacent multicast/reserved ranges have no eligible separating IP.
        assert_eq!(classify_ip("239.255.255.255"), Err(Ineligible::Multicast));
        assert_eq!(classify_ip("240.0.0.0"), Err(Ineligible::Reserved));
    }

    #[test]
    fn ipv6_boundaries() {
        for (before, first, last, after, outside_public) in [
            (
                "2000:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
                "2001::",
                "2001:1ff:ffff:ffff:ffff:ffff:ffff:ffff",
                "2001:200::",
                true,
            ),
            (
                "2001:db7:ffff:ffff:ffff:ffff:ffff:ffff",
                "2001:db8::",
                "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff",
                "2001:db9::",
                true,
            ),
            (
                "2001:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
                "2002::",
                "2002:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
                "2003::",
                true,
            ),
            (
                "2620:4f:7fff:ffff:ffff:ffff:ffff:ffff",
                "2620:4f:8000::",
                "2620:4f:8000:ffff:ffff:ffff:ffff:ffff",
                "2620:4f:8001::",
                true,
            ),
            (
                "3ffe:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
                "3fff::",
                "3fff:fff:ffff:ffff:ffff:ffff:ffff:ffff",
                "3fff:1000::",
                true,
            ),
            (
                "64:ff9a:ffff:ffff:ffff:ffff:ffff:ffff",
                "64:ff9b::",
                "64:ff9b::ffff:ffff",
                "64:ff9b::1:0:0",
                false,
            ),
            (
                "64:ff9b:0:ffff:ffff:ffff:ffff:ffff",
                "64:ff9b:1::",
                "64:ff9b:1:ffff:ffff:ffff:ffff:ffff",
                "64:ff9b:2::",
                false,
            ),
            (
                "fbff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
                "fc00::",
                "fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
                "fe00::",
                false,
            ),
            (
                "fe7f:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
                "fe80::",
                "febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
                "fec0::",
                false,
            ),
        ] {
            for ip in [first, last] {
                assert!(classify_ip(ip).is_err(), "{ip}");
            }
            for ip in [before, after] {
                assert_eq!(classify_ip(ip).is_ok(), outside_public, "{ip}");
            }
        }
        for ip in [
            "::",
            "::1",
            "::2",
            "feff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "ff00::",
            "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "1fff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "4000::",
            "2001::ffff:ffff:ffff:ffff:ffff:ffff",
            "2001:1::",
            "2001:1:ffff:ffff:ffff:ffff:ffff:ffff",
            "2001:2::",
            "2001:2:0:ffff:ffff:ffff:ffff:ffff",
            "2001:2:1::",
        ] {
            assert!(classify_ip(ip).is_err(), "{ip}");
        }
        assert!(classify_ip("2000::").is_ok());
        assert!(classify_ip("3fff:ffff:ffff:ffff:ffff:ffff:ffff:ffff").is_ok());
    }

    #[test]
    fn literals_and_normalization() {
        for input in [
            "",
            "example.org",
            " 8.8.8.8",
            "8.8.8.8\n",
            "8.8.8.8:53",
            "[2606:4700::1111]",
            "1.1.1",
            "134744072",
            "0x08080808",
            "010.0.0.1",
            "8.008.8.8",
            "8.8.8.256",
            "8.8.8.-1",
            "+8.8.8.8",
            "2001:::1",
            "::ffff:010.0.0.1",
            "fe80::1%eth0",
            "2606:4700::1111%2",
            "８.8.8.8",
        ] {
            assert!(classify_ip(input).is_err(), "{input:?}");
        }
        assert_eq!(classify_ip("::ffff:10.0.0.1"), Err(Ineligible::Private));
        assert_eq!(classify_ip("::ffff:a00:1"), Err(Ineligible::Private));
        assert_eq!(
            classify_ip("::ffff:8.8.8.8").unwrap().to_string(),
            "8.8.8.8"
        );
        assert_eq!(
            classify_ip("::ffff:808:808").unwrap().to_string(),
            "8.8.8.8"
        );
        assert_eq!(
            classify_ip("2606:4700:0000:0000:0000:0000:0000:1111")
                .unwrap()
                .to_string(),
            "2606:4700::1111"
        );
        assert_eq!(
            classify_ip("2606:4700::ABCD").unwrap().to_string(),
            "2606:4700::abcd"
        );
    }
}
