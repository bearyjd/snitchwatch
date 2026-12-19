//! The threat feed service: consent, refresh schedule, matcher and findings.
//!
//! Off until the user enables it. While off it fetches nothing, observes
//! nothing and holds nothing. `observe` is synchronous and cheap (one short
//! lock, no I/O); everything slow (fetch, parse of a large body, files) runs
//! outside the lock.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;
use tracing::{debug, info, warn};

use super::feeds::{FeedFormat, FEEDS};
use super::fetch::ThreatFeedFetch;
use super::findings::{ConnectionSummary, Finding, Ring, FINDINGS_CAP};
use super::matcher::Matcher;
use super::parse::{parse, Cidr, ParseError};
use super::store::{Consent, Store};
use crate::translator::verdict::sanitize_for_display;
use crate::ws_messages::{
    ClientMessage, ConnectionRow, ServerMessage, ThreatFeedStatus, ThreatFeedsOutcome,
    ThreatFeedsStatus, THREAT_FEEDS_CONSENT_TEXT_ID,
};

/// How often a feed is fetched, before jitter.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(6 * 3600);
/// Up to this much of the interval is added at random, so bridges do not
/// all call the feed hosts on the same minute.
pub const JITTER_PERCENT: u64 = 15;
/// The least time between two fetches of one feed, however they come about
/// (a failure, or switching it off and on). Spamhaus asks for no more than
/// one automatic fetch an hour.
pub const MIN_GAP: Duration = Duration::from_secs(60 * 60);
/// Wait after the first, second and later failures of one feed.
pub const BACKOFF: [Duration; 3] = [
    MIN_GAP,
    Duration::from_secs(2 * 60 * 60),
    Duration::from_secs(4 * 60 * 60),
];
/// Bodies at most this big are parsed in place rather than on a blocking
/// thread (the real feeds are far smaller).
const INLINE_PARSE_BYTES: usize = 64 * 1024;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

#[derive(Default)]
struct FeedState {
    entries: Vec<Cidr>,
    updated_ms: Option<i64>,
    attempt_ms: Option<i64>,
    error: Option<String>,
    failures: u32,
    /// `None`: due now.
    next_try: Option<Instant>,
}

#[derive(Default)]
struct Inner {
    enabled: bool,
    feeds: Vec<FeedState>,
    matcher: Matcher,
    ring: Ring,
    /// When each feed was last fetched. Kept across off and on, so that
    /// switching cannot be used to fetch more often than `MIN_GAP`.
    last_fetch: Vec<Option<Instant>>,
}

pub struct ThreatFeeds {
    inner: Mutex<Inner>,
    fetcher: Arc<dyn ThreatFeedFetch>,
    store: Option<Store>,
    clock: Clock,
    wake: Notify,
    /// One refresh pass at a time.
    pass: tokio::sync::Mutex<()>,
}

pub fn system_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
    })
}

fn jittered(base: Duration) -> Duration {
    let max = base.as_secs() * JITTER_PERCENT / 100;
    base + Duration::from_secs(if max == 0 {
        0
    } else {
        rand::random::<u64>() % (max + 1)
    })
}

fn reason_for(error: &ParseError) -> &'static str {
    match error {
        ParseError::TooLarge | ParseError::TooManyEntries | ParseError::LineTooLong { .. } => {
            "The feed is larger than Snitchwatch accepts"
        }
        _ => "The feed wasn't in the expected format",
    }
}

/// The choice or the saved lists could not be written or removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateError;

impl ThreatFeeds {
    pub fn new(fetcher: Arc<dyn ThreatFeedFetch>, store: Option<Store>) -> Arc<Self> {
        Self::with_clock(fetcher, store, system_clock())
    }

    /// Loads the saved consent and lists, if a store has them.
    pub fn with_clock(
        fetcher: Arc<dyn ThreatFeedFetch>,
        store: Option<Store>,
        clock: Clock,
    ) -> Arc<Self> {
        let mut inner = Inner {
            feeds: FEEDS.iter().map(|_| FeedState::default()).collect(),
            last_fetch: vec![None; FEEDS.len()],
            ..Inner::default()
        };
        let consented = store
            .as_ref()
            .and_then(Store::load_consent)
            .is_some_and(|c| c.enabled && c.consent_text_id == THREAT_FEEDS_CONSENT_TEXT_ID);
        if consented {
            inner.enabled = true;
            let now_ms = clock();
            let now = Instant::now();
            for (i, feed) in FEEDS.iter().enumerate() {
                let Some((fetched_ms, entries)) = store.as_ref().and_then(|s| s.load_feed(feed.id))
                else {
                    continue;
                };
                let age = Duration::from_millis(u64::try_from(now_ms - fetched_ms).unwrap_or(0));
                let state = &mut inner.feeds[i];
                state.entries = entries;
                state.updated_ms = Some(fetched_ms);
                state.next_try = REFRESH_INTERVAL.checked_sub(age).map(|left| now + left);
            }
            rebuild(&mut inner);
            info!("threat feeds are on (saved choice)");
        }
        Arc::new(Self {
            inner: Mutex::new(inner),
            fetcher,
            store,
            clock,
            wake: Notify::new(),
            pass: tokio::sync::Mutex::new(()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_enabled(&self) -> bool {
        self.lock().enabled
    }

    pub fn status(&self) -> ThreatFeedsStatus {
        status_of(&self.lock(), self.store.is_some())
    }

    pub fn findings(&self) -> Vec<Finding> {
        self.lock().ring.snapshot()
    }

    /// Check one NEW connection destination against the live lists.
    pub fn observe(&self, row: &ConnectionRow) {
        let mut inner = self.lock();
        if !inner.enabled || inner.matcher.is_empty() {
            return;
        }
        let Some(hit) = inner.matcher.lookup_str(&row.dst_ip) else {
            return;
        };
        let feed = &FEEDS[hit.feed];
        let now = (self.clock)();
        let list_updated_ms = inner.feeds[hit.feed].updated_ms.unwrap_or(0);
        inner.ring.record(Finding {
            id: 0,
            feed_id: feed.id.to_owned(),
            feed_name: feed.name.to_owned(),
            matched_entry: hit.entry.to_string(),
            list_updated_ms,
            first_seen_ms: now,
            last_seen_ms: now,
            count: 1,
            connection: ConnectionSummary {
                // Attacker-influenced text: neutralized before it is kept.
                process: sanitize_for_display(&row.process, 128),
                process_path: row
                    .process_path
                    .as_deref()
                    .map(|p| sanitize_for_display(p, 512)),
                dst_ip: sanitize_for_display(&row.dst_ip, 64),
                dst_host: sanitize_for_display(&row.dst_host, 253),
                dst_port: row.dst_port,
                protocol: sanitize_for_display(&row.protocol, 16),
                action: row.action.as_deref().map(|a| sanitize_for_display(a, 16)),
            },
        });
    }

    pub async fn enable(&self) -> Result<(), StateError> {
        if self.is_enabled() {
            return Ok(());
        }
        if let Some(store) = self.store.clone() {
            let consent = Consent {
                enabled: true,
                consent_text_id: THREAT_FEEDS_CONSENT_TEXT_ID.to_owned(),
                accepted_ms: (self.clock)(),
            };
            let saved = tokio::task::spawn_blocking(move || store.save_consent(&consent)).await;
            if !matches!(saved, Ok(Ok(()))) {
                warn!("threat feeds: could not save the choice; staying off");
                return Err(StateError);
            }
        }
        {
            let mut inner = self.lock();
            inner.enabled = true;
            inner.feeds = FEEDS.iter().map(|_| FeedState::default()).collect();
            let now = Instant::now();
            let inner = &mut *inner;
            for (state, last) in inner.feeds.iter_mut().zip(&inner.last_fetch) {
                state.next_try = last.map(|at| at + MIN_GAP).filter(|at| *at > now);
            }
        }
        info!("threat feeds turned on");
        self.wake.notify_one();
        Ok(())
    }

    /// Off, in memory first: lists, matcher and findings are dropped. `Err`
    /// when the saved files could not all be removed.
    pub async fn disable(&self) -> Result<(), StateError> {
        {
            let mut inner = self.lock();
            inner.enabled = false;
            inner.feeds = FEEDS.iter().map(|_| FeedState::default()).collect();
            inner.matcher = Matcher::default();
            inner.ring.clear();
        }
        info!("threat feeds turned off");
        self.wake.notify_one();
        let Some(store) = self.store.clone() else {
            return Ok(());
        };
        match tokio::task::spawn_blocking(move || store.remove_all()).await {
            Ok(Ok(())) => Ok(()),
            _ => {
                warn!("threat feeds: could not remove the saved files");
                Err(StateError)
            }
        }
    }

    /// Fetch every feed that is due, then say when the next one will be.
    /// `None` while off.
    pub async fn tick(&self) -> Option<Instant> {
        let _pass = self.pass.lock().await;
        for index in 0..FEEDS.len() {
            let due = {
                let inner = self.lock();
                if !inner.enabled {
                    return None;
                }
                inner.feeds[index]
                    .next_try
                    .is_none_or(|at| at <= Instant::now())
            };
            if due {
                self.refresh_one(index).await;
            }
        }
        let inner = self.lock();
        if !inner.enabled {
            return None;
        }
        inner.feeds.iter().filter_map(|f| f.next_try).min()
    }

    async fn refresh_one(&self, index: usize) {
        let feed = &FEEDS[index];
        debug!(feed = feed.id, "threat feed fetch");
        self.lock().last_fetch[index] = Some(Instant::now());
        let fetched = match self.fetcher.fetch(feed.url).await {
            Ok(body) => parse_body(feed.format, body).await,
            Err(reason) => Err(reason),
        };
        let now_ms = (self.clock)();
        let saved = {
            let mut inner = self.lock();
            if !inner.enabled {
                return;
            }
            let state = &mut inner.feeds[index];
            state.attempt_ms = Some(now_ms);
            match fetched {
                Ok(entries) => {
                    state.failures = 0;
                    state.error = None;
                    state.updated_ms = Some(now_ms);
                    state.next_try = Some(Instant::now() + jittered(REFRESH_INTERVAL));
                    state.entries = entries.clone();
                    rebuild(&mut inner);
                    Some(entries)
                }
                Err(reason) => {
                    // The previous good list stays as it was.
                    state.failures = state.failures.saturating_add(1);
                    let step = usize::try_from(state.failures - 1)
                        .unwrap_or(usize::MAX)
                        .min(BACKOFF.len() - 1);
                    state.error = Some(reason);
                    state.next_try = Some(Instant::now() + BACKOFF[step].min(REFRESH_INTERVAL));
                    None
                }
            }
        };
        if let (Some(entries), Some(store)) = (saved, self.store.clone()) {
            let id = feed.id;
            let _ = tokio::task::spawn_blocking(move || {
                if let Err(error) = store.save_feed(id, now_ms, &entries) {
                    warn!(feed = id, %error, "threat feeds: could not save a list");
                }
            })
            .await;
        }
    }

    /// The refresh loop: runs until its task is dropped.
    pub async fn run(self: Arc<Self>) {
        loop {
            match self.tick().await {
                Some(at) => {
                    tokio::select! {
                        () = tokio::time::sleep_until(at) => {}
                        () = self.wake.notified() => {}
                    }
                }
                None => self.wake.notified().await,
            }
        }
    }

    /// Answer one `threatFeeds*` request.
    pub async fn handle(&self, message: &ClientMessage) -> ServerMessage {
        let (request_id, outcome) = match message {
            ClientMessage::ThreatFeedsStatus { request_id } => (
                request_id,
                ThreatFeedsOutcome::Status {
                    status: self.status(),
                },
            ),
            ClientMessage::ThreatFeedsEnable { request_id, .. } => (
                request_id,
                match self.enable().await {
                    Ok(()) => ThreatFeedsOutcome::Status {
                        status: self.status(),
                    },
                    Err(StateError) => ThreatFeedsOutcome::Failed,
                },
            ),
            ClientMessage::ThreatFeedsDisable { request_id } => (
                request_id,
                match self.disable().await {
                    Ok(()) => ThreatFeedsOutcome::Status {
                        status: self.status(),
                    },
                    Err(StateError) => ThreatFeedsOutcome::Failed,
                },
            ),
            ClientMessage::ThreatFeedsFindings { request_id } => (
                request_id,
                ThreatFeedsOutcome::Findings {
                    status: self.status(),
                    findings: self.findings(),
                    cap: FINDINGS_CAP as u32,
                },
            ),
            _ => {
                return ServerMessage::ThreatFeedsResult {
                    request_id: String::new(),
                    outcome: ThreatFeedsOutcome::InvalidRequest,
                }
            }
        };
        ServerMessage::ThreatFeedsResult {
            request_id: request_id.clone(),
            outcome,
        }
    }
}

async fn parse_body(format: FeedFormat, body: Vec<u8>) -> Result<Vec<Cidr>, String> {
    let parsed = if body.len() <= INLINE_PARSE_BYTES {
        parse(format, &body)
    } else {
        match tokio::task::spawn_blocking(move || parse(format, &body)).await {
            Ok(parsed) => parsed,
            Err(_) => return Err("The feed wasn't in the expected format".to_owned()),
        }
    };
    parsed.map_err(|e| reason_for(&e).to_owned())
}

fn rebuild(inner: &mut Inner) {
    let feeds: Vec<(usize, &[Cidr])> = inner
        .feeds
        .iter()
        .enumerate()
        .map(|(i, f)| (i, f.entries.as_slice()))
        .collect();
    inner.matcher = Matcher::build(&feeds);
}

fn status_of(inner: &Inner, persistent: bool) -> ThreatFeedsStatus {
    ThreatFeedsStatus {
        enabled: inner.enabled,
        persistent,
        consent_text_id: THREAT_FEEDS_CONSENT_TEXT_ID.to_owned(),
        refresh_interval_secs: REFRESH_INTERVAL.as_secs(),
        feeds: FEEDS
            .iter()
            .zip(&inner.feeds)
            .map(|(def, state)| ThreatFeedStatus {
                id: def.id.to_owned(),
                name: def.name.to_owned(),
                url: def.url.to_owned(),
                terms: def.terms.to_owned(),
                last_updated_ms: state.updated_ms,
                last_attempt_ms: state.attempt_ms,
                entries: u32::try_from(state.entries.len()).unwrap_or(u32::MAX),
                last_error: state.error.clone(),
            })
            .collect(),
    }
}
