//! Process-local GUI responsiveness counters for the support bundle.

use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const RECENT_WINDOW: Duration = Duration::from_secs(10 * 60);
const MIN_STALL: Duration = Duration::from_millis(250);

/// Numeric observations since GUI startup, except for the rolling count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// In order: 250–500 ms, 500 ms–1 s, 1–2 s, 2–5 s, and over 5 s.
    pub stall_buckets: [u64; 5],
    pub max_stall_ms: u64,
    pub stalls_since_start: u64,
    pub stalls_last_ten_minutes: usize,
    pub feed_lag_events: u64,
    pub feed_missed_messages: u64,
}

#[derive(Default)]
struct Counters {
    lifetime: Snapshot,
    recent_stalls: VecDeque<Instant>,
}

impl Counters {
    fn expire_stalls(&mut self, now: Instant) {
        while self
            .recent_stalls
            .front()
            .is_some_and(|&at| now.duration_since(at) >= RECENT_WINDOW)
        {
            self.recent_stalls.pop_front();
        }
    }

    fn record_timeout(&mut self, now: Instant, lateness: Duration) {
        if lateness < MIN_STALL {
            return;
        }
        let bucket = if lateness < Duration::from_millis(500) {
            0
        } else if lateness < Duration::from_secs(1) {
            1
        } else if lateness < Duration::from_secs(2) {
            2
        } else if lateness <= Duration::from_secs(5) {
            3
        } else {
            4
        };
        self.lifetime.stall_buckets[bucket] += 1;
        self.lifetime.stalls_since_start += 1;
        self.lifetime.max_stall_ms = self.lifetime.max_stall_ms.max(lateness.as_millis() as u64);
        self.expire_stalls(now);
        self.recent_stalls.push_back(now);
    }

    fn record_feed_lag(&mut self, missed: u64) {
        self.lifetime.feed_lag_events = self.lifetime.feed_lag_events.saturating_add(1);
        self.lifetime.feed_missed_messages =
            self.lifetime.feed_missed_messages.saturating_add(missed);
    }

    fn snapshot(&mut self, now: Instant) -> Snapshot {
        self.expire_stalls(now);
        Snapshot {
            stalls_last_ten_minutes: self.recent_stalls.len(),
            ..self.lifetime
        }
    }
}

static COUNTERS: LazyLock<Mutex<Counters>> = LazyLock::new(Mutex::default);

/// The current GUI lag totals. No message content or timestamps leave the counters.
pub fn snapshot() -> Snapshot {
    let mut counters = COUNTERS.lock().unwrap_or_else(|error| error.into_inner());
    counters.snapshot(Instant::now())
}

pub(crate) fn record_timeout(lateness_ns: u64) {
    let lateness = Duration::from_nanos(lateness_ns);
    if lateness >= MIN_STALL {
        let mut counters = COUNTERS.lock().unwrap_or_else(|error| error.into_inner());
        counters.record_timeout(Instant::now(), lateness);
    }
}

pub(crate) fn record_feed_lag(missed: u64) {
    let mut counters = COUNTERS.lock().unwrap_or_else(|error| error.into_inner());
    counters.record_feed_lag(missed);
}

#[cfg(test)]
#[path = "gui_lag/tests.rs"]
mod tests;
