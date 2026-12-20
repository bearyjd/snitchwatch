//! Strict, bounded feed parsing.
//!
//! A feed that has any bad line, any non-UTF-8 byte, a blank body, or more than
//! the caps allow is refused as a whole, so a half-garbage body never
//! replaces a good list. Nothing here panics on any input.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::feeds::FeedFormat;

/// A network: `addr` is the masked network address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Cidr {
    pub addr: IpAddr,
    pub prefix: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    NotUtf8,
    TooLarge,
    TooManyEntries,
    /// The entries together cover more address space than any list of
    /// malware hosts plausibly does ([`MAX_COVERAGE_V4`], [`MAX_COVERAGE_V6`]).
    TooBroad,
    LineTooLong {
        line: usize,
    },
    BadLine {
        line: usize,
    },
    /// A zero-byte or whitespace-only body: a broken transfer, not a list. A
    /// body with comments but no entries is a valid empty list.
    Empty,
}

/// Largest feed body accepted (real Spamhaus DROP v4 is about 108 KiB).
pub const MAX_FEED_BODY_BYTES: usize = 4 * 1024 * 1024;
/// Most entries one feed may hold.
pub const MAX_ENTRIES_PER_FEED: usize = 50_000;
/// Longest line, comment included.
pub const MAX_LINE_BYTES: usize = 512;
/// Shortest prefixes accepted: a feed that says `0.0.0.0/0` would flag every
/// connection, so it is refused instead.
pub const MIN_PREFIX_V4: u8 = 8;
pub const MIN_PREFIX_V6: u8 = 16;
/// Most address space one feed may cover in total: 1/64 of IPv4 (in
/// addresses), 1/64 of IPv6 (in /48 blocks). Entries are added up without
/// merging, so overlapping ones count twice (conservative). Real lists are
/// orders of magnitude below this; a body above it is corrupt or hostile.
pub const MAX_COVERAGE_V4: u64 = 1 << 26;
pub const MAX_COVERAGE_V6: u64 = 1 << 42;

/// Ranges no malware feed may flag: this-network, private, CGNAT, loopback,
/// link-local, multicast and reserved space (IPv4); unspecified, loopback and
/// mapped (`::/8`), unique-local, link-local and multicast (IPv6). An entry
/// that overlaps any of them is refused, so a feed cannot make LAN traffic
/// look like malware. Documentation ranges are not listed: they are public
/// in the matcher's sense and the tests use them.
const NON_PUBLIC_V4: [(u32, u8); 10] = [
    (0x0000_0000, 8),  // 0.0.0.0/8
    (0x0a00_0000, 8),  // 10/8
    (0x6440_0000, 10), // 100.64/10
    (0x7f00_0000, 8),  // 127/8
    (0xa9fe_0000, 16), // 169.254/16
    (0xac10_0000, 12), // 172.16/12
    (0xc000_0000, 24), // 192.0.0/24: IETF protocol assignments
    (0xc0a8_0000, 16), // 192.168/16
    (0xc612_0000, 15), // 198.18/15: benchmarking
    (0xe000_0000, 3),  // 224/3: multicast and 240/4 reserved, broadcast
];
const NON_PUBLIC_V6: [(u128, u8); 4] = [
    (0, 8),              // ::/8
    (0xfc00 << 112, 7),  // fc00::/7
    (0xfe80 << 112, 10), // fe80::/10
    (0xff00 << 112, 8),  // ff00::/8
];

/// One feed entry as the matcher would accept it: an address or a CIDR with
/// no host bits, a prefix at or above the floors, and nothing that overlaps a
/// non-public range. The GUI's "deny the whole range" check calls this, so it
/// cannot disagree with what the bridge matches.
pub fn public_entry(text: &str) -> Option<Cidr> {
    let entry = parse_cidr(text).ok()?;
    (!overlaps_non_public(&entry)).then_some(entry)
}

pub fn parse(format: FeedFormat, body: &[u8]) -> Result<Vec<Cidr>, ParseError> {
    if body.len() > MAX_FEED_BODY_BYTES {
        return Err(ParseError::TooLarge);
    }
    let text = std::str::from_utf8(body).map_err(|_| ParseError::NotUtf8)?;
    let mut entries = Vec::new();
    let (mut cover_v4, mut cover_v6) = (0u64, 0u64);
    for (index, raw) in text.split('\n').enumerate() {
        let line = index + 1;
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if raw.len() > MAX_LINE_BYTES {
            return Err(ParseError::LineTooLong { line });
        }
        let parsed = match format {
            FeedFormat::IpText => parse_text_line(raw),
            FeedFormat::DropNdjson => parse_ndjson_line(raw),
        };
        match parsed {
            Ok(Some(entry)) => {
                if overlaps_non_public(&entry) {
                    return Err(ParseError::BadLine { line });
                }
                match entry.addr {
                    IpAddr::V4(_) => cover_v4 += 1u64 << (32 - u32::from(entry.prefix)),
                    IpAddr::V6(_) => cover_v6 += 1u64 << 48u32.saturating_sub(entry.prefix.into()),
                }
                if cover_v4 > MAX_COVERAGE_V4 || cover_v6 > MAX_COVERAGE_V6 {
                    return Err(ParseError::TooBroad);
                }
                entries.push(entry);
                if entries.len() > MAX_ENTRIES_PER_FEED {
                    return Err(ParseError::TooManyEntries);
                }
            }
            Ok(None) => {}
            Err(()) => return Err(ParseError::BadLine { line }),
        }
    }
    // Comments or a metadata footer with no entries: a real feed that has
    // delisted everything, a valid empty list. Nothing at all is what a broken
    // transfer looks like, so that stays a failure.
    if entries.is_empty() && text.trim().is_empty() {
        return Err(ParseError::Empty);
    }
    entries.sort_unstable();
    entries.dedup();
    Ok(entries)
}

fn parse_text_line(raw: &str) -> Result<Option<Cidr>, ()> {
    let content = raw.split(['#', ';']).next().unwrap_or("").trim();
    if content.is_empty() {
        return Ok(None);
    }
    parse_cidr(content).map(Some)
}

fn parse_ndjson_line(raw: &str) -> Result<Option<Cidr>, ()> {
    let line = raw.trim();
    if line.is_empty() {
        return Ok(None);
    }
    let value: serde_json::Value = serde_json::from_str(line).map_err(|_| ())?;
    let object = value.as_object().ok_or(())?;
    if object.get("type").and_then(|t| t.as_str()) == Some("metadata") {
        return Ok(None);
    }
    let cidr = object.get("cidr").and_then(|c| c.as_str()).ok_or(())?;
    parse_cidr(cidr).map(Some)
}

/// `1.2.3.4`, `2001:db8::1` or `1.2.3.0/24`. Host bits set are refused rather
/// than masked: `10.0.0.1/8` silently becoming all of `10/8` would widen
/// what the user is told is flagged.
fn parse_cidr(text: &str) -> Result<Cidr, ()> {
    let (addr_text, prefix_text) = match text.split_once('/') {
        Some((addr, prefix)) => (addr, Some(prefix)),
        None => (text, None),
    };
    let addr: IpAddr = addr_text.parse().map_err(|_| ())?;
    let (max, min) = match addr {
        IpAddr::V4(_) => (32u8, MIN_PREFIX_V4),
        IpAddr::V6(v6) => {
            // A mapped address never matches (lookups use the v4 form), so a
            // feed holding one is malformed for our purposes.
            if v6.to_ipv4_mapped().is_some() {
                return Err(());
            }
            (128u8, MIN_PREFIX_V6)
        }
    };
    let prefix = match prefix_text {
        None => max,
        Some(p) => {
            if p.is_empty() || p.len() > 3 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err(());
            }
            let p: u8 = p.parse().map_err(|_| ())?;
            if p > max || p < min {
                return Err(());
            }
            p
        }
    };
    let bits = to_bits(addr);
    if bits & !mask(prefix, max as u32) != 0 {
        return Err(());
    }
    Ok(Cidr { addr, prefix })
}

/// Two aligned networks overlap exactly when the shorter prefix of the two
/// contains the other.
fn overlaps_non_public(entry: &Cidr) -> bool {
    let bits = to_bits(entry.addr);
    let overlaps = |block: u128, block_prefix: u8, width: u32| {
        let shorter = entry.prefix.min(block_prefix);
        bits & mask(shorter, width) == block & mask(shorter, width)
    };
    match entry.addr {
        IpAddr::V4(_) => NON_PUBLIC_V4
            .iter()
            .any(|(block, prefix)| overlaps(u128::from(*block), *prefix, 32)),
        IpAddr::V6(_) => NON_PUBLIC_V6
            .iter()
            .any(|(block, prefix)| overlaps(*block, *prefix, 128)),
    }
}

/// The address as an integer (a v4 one in the low 32 bits).
pub(crate) fn to_bits(addr: IpAddr) -> u128 {
    match addr {
        IpAddr::V4(v4) => u128::from(u32::from(v4)),
        IpAddr::V6(v6) => u128::from(v6),
    }
}

pub(crate) fn from_bits(bits: u128, v6: bool) -> IpAddr {
    if v6 {
        IpAddr::V6(Ipv6Addr::from(bits))
    } else {
        IpAddr::V4(Ipv4Addr::from(bits as u32))
    }
}

/// The network mask for `prefix` of an address `width` bits wide.
pub(crate) fn mask(prefix: u8, width: u32) -> u128 {
    if prefix == 0 {
        0
    } else {
        (!0u128 >> (128 - u32::from(prefix))) << (width - u32::from(prefix))
    }
}

impl std::fmt::Display for Cidr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let max = if self.addr.is_ipv4() { 32 } else { 128 };
        if self.prefix == max {
            write!(f, "{}", self.addr)
        } else {
            write!(f, "{}/{}", self.addr, self.prefix)
        }
    }
}
