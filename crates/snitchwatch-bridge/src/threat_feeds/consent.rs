//! What a saved consent is bound to: the list of feeds the user was shown.
//!
//! The consent text id says which words were agreed to; this digest says
//! which hosts those words covered. Adding or changing a row of
//! [`FEEDS`](super::feeds::FEEDS) changes it, so a saved choice made for the
//! old list no longer counts and nothing is fetched until the user has seen
//! the new list and agreed again.
//!
//! The digest is over the (id, URL) pairs, sorted, so reordering rows (which
//! changes nothing that is fetched) is not a new consent. A GUI computes it
//! from the ids and URLs it rendered with [`feeds_digest`]; the bridge never
//! fills it in for a click.

use sha2::{Digest, Sha256};

use super::feeds::FEEDS;

const DOMAIN: &[u8] = b"snitchwatch threat feeds consent v1\n";

/// Lower-case hex SHA-256 of the sorted (feed id, URL) pairs.
pub fn feeds_digest<'a>(feeds: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut pairs: Vec<(&str, &str)> = feeds.into_iter().collect();
    pairs.sort_unstable();
    let mut hash = Sha256::new();
    hash.update(DOMAIN);
    for (id, url) in pairs {
        // Length-prefixed, so no id and URL can be shifted into each other.
        for part in [id, url] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part.as_bytes());
        }
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The digest of this bridge's own feed table.
pub fn current_digest() -> String {
    feeds_digest(FEEDS.iter().map(|feed| (feed.id, feed.url)))
}

/// Whether `text` has the shape of a digest (64 lower-case hex digits).
pub fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
