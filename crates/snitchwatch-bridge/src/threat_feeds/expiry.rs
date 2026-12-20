//! How long a downloaded list may be used. A feed that goes quiet (the host
//! is down, the URL moved, the body is rejected) keeps its last good list, but
//! not for ever: a delisted or reassigned address would keep producing
//! findings from a list nobody has confirmed.

use std::time::Duration;

use super::schedule::elapsed;

/// The oldest a list may be and still be matched against: 3 days. Well above
/// one refresh (6 h plus 15 % jitter) and the longest backoff (4 h), so an
/// ordinary outage never trips it, while a feed dead for a long weekend does.
pub const MAX_LIST_AGE: Duration = Duration::from_secs(3 * 24 * 3600);

/// How much longer a list fetched at `fetched_ms` may be used at `now_ms`:
/// `None` when it is already too old, or its time is in the future (a clock
/// that went backwards, or an edited file: it cannot be placed, so it is not
/// trusted).
pub fn remaining_at_start(now_ms: i64, fetched_ms: i64) -> Option<Duration> {
    if fetched_ms > now_ms {
        return None;
    }
    MAX_LIST_AGE
        .checked_sub(elapsed(now_ms, fetched_ms))
        .filter(|left| !left.is_zero())
}
