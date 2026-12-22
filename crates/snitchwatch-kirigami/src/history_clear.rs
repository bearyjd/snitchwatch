//! The History page's Clear and retention rules, kept free of Qt so they can
//! be tested directly: the preview-token store, the text for each reply kind
//! of a clear, and the one retention change the page may request.
use serde_json::{json, Value};

use crate::history_scoped::{Scope, UNCONFIRMED};

/// What a preview was requested for. A token is spent only for that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    Clear,
    Delete,
    Scoped(Scope),
}

/// What the one request in flight is, so its reply is read as that.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Op {
    #[default]
    Other,
    Preview(Purpose),
    Clear,
    Retention(u16),
    Scoped(Scope),
}

/// At most one preview token. Tokens belong to one bridge connection, so the
/// controller discards it on every session change, refresh and invalidation.
#[derive(Default)]
pub(crate) struct Previews(Option<(Purpose, Value)>);

impl Previews {
    /// A new preview replaces any token held before it.
    pub(crate) fn hold(&mut self, purpose: Purpose, token: Value) {
        self.0 = Some((purpose, token));
    }

    pub(crate) fn holds(&self, purpose: Purpose) -> bool {
        matches!(&self.0, Some((held, _)) if *held == purpose)
    }

    /// Spends the token: a second call finds nothing, and a token held for
    /// another purpose is neither returned nor dropped.
    pub(crate) fn take(&mut self, purpose: Purpose) -> Option<Value> {
        if self.holds(purpose) {
            self.0.take().map(|(_, token)| token)
        } else {
            None
        }
    }

    pub(crate) fn discard(&mut self) {
        self.0 = None;
    }

    pub(crate) fn discard_for(&mut self, purpose: Purpose) {
        if self.holds(purpose) {
            self.0 = None;
        }
    }
}

pub(crate) struct ClearResult {
    pub(crate) notice: String,
    /// The store may have changed, so the page asks the bridge for its state.
    pub(crate) refresh: bool,
}

/// What the bridge said about a clear, in words that claim no more than the
/// reply does. "Nothing was cleared" is said only for the refusals the bridge
/// makes before it touches anything (a stale token, a bad request). The ones
/// it can make after finishing an earlier removal's leftover (busy,
/// unavailable, changed, too many carried) say the *current* history was not
/// cleared, which stays true.
pub(crate) fn clear_result(reply: &Value) -> ClearResult {
    let (notice, refresh) = match reply["outcome"].as_str() {
        Some("cleared") => (
            "History cleared. If recording was on, it continues on the new, empty history."
                .to_owned(),
            true,
        ),
        Some("clearedNotResumed") => (
            format!(
                "History was cleared, and {} events recorded since the preview were kept. \
                 Recording could not be resumed, so it may be off. Check the status below.",
                reply["kept"].as_u64().unwrap_or(0)
            ),
            true,
        ),
        Some("clearedNotDurable") => (
            "History was cleared, but the change may not survive a power loss, so the old \
             history could come back."
                .to_owned(),
            true,
        ),
        Some("clearedWithWarnings") => (
            "History was cleared, but a follow-up check or recovery step failed. Check the \
             status below."
                .to_owned(),
            true,
        ),
        Some("outcomeUnknown") => (
            "The bridge cannot tell whether history was cleared. It may or may not be. \
             Check the status below."
                .to_owned(),
            true,
        ),
        Some("dataLeft") => (
            "The clear did not finish: removed rows may still be on disk. Try Clear again \
             to finish it."
                .to_owned(),
            true,
        ),
        Some("rollbackFailed") => (
            "The clear was refused after recording stopped, and recording could not be put \
             back, so recording may be off. Check the status below."
                .to_owned(),
            true,
        ),
        Some("failed") => (
            "The clear failed, and the bridge did not say whether anything changed. Check \
             the status below."
                .to_owned(),
            true,
        ),
        Some("incomplete") => (
            "The bridge reported an incomplete removal, and did not say what was left. \
             Check the status below."
                .to_owned(),
            true,
        ),
        Some("busy") => (
            "The history service is busy. The current history was not cleared; try again.".to_owned(),
            false,
        ),
        Some("unavailable") => (
            "History is unavailable on the bridge right now. The current history was not cleared.".to_owned(),
            false,
        ),
        Some("staleToken") => (
            "The preview expired or no longer applies. Nothing was cleared; preview again."
                .to_owned(),
            false,
        ),
        Some("changed") => (
            "History changed since the preview. The current history was not cleared; preview again.".to_owned(),
            false,
        ),
        Some("tooManyCarried") => (
            "Too many events were recorded since the preview to carry over. The current \
             history was not cleared; preview again."
                .to_owned(),
            false,
        ),
        Some("invalidRequest") => (
            "The bridge rejected the clear request. Nothing was cleared.".to_owned(),
            false,
        ),
        _ => (
            "The bridge sent a reply to the clear request that this version does not \
             recognise. Refresh to check the current state."
                .to_owned(),
            true,
        ),
    };
    ClearResult { notice, refresh }
}

/// The retention values the bridge accepts (`history::settings`).
const RETENTION_DAYS: [i64; 3] = [7, 30, 90];

/// `historyRetention` for a raise only; the budget is sent as it stands.
/// Shortening is the bridge's scoped eviction, which this page does not offer.
pub(crate) fn retention_request(status: &Value, days: i32) -> Result<Value, &'static str> {
    let (Some(current), Some(budget)) = (
        status["retentionDays"].as_i64(),
        status["budgetMib"].as_u64(),
    ) else {
        return Err("The history status is not known yet. Refresh first.");
    };
    let days = i64::from(days);
    if !RETENTION_DAYS.contains(&days) {
        Err("That retention is not one the bridge offers.")
    } else if days <= current {
        Err("Retention can only be raised here.")
    } else {
        Ok(json!({"action": "historyRetention", "retentionDays": days, "budgetMib": budget}))
    }
}

/// What to hold for the user when the reply to the request in flight (`op`) was
/// dropped (the broadcast lagged), or `None` when nothing needs saying: a lost
/// page or status reply is repaired by the refresh that follows. `held` is an
/// outcome already waiting for a status check; it is kept, not replaced.
pub(crate) fn lost_reply_notice(op: &Op, held: Option<String>) -> Option<String> {
    match op {
        Op::Clear => Some(
            "The bridge's answer to Clear history was lost. History may or may not have \
             been cleared; check the status below."
                .to_owned(),
        ),
        Op::Retention(_) => Some(
            "The bridge's answer to the retention change was lost. The retention may or \
             may not have changed; check the status below."
                .to_owned(),
        ),
        Op::Scoped(_) => Some(UNCONFIRMED.to_owned()),
        _ => held,
    }
}

/// The notice when the request in flight (`op`) got no reply in time. An
/// outcome already `held` for the status check that never answered comes first,
/// so the request's real result is not replaced by the timeout.
pub(crate) fn unconfirmed_notice(op: &Op, held: Option<&str>) -> String {
    let base = match op {
        Op::Clear => {
            "The bridge did not confirm Clear history. History may or may not have been \
             cleared. Refresh to check its current state."
        }
        Op::Retention(_) => {
            "The bridge did not confirm the retention change. Refresh to check the retention."
        }
        Op::Scoped(_) => UNCONFIRMED,
        _ => "The bridge did not confirm the request. Refresh to check its current state.",
    };
    match held {
        Some(held) => format!("{held} {base}"),
        None => base.to_owned(),
    }
}
