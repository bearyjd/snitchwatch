//! Strict, bounded feed parsing.
//!
//! A feed that has any bad line, any non-UTF-8 byte, no entries, or more than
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
    LineTooLong {
        line: usize,
    },
    BadLine {
        line: usize,
    },
    /// No entries at all: a comment-only or empty body is not a list.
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

pub fn parse(format: FeedFormat, body: &[u8]) -> Result<Vec<Cidr>, ParseError> {
    if body.len() > MAX_FEED_BODY_BYTES {
        return Err(ParseError::TooLarge);
    }
    let text = std::str::from_utf8(body).map_err(|_| ParseError::NotUtf8)?;
    let mut entries = Vec::new();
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
                entries.push(entry);
                if entries.len() > MAX_ENTRIES_PER_FEED {
                    return Err(ParseError::TooManyEntries);
                }
            }
            Ok(None) => {}
            Err(()) => return Err(ParseError::BadLine { line }),
        }
    }
    if entries.is_empty() {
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
