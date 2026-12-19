//! Where feed bodies come from. Production uses the blocklists' guarded
//! https client (one fetch path, not a second one); tests inject a fake.

use crate::blocklists::fetch_guard::is_allowed_fetch_target;
use crate::blocklists::fetcher::{build_client, fetch_body_checked};

use super::parse::MAX_FEED_BODY_BYTES;

// clippy's `double_must_use` fires on async_trait's generated methods, as for
// `BlocklistFetch`.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait ThreatFeedFetch: Send + Sync + 'static {
    /// The raw body of a plain HTTPS GET, or a user-facing reason.
    async fn fetch(&self, url: &str) -> Result<Vec<u8>, String>;
}

pub struct HttpsFeedFetcher {
    client: reqwest::Client,
}

impl HttpsFeedFetcher {
    pub fn new() -> Self {
        Self {
            client: build_client(),
        }
    }
}

impl Default for HttpsFeedFetcher {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl ThreatFeedFetch for HttpsFeedFetcher {
    async fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        fetch_body_checked(
            &self.client,
            url,
            MAX_FEED_BODY_BYTES as u64,
            is_allowed_fetch_target,
        )
        .await
    }
}
