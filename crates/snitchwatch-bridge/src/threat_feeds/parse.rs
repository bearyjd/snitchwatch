//! Strict, bounded feed parsing. Placeholder: implemented after its tests.

use std::net::IpAddr;

use super::feeds::FeedFormat;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Cidr {
    pub addr: IpAddr,
    pub prefix: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    NotUtf8,
    TooLarge,
    TooManyEntries,
    LineTooLong { line: usize },
    BadLine { line: usize },
    Empty,
}

pub const MAX_FEED_BODY_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_ENTRIES_PER_FEED: usize = 50_000;
pub const MAX_LINE_BYTES: usize = 256;
pub const MIN_PREFIX_V4: u8 = 8;
pub const MIN_PREFIX_V6: u8 = 16;

pub fn parse(_format: FeedFormat, _body: &[u8]) -> Result<Vec<Cidr>, ParseError> {
    todo!("slice 1 parser")
}

impl std::fmt::Display for Cidr {
    fn fmt(&self, _f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        todo!()
    }
}
