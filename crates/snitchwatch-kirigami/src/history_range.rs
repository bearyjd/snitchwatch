//! The History time-range model (H03-3a): presets and a custom from/to turned
//! into the wire's `range`.
//!
//! The wire range is `fromMs` inclusive and `toMs` exclusive (OD5), with
//! `from < to`, both at least 0 and `to` at most a day past the clock, which
//! the bridge refuses otherwise. These are pure functions of an injected
//! `now_ms`, so tests need no clock. The caller resolves a choice **once per
//! search** and keeps the result: the bridge binds a paging cursor to its
//! range, so re-resolving a preset between pages would invalidate the cursor.
//! Nothing here logs; an error names the rule, never a timestamp.

use snitchwatch_bridge::history::reader_scope::Range;
use std::fmt;

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;
/// How far past the clock a range may end (the bridge's bound: skew between
/// machines).
const AHEAD_MS: i64 = DAY_MS;
/// A custom end is kept this far inside that bound. The range is resolved once
/// and reused for every page, so a clock that steps back (an NTP correction)
/// between pages must not push the end past what the bridge then allows.
const MARGIN_MS: i64 = 60_000;

/// What the range control offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeChoice {
    LastHour,
    Last24Hours,
    Last7Days,
    /// No range: all recorded history.
    All,
    /// A custom span, in milliseconds since the epoch. `to_ms` is exclusive.
    Custom {
        from_ms: i64,
        to_ms: i64,
    },
}

/// Why a choice has no valid range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeProblem {
    /// The start is not before the end (after clamping), or the whole span is
    /// before the epoch.
    Order,
    /// The start is at or past the latest end allowed (a day past the clock,
    /// less a minute's margin), though the span was ordered as typed.
    TooFarAhead,
}

impl fmt::Display for RangeProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Order => f.write_str("The range must start before it ends."),
            Self::TooFarAhead => f.write_str("The range starts too far in the future."),
        }
    }
}

/// A valid range, or none for `All`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolved {
    pub range: Option<Range>,
    /// A custom end past the limit, or a start below zero, was moved inside it;
    /// the GUI says so rather than silently searching another span.
    pub clamped: bool,
}

/// The wire range for `choice` at `now_ms`.
pub fn resolve(choice: RangeChoice, now_ms: i64) -> Result<Resolved, RangeProblem> {
    let (from_ms, to_ms, custom) = match choice {
        RangeChoice::All => {
            return Ok(Resolved {
                range: None,
                clamped: false,
            })
        }
        RangeChoice::LastHour => (
            now_ms.saturating_sub(HOUR_MS),
            now_ms.saturating_add(1),
            false,
        ),
        RangeChoice::Last24Hours => (
            now_ms.saturating_sub(DAY_MS),
            now_ms.saturating_add(1),
            false,
        ),
        RangeChoice::Last7Days => (
            now_ms.saturating_sub(7 * DAY_MS),
            now_ms.saturating_add(1),
            false,
        ),
        RangeChoice::Custom { from_ms, to_ms } => (from_ms, to_ms, true),
    };
    // A preset ends one millisecond past `now`, so an event stamped `now` is
    // inside the exclusive end.
    let latest = now_ms.saturating_add(AHEAD_MS - MARGIN_MS);
    let (from, to) = (from_ms.max(0), to_ms.min(latest));
    if from >= to {
        return Err(if custom && from_ms < to_ms && from_ms >= latest {
            RangeProblem::TooFarAhead
        } else {
            RangeProblem::Order
        });
    }
    Ok(Resolved {
        range: Some(Range {
            from_ms: from,
            to_ms: to,
        }),
        clamped: custom && (from != from_ms || to != to_ms),
    })
}

#[cfg(test)]
mod tests;
