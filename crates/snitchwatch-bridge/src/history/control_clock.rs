//! A wall clock that has stepped since the bridge started must not choose
//! what a retention reduction removes (owner decision 2026-11-24, item 4: a
//! stepped clock cannot erase history in one pass). The writer's age expiry
//! has the same rule through its `ClockWatch`; a confirmed reduction obeys the
//! same one-tenth pass cap, and the gate also checks the clock itself: the
//! wall clock against the clock that counts suspended time too, from the
//! moment the gate started.
//!
//! A clock that was already wrong when the bridge started is not seen (it
//! has nothing to compare against), but then the stored timestamps were
//! written by that clock too.

use std::time::Instant;

use super::control::Refused;
use super::gaps::CLOCK_JUMP_THRESHOLD_MS;

/// Where the wall clock and a steady clock stood when the gate started.
pub(super) struct ClockAnchor {
    wall_ms: i64,
    boot_ms: Option<i64>,
    started: Instant,
    #[cfg(test)]
    stepped_ms: std::sync::atomic::AtomicI64,
}

/// Milliseconds since boot, suspended time included.
fn boot_ms() -> Option<i64> {
    let text = std::fs::read_to_string("/proc/uptime").ok()?;
    let seconds: f64 = text.split_whitespace().next()?.parse().ok()?;
    Some((seconds * 1000.0) as i64)
}

/// The most a slewing clock is allowed to have run off by, whatever the
/// uptime: a long-running bridge must not drift into a tolerance of tens of
/// minutes (0.1% of 30 days is 43).
const CLOCK_SLEW_CAP_MS: i64 = 3 * 60_000;

/// What the wall clock may differ from the steady one by after `elapsed_ms`:
/// the writer's jump threshold, plus the slew a long uptime allows.
pub(super) fn tolerance_ms(elapsed_ms: i64) -> i64 {
    CLOCK_JUMP_THRESHOLD_MS + (elapsed_ms / 1000).min(CLOCK_SLEW_CAP_MS)
}

impl ClockAnchor {
    pub(super) fn new() -> Self {
        Self {
            wall_ms: super::control_wire::now_ms(),
            boot_ms: boot_ms(),
            started: Instant::now(),
            #[cfg(test)]
            stepped_ms: Default::default(),
        }
    }

    /// Moves the wall clock this anchor is compared with, as a step would.
    #[cfg(test)]
    pub(super) fn step_for_test(&self, ms: i64) {
        self.stepped_ms
            .store(ms, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether the wall clock `wall_ms` still agrees with the steady one.
    /// The tolerance is the writer's jump threshold, plus the 0.1% by which
    /// a slewing clock may run off over a long uptime, capped at a few minutes.
    pub(super) fn check(&self, wall_ms: i64) -> Result<(), Refused> {
        #[cfg(test)]
        let wall_ms = wall_ms + self.stepped_ms.load(std::sync::atomic::Ordering::SeqCst);
        let elapsed = match (self.boot_ms, boot_ms()) {
            (Some(then), Some(now)) => now - then,
            _ => i64::try_from(self.started.elapsed().as_millis()).unwrap_or(i64::MAX),
        };
        let drift = (wall_ms.saturating_sub(self.wall_ms)).saturating_sub(elapsed);
        if drift.unsigned_abs() <= tolerance_ms(elapsed).max(0) as u64 {
            return Ok(());
        }
        Err(Refused::Unavailable(
            "the wall clock has stepped since the bridge started, so it cannot say what is \
             old; set the clock right and restart the bridge before reducing the retention"
                .into(),
        ))
    }
}
