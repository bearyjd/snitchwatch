//! When a feed may next be fetched, worked out from what survived a
//! restart. Pure (no clock, no I/O), so the rules are tested on their own.
//!
//! The rule that matters most: a feed is never fetched twice within
//! [`MIN_GAP`], however often the bridge restarts. The time of every attempt
//! (failed or not) is saved before its GET goes out and read back here.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// How often a feed is fetched, before jitter.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(6 * 3600);
/// The least time between two fetches of one feed. Spamhaus asks for no
/// more than one automatic fetch an hour.
pub const MIN_GAP: Duration = Duration::from_secs(60 * 60);
/// Wait after the first, second and later failures of one feed.
pub const BACKOFF: [Duration; 3] = [
    MIN_GAP,
    Duration::from_secs(2 * 60 * 60),
    Duration::from_secs(4 * 60 * 60),
];

/// The last time a feed was tried (wall clock), and how many tries in a row
/// had failed before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attempt {
    pub attempt_ms: i64,
    pub failures: u32,
}

/// The wait after a feed's `failures`-th failure in a row (0: a success).
pub fn gap_after(failures: u32) -> Duration {
    match failures {
        0 => MIN_GAP,
        n => {
            let step = usize::try_from(n - 1).unwrap_or(usize::MAX);
            BACKOFF[step.min(BACKOFF.len() - 1)].min(REFRESH_INTERVAL)
        }
    }
}

/// How long to wait from `now_ms` before fetching, `None` for "now". A time
/// in the future (a clock that went backwards, or a edited file) counts as
/// "just now" for an attempt, and as a stale list for a list.
pub fn startup_delay(
    now_ms: i64,
    list_fetched_ms: Option<i64>,
    attempt: Option<Attempt>,
) -> Option<Duration> {
    let from_list = list_fetched_ms
        .filter(|fetched| *fetched <= now_ms)
        .and_then(|fetched| REFRESH_INTERVAL.checked_sub(elapsed(now_ms, fetched)));
    let from_attempt =
        attempt.and_then(|a| gap_after(a.failures).checked_sub(elapsed(now_ms, a.attempt_ms)));
    from_list.max(from_attempt)
}

/// How long before `now_ms` the time `then_ms` was; zero for a time in the
/// future.
pub fn elapsed(now_ms: i64, then_ms: i64) -> Duration {
    Duration::from_millis(u64::try_from(now_ms.saturating_sub(then_ms)).unwrap_or(0))
}
