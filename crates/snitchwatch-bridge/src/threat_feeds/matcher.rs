//! In-memory prefix matcher.
//!
//! Per address family, one sorted `Vec` per prefix length that occurs. A
//! lookup masks the address for each present length (longest first) and
//! binary-searches, so the most specific entry wins and nested networks from
//! several feeds all resolve. No dependency, no merging, and every hit still
//! names its feed and original entry.

use std::net::IpAddr;

use super::parse::{from_bits, mask, to_bits, Cidr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    /// Index into `feeds::FEEDS`.
    pub feed: usize,
    pub entry: Cidr,
}

#[derive(Debug, Default)]
struct Level {
    prefix: u8,
    /// Sorted by (masked network, feed index).
    nets: Vec<(u128, u16)>,
}

#[derive(Debug, Default)]
struct Table {
    /// Longest prefix first.
    levels: Vec<Level>,
}

#[derive(Debug, Default)]
pub struct Matcher {
    v4: Table,
    v6: Table,
}

impl Table {
    fn build(mut entries: Vec<(u8, u128, u16)>) -> Table {
        entries.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        entries.dedup();
        let mut levels: Vec<Level> = Vec::new();
        for (prefix, net, feed) in entries {
            match levels.last_mut() {
                Some(level) if level.prefix == prefix => level.nets.push((net, feed)),
                _ => levels.push(Level {
                    prefix,
                    nets: vec![(net, feed)],
                }),
            }
        }
        Table { levels }
    }

    fn lookup(&self, bits: u128, width: u32) -> Option<(usize, u8, u128)> {
        for level in &self.levels {
            let net = bits & mask(level.prefix, width);
            let at = level.nets.partition_point(|(n, _)| *n < net);
            if let Some((found, feed)) = level.nets.get(at) {
                if *found == net {
                    return Some((usize::from(*feed), level.prefix, net));
                }
            }
        }
        None
    }

    fn len(&self) -> usize {
        self.levels.iter().map(|l| l.nets.len()).sum()
    }
}

/// The IPv4 address a NAT64 (`64:ff9b::/96`, RFC 6052 well-known prefix) or
/// 6to4 (`2002::/16`) address carries, which is where the traffic really
/// goes; any other address as it is.
fn embedded_v4(ip: IpAddr) -> IpAddr {
    let IpAddr::V6(v6) = ip else {
        return ip;
    };
    let bits = u128::from(v6);
    if bits >> 32 == 0x0064_ff9b_u128 << 64 {
        return from_bits(bits & 0xffff_ffff, false);
    }
    if bits >> 112 == 0x2002 {
        return from_bits((bits >> 80) & 0xffff_ffff, false);
    }
    ip
}

impl Matcher {
    /// `(feed index, that feed's entries)`.
    pub fn build(feeds: &[(usize, &[Cidr])]) -> Matcher {
        let (mut v4, mut v6) = (Vec::new(), Vec::new());
        for (feed, entries) in feeds {
            let Ok(feed) = u16::try_from(*feed) else {
                continue;
            };
            for entry in *entries {
                let row = (entry.prefix, to_bits(entry.addr), feed);
                if entry.addr.is_ipv4() {
                    v4.push(row);
                } else {
                    v6.push(row);
                }
            }
        }
        Matcher {
            v4: Table::build(v4),
            v6: Table::build(v6),
        }
    }

    pub fn lookup(&self, ip: IpAddr) -> Option<Hit> {
        let ip = ip.to_canonical();
        // Where the traffic really goes first; a NAT64 or 6to4 address that
        // no IPv4 entry covers is still an IPv6 address a list may name.
        let inner = embedded_v4(ip);
        if inner != ip {
            if let Some(hit) = self.lookup_exact(inner) {
                return Some(hit);
            }
        }
        self.lookup_exact(ip)
    }

    fn lookup_exact(&self, ip: IpAddr) -> Option<Hit> {
        let (table, width) = if ip.is_ipv4() {
            (&self.v4, 32)
        } else {
            (&self.v6, 128)
        };
        let (feed, prefix, net) = table.lookup(to_bits(ip), width)?;
        Some(Hit {
            feed,
            entry: Cidr {
                addr: from_bits(net, ip.is_ipv6()),
                prefix,
            },
        })
    }

    /// A connection's `dst_ip` text. Anything that is not a bare IP address
    /// (empty, a hostname, a CIDR, a zone id) is skipped.
    pub fn lookup_str(&self, ip: &str) -> Option<Hit> {
        self.lookup(ip.parse().ok()?)
    }

    pub fn len(&self) -> usize {
        self.v4.len() + self.v6.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
