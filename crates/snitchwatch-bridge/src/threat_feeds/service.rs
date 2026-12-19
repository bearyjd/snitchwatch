//! The threat feed service: consent, refresh schedule, matcher and findings.
//!
//! Off until the user enables it. While off it fetches nothing, observes
//! nothing and holds nothing. `observe` is synchronous and cheap (one short
//! lock, no I/O); everything slow (fetch, parse of a large body, files) runs
//! outside the lock.

use std::sync::atomic::{AtomicU64, Ordering};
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
use super::schedule::{elapsed, gap_after, startup_delay, Attempt};
pub use super::schedule::{BACKOFF, MIN_GAP, REFRESH_INTERVAL};
use super::store::{Consent, Leftover, Store};
use crate::translator::verdict::sanitize_for_display;
use crate::ws_messages::{
    ClientMessage, ConnectionRow, ServerMessage, ThreatFeedStatus, ThreatFeedsOutcome,
    ThreatFeedsStatus, THREAT_FEEDS_CONSENT_TEXT_ID,
};

/// Up to this much of the interval is added at random, so bridges do not
/// all call the feed hosts on the same minute.
pub const JITTER_PERCENT: u64 = 15;
/// Shown when the attempt could not be written down first: the limit of one
/// fetch an hour cannot be kept without it, so nothing is fetched.
const NOT_SAVED: &str = "Snitchwatch couldn't save its state, so it didn't download";
/// Bodies at most this big are parsed in place rather than on a blocking
/// thread (the real feeds are far smaller).
const INLINE_PARSE_BYTES: usize = 64 * 1024;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

#[derive(Default)]
struct FeedState {
    entries: Arc<Vec<Cidr>>,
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
    /// Built outside the lock, then swapped in whole.
    matcher: Arc<Matcher>,
    ring: Ring,
    /// When each feed was last fetched. Kept across off and on, so that
    /// switching cannot be used to fetch more often than `MIN_GAP`.
    last_fetch: Vec<Option<Instant>>,
    /// The last attempt per feed, as saved in the store.
    attempts: Vec<Option<Attempt>>,
}

pub struct ThreatFeeds {
    inner: Mutex<Inner>,
    fetcher: Arc<dyn ThreatFeedFetch>,
    store: Option<Store>,
    clock: Clock,
    wake: Notify,
    /// One refresh pass at a time.
    pass: tokio::sync::Mutex<()>,
    /// One enable or disable at a time.
    switch: tokio::sync::Mutex<()>,
    /// Bumped, under the `inner` lock, by every enable and disable. A refresh
    /// that began in an earlier epoch drops its results and writes nothing.
    epoch: Arc<AtomicU64>,
    /// Held while the store is written or emptied, so a write and "forget"
    /// never interleave. Taken before `inner`, never while holding it.
    gate: Arc<Mutex<()>>,
}

/// How a write of the attempt (and list) went.
enum Persist {
    Saved,
    /// The feature was turned off or on since: nothing was written.
    Stale,
    Failed,
}

fn feed_ids() -> Vec<&'static str> {
    FEEDS.iter().map(|f| f.id).collect()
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
        ParseError::TooLarge
        | ParseError::TooManyEntries
        | ParseError::TooBroad
        | ParseError::LineTooLong { .. } => "The feed is larger than Snitchwatch accepts",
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
            attempts: vec![None; FEEDS.len()],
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
            let attempts = store
                .as_ref()
                .map_or_else(Vec::new, |s| s.load_attempts(&feed_ids()));
            for (i, feed) in FEEDS.iter().enumerate() {
                let attempt = attempts.get(i).copied().flatten();
                let list = store.as_ref().and_then(|s| s.load_feed(feed.id));
                let state = &mut inner.feeds[i];
                state.failures = attempt.map_or(0, |a| a.failures);
                state.attempt_ms = attempt.map(|a| a.attempt_ms).filter(|ms| *ms <= now_ms);
                state.next_try = startup_delay(now_ms, list.as_ref().map(|l| l.0), attempt)
                    .map(|wait| now + wait);
                if let Some((fetched_ms, entries)) = list {
                    state.entries = Arc::new(entries);
                    state.updated_ms = Some(fetched_ms);
                }
                inner.attempts[i] = attempt;
                // So that Disable then Enable within the hour of a saved
                // attempt (this run or an earlier one) waits too. A time that
                // cannot be placed counts as just now.
                inner.last_fetch[i] = attempt.map(|a| {
                    let ago = elapsed(now_ms, a.attempt_ms);
                    now.checked_sub(ago).unwrap_or(now)
                });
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
            switch: tokio::sync::Mutex::new(()),
            epoch: Arc::new(AtomicU64::new(0)),
            gate: Arc::new(Mutex::new(())),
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
        let _switch = self.switch.lock().await;
        if self.is_enabled() {
            return Ok(());
        }
        if let Some(store) = self.store.clone() {
            let consent = Consent {
                enabled: true,
                consent_text_id: THREAT_FEEDS_CONSENT_TEXT_ID.to_owned(),
                accepted_ms: (self.clock)(),
            };
            let gate = self.gate.clone();
            let saved = tokio::task::spawn_blocking(move || {
                let _held = gate.lock().unwrap_or_else(|e| e.into_inner());
                store.save_consent(&consent)
            })
            .await;
            if !matches!(saved, Ok(Ok(()))) {
                warn!("threat feeds: could not save the choice; staying off");
                return Err(StateError);
            }
        }
        {
            let mut inner = self.lock();
            inner.enabled = true;
            self.epoch.fetch_add(1, Ordering::SeqCst);
            inner.feeds = FEEDS.iter().map(|_| FeedState::default()).collect();
            inner.attempts = vec![None; FEEDS.len()];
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

    /// Off, in memory first: lists, matcher and findings are dropped, and any
    /// refresh in flight is cancelled in effect (it writes nothing). Then the
    /// saved choice is switched off and every saved file removed. `Err` says
    /// what could not be done; the feature is off for this run either way.
    pub async fn disable(&self) -> Result<(), Leftover> {
        let _switch = self.switch.lock().await;
        {
            let mut inner = self.lock();
            inner.enabled = false;
            self.epoch.fetch_add(1, Ordering::SeqCst);
            inner.feeds = FEEDS.iter().map(|_| FeedState::default()).collect();
            inner.attempts = vec![None; FEEDS.len()];
            inner.matcher = Arc::default();
            inner.ring.clear();
        }
        info!("threat feeds turned off");
        self.wake.notify_one();
        let Some(store) = self.store.clone() else {
            return Ok(());
        };
        let gate = self.gate.clone();
        let result = tokio::task::spawn_blocking(move || {
            let _held = gate.lock().unwrap_or_else(|e| e.into_inner());
            store.forget_all()
        })
        .await
        .unwrap_or(Err(Leftover::Choice));
        if result.is_err() {
            warn!("threat feeds: could not remove all the saved files");
        }
        result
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
        let started_ms = (self.clock)();
        let (epoch, attempts) = {
            let mut inner = self.lock();
            if !inner.enabled {
                return;
            }
            inner.last_fetch[index] = Some(Instant::now());
            let failures = inner.feeds[index].failures;
            inner.attempts[index] = Some(Attempt {
                attempt_ms: started_ms,
                failures,
            });
            (self.epoch.load(Ordering::SeqCst), inner.attempts.clone())
        };
        // The attempt is written down BEFORE the GET goes out, so a restart
        // (a crash, a watchdog kill) cannot make it go out again too soon.
        let fetched = match self.persist(epoch, attempts, None).await {
            Persist::Stale => return,
            Persist::Failed => Err(NOT_SAVED.to_owned()),
            Persist::Saved => {
                debug!(feed = feed.id, "threat feed fetch");
                match self.fetcher.fetch(feed.url).await {
                    Ok(body) => parse_body(feed.format, body).await,
                    Err(reason) => Err(reason),
                }
            }
        };
        let now_ms = (self.clock)();
        let (kept, attempts, matcher_input) = {
            let mut inner = self.lock();
            if !inner.enabled || self.epoch.load(Ordering::SeqCst) != epoch {
                return;
            }
            let state = &mut inner.feeds[index];
            state.attempt_ms = Some(now_ms);
            let kept = match fetched {
                Ok(entries) => {
                    state.failures = 0;
                    state.error = None;
                    state.updated_ms = Some(now_ms);
                    state.next_try = Some(Instant::now() + jittered(REFRESH_INTERVAL));
                    state.entries = Arc::new(entries);
                    Some(state.entries.clone())
                }
                Err(reason) => {
                    // The previous good list stays as it was.
                    state.failures = state.failures.saturating_add(1);
                    state.error = Some(reason);
                    state.next_try = Some(Instant::now() + gap_after(state.failures));
                    None
                }
            };
            let failures = state.failures;
            inner.attempts[index] = Some(Attempt {
                attempt_ms: started_ms,
                failures,
            });
            let input = kept.is_some().then(|| matcher_input(&inner));
            (kept, inner.attempts.clone(), input)
        };
        if let Some(input) = matcher_input {
            // The sort of a big list runs off the lock and off the async
            // thread; only the swap is under the lock.
            if let Ok(built) = tokio::task::spawn_blocking(move || build_matcher(&input)).await {
                let mut inner = self.lock();
                if inner.enabled && self.epoch.load(Ordering::SeqCst) == epoch {
                    inner.matcher = Arc::new(built);
                }
            }
        }
        let list = kept.map(|entries| (feed.id, now_ms, entries));
        self.persist(epoch, attempts, list).await;
    }

    /// Writes the attempts (and, after a good fetch, the list) unless the
    /// feature was switched since `epoch`, under the store gate so a
    /// "forget" can never be followed by a write from an older refresh.
    async fn persist(
        &self,
        epoch: u64,
        attempts: Vec<Option<Attempt>>,
        list: Option<(&'static str, i64, Arc<Vec<Cidr>>)>,
    ) -> Persist {
        let Some(store) = self.store.clone() else {
            return Persist::Saved;
        };
        let (gate, current) = (self.gate.clone(), self.epoch.clone());
        tokio::task::spawn_blocking(move || {
            let _held = gate.lock().unwrap_or_else(|e| e.into_inner());
            if current.load(Ordering::SeqCst) != epoch {
                return Persist::Stale;
            }
            if let Some((id, fetched_ms, entries)) = list {
                if let Err(error) = store.save_feed(id, fetched_ms, &entries) {
                    warn!(feed = id, %error, "threat feeds: could not save a list");
                }
            }
            match store.save_attempts(&feed_ids(), &attempts) {
                Ok(()) => Persist::Saved,
                Err(error) => {
                    warn!(%error, "threat feeds: could not save the attempt times");
                    Persist::Failed
                }
            }
        })
        .await
        .unwrap_or(Persist::Failed)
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
                    Err(left) => ThreatFeedsOutcome::DisableIncomplete {
                        status: self.status(),
                        choice_saved_off: left == Leftover::Files,
                    },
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

type MatcherInput = Vec<(usize, Arc<Vec<Cidr>>)>;

fn matcher_input(inner: &Inner) -> MatcherInput {
    inner
        .feeds
        .iter()
        .enumerate()
        .map(|(i, f)| (i, f.entries.clone()))
        .collect()
}

fn build_matcher(input: &MatcherInput) -> Matcher {
    let feeds: Vec<(usize, &[Cidr])> = input.iter().map(|(i, e)| (*i, e.as_slice())).collect();
    Matcher::build(&feeds)
}

/// At start only, before the service is shared.
fn rebuild(inner: &mut Inner) {
    inner.matcher = Arc::new(build_matcher(&matcher_input(inner)));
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
