//! The scoped History preview and confirmation protocol.
use serde_json::{json, Value};
use snitchwatch_bridge::ws_messages::HistoryControlToken;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::history_clear::RETENTION_DAYS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    Range { from: i64, to: i64 },
    Retention { days: u16 },
}

impl Scope {
    pub(crate) fn range(from: i64, to: i64) -> Option<Self> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        let now_ms = i64::try_from(now.as_millis()).ok()?;
        (from >= 0 && from < to && to <= now_ms).then_some(Self::Range { from, to })
    }

    pub(crate) fn retention(days: i32, current: &Value, continuation: i32) -> Option<Self> {
        let current = current["retentionDays"].as_u64()?;
        let target = u16::try_from(days)
            .ok()
            .filter(|d| RETENTION_DAYS.contains(&i64::from(*d)))?;
        let target_days = u64::from(target);
        (target_days < current || (days == continuation && target_days == current))
            .then_some(Self::Retention { days: target })
    }

    pub(crate) fn preview_request(self) -> Value {
        match self {
            Self::Range { from, to } => {
                json!({"action": "historyRangePreview", "fromMs": from, "toMs": to})
            }
            Self::Retention { days } => {
                json!({"action": "historyRetentionPreview", "retentionDays": days})
            }
        }
    }

    pub(crate) fn confirm_request(self, token: HistoryControlToken) -> Value {
        let action = match self {
            Self::Range { .. } => "historyRangeDelete",
            Self::Retention { .. } => "historyRetentionReduce",
        };
        json!({"action": action, "token": token})
    }

    /// Only the displayable details cross into QML. The authoritative scope
    /// stays with the token in Rust, including the requested range bounds.
    fn view(self, reply: &Value) -> Option<Value> {
        let count = reply["count"].as_u64()?;
        let mut view = json!({
            "count": count,
            "fromMs": reply["fromMs"],
            "toMs": reply["toMs"],
            "leftover": reply["leftover"].as_bool().unwrap_or(false),
        });
        match self {
            Self::Range { from, to } => {
                if count == 0 {
                    return None;
                }
                if !(from..to).contains(&reply["fromMs"].as_i64()?)
                    || !(from..to).contains(&reply["toMs"].as_i64()?)
                    || reply["fromMs"].as_i64()? > reply["toMs"].as_i64()?
                {
                    return None;
                }
                view["kind"] = json!("range");
                view["requestedFromMs"] = json!(from);
                view["requestedToMs"] = json!(to);
            }
            Self::Retention { days } => {
                view["kind"] = json!("retention");
                view["days"] = json!(days);
            }
        }
        Some(view)
    }
}

pub(crate) struct Preview {
    pub(crate) scope: Scope,
    pub(crate) token: HistoryControlToken,
    // Count from the request, which predates the bridge's 60-second token.
    deadline: Instant,
}

impl Preview {
    pub(crate) fn from_reply(
        scope: Scope,
        sent_at: Instant,
        reply: &Value,
    ) -> Option<(Self, Value)> {
        let token = serde_json::from_value(reply.get("token")?.clone()).ok()?;
        let preview = Self {
            scope,
            token,
            deadline: sent_at + Duration::from_secs(60),
        };
        let view = scope.view(reply)?;
        preview.live().then_some((preview, view))
    }

    pub(crate) fn live(&self) -> bool {
        Instant::now() < self.deadline
    }
}

pub(crate) fn preview_notice(reply: &Value) -> &'static str {
    match reply["outcome"].as_str() {
        Some("busy") => "History is busy. Preview again when it is ready.",
        Some("changed" | "staleToken") => "History changed. Refresh and preview again.",
        Some("unavailable") => {
            "The bridge could not preview this removal. The selection may be empty or would remove every stored event. Use Clear history for whole-history removal."
        }
        _ => "The bridge did not provide a usable preview. Nothing was confirmed.",
    }
}

pub(crate) const UNCONFIRMED: &str =
    "The bridge did not confirm the history removal. Some events or retention settings may have changed. Check the current history before trying again.";

pub(crate) struct ResultNotice {
    pub(crate) text: String,
    pub(crate) may_continue: bool,
}

pub(crate) fn outcome(reply: &Value) -> ResultNotice {
    let events = reply["events"].as_u64();
    let mut may_continue = false;
    let text = match (reply["outcome"].as_str(), events) {
        (Some("removed"), Some(events)) => format!(
            "Removed {events} recorded events, including repeats. Check the refreshed history status."
        ),
        (Some("partiallyRemoved"), Some(events)) => {
            may_continue = true;
            format!(
                "Removed {events} recorded events, including repeats. The bridge stopped before finishing. Preview again to see what is left."
            )
        }
        (Some("removedNotResumed"), Some(events)) => {
            may_continue = true;
            format!(
                "Removed {events} recorded events, including repeats. Recording could not restart and the removal may be incomplete. Check the refreshed history status."
            )
        }
        (Some("changed" | "staleToken"), _) => "History changed or the preview expired. Preview again before confirming.".to_owned(),
        (Some("busy"), _) => "History is busy. Preview again when it is ready.".to_owned(),
        (Some("rollbackFailed"), _) => "The bridge refused the removal and could not restore its earlier state. Recording may be off. Check the current history.".to_owned(),
        (Some("unavailable"), _) => "The bridge refused the removal. The requested scope may now cover every stored event. Refresh before choosing what to do.".to_owned(),
        _ => {
            may_continue = true;
            UNCONFIRMED.to_owned()
        }
    };
    ResultNotice { text, may_continue }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_ranges_never_turn_into_a_wider_request() {
        assert!(Scope::range(-1, 1).is_none());
        assert!(Scope::range(2, 1).is_none());
        assert!(Scope::range(1, 1).is_none());
        assert!(Scope::range(1, i64::MAX).is_none());
        assert_eq!(
            Scope::range(1, 2).unwrap().preview_request(),
            json!({"action":"historyRangePreview", "fromMs":1, "toMs":2})
        );
    }

    #[test]
    fn retention_preview_requires_a_lower_value_or_a_reported_continuation() {
        let status = json!({"retentionDays": 30});
        assert!(Scope::retention(7, &status, 0).is_some());
        for days in [-1, 8, 30, 90] {
            assert!(Scope::retention(days, &status, 0).is_none());
        }
        assert!(Scope::retention(30, &status, 30).is_some());
        assert!(Scope::retention(90, &status, 90).is_none());
        assert!(Scope::retention(7, &Value::Null, 7).is_none());
    }

    #[test]
    fn preview_keeps_a_valid_token_and_does_not_show_it() {
        let scope = Scope::Range { from: 10, to: 20 };
        let mut reply = json!({"token":"0123456789abcdef", "count":2, "fromMs":10, "toMs":19});
        let (preview, view) = Preview::from_reply(scope, Instant::now(), &reply).unwrap();
        assert!(view.get("token").is_none());
        assert_eq!(
            (
                view["requestedFromMs"].as_i64(),
                view["requestedToMs"].as_i64()
            ),
            (Some(10), Some(20))
        );
        assert_eq!(
            preview.scope.confirm_request(preview.token),
            json!({"action":"historyRangeDelete","token":"0123456789abcdef"})
        );
        assert!(
            Preview::from_reply(scope, Instant::now() - Duration::from_secs(61), &reply).is_none()
        );
        reply["toMs"] = json!(20);
        assert!(Preview::from_reply(scope, Instant::now(), &reply).is_none());
        reply["toMs"] = json!(19);
        reply["token"] = json!("invalid");
        assert!(Preview::from_reply(scope, Instant::now(), &reply).is_none());
    }

    #[test]
    fn partial_and_unknown_outcomes_do_not_claim_complete_cleanup() {
        let partial = outcome(&json!({"outcome":"partiallyRemoved", "events":5}));
        assert!(partial.may_continue && partial.text.contains("before finishing"));
        let not_resumed = outcome(&json!({"outcome":"removedNotResumed", "events":5}));
        assert!(not_resumed.may_continue && not_resumed.text.contains("may be incomplete"));
        assert_eq!(
            outcome(&json!({"outcome":"outcomeUnknown"})).text,
            UNCONFIRMED
        );
        assert_eq!(outcome(&json!({"outcome":"removed"})).text, UNCONFIRMED);
    }
}
