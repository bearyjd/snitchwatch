//! In-memory prefix matcher. Placeholder: implemented after its tests.

use std::net::IpAddr;

use super::parse::Cidr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    /// Index into `feeds::FEEDS`.
    pub feed: usize,
    pub entry: Cidr,
}

#[derive(Debug, Default)]
pub struct Matcher {}

impl Matcher {
    pub fn build(_feeds: &[(usize, &[Cidr])]) -> Matcher {
        todo!()
    }
    pub fn lookup(&self, _ip: IpAddr) -> Option<Hit> {
        todo!()
    }
    pub fn lookup_str(&self, _ip: &str) -> Option<Hit> {
        todo!()
    }
    pub fn len(&self) -> usize {
        todo!()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
