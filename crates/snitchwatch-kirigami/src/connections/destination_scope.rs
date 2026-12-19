//! The reverse pivot's scope: one destination, matched exactly by the same
//! group keys the grouped list uses (`grouping::domain_key` / `host_key`), so
//! "the apps that connected to X" is exactly what X's group row holds. A
//! session-only part of [`super::filter::ConnectionFilter`], like
//! [`super::geo_scope::GeoScope`]. Unlike the `host:` search term (a substring
//! over host and IP) it never matches a lookalike (`a.com` vs `data.com`).
use super::grouping::{domain_key, host_key};
use snitchwatch_bridge::ws_messages::ConnectionRow;

/// Longest key accepted: well above any DNS name or IP literal.
const MAX_KEY_LEN: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DestinationScope {
    /// A registrable domain (a level-1 group): `domain_key(row) == key`.
    Domain(String),
    /// One host or bare IP (a level-2 group, or a plain row):
    /// `host_key(row) == key`.
    Host(String),
}

impl DestinationScope {
    /// `None` for an unknown kind or an empty / oversized key.
    pub fn parse(kind: &str, key: &str) -> Option<Self> {
        if key.trim().is_empty() || key.len() > MAX_KEY_LEN {
            return None;
        }
        match kind {
            "domain" => Some(Self::Domain(key.to_string())),
            "host" => Some(Self::Host(key.to_string())),
            _ => None,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Domain(_) => "domain",
            Self::Host(_) => "host",
        }
    }

    pub fn key(&self) -> &str {
        match self {
            Self::Domain(key) | Self::Host(key) => key,
        }
    }

    pub fn matches(&self, row: &ConnectionRow) -> bool {
        match self {
            Self::Domain(key) => domain_key(row) == *key,
            Self::Host(key) => host_key(row) == *key,
        }
    }
}

#[cfg(test)]
mod tests;
