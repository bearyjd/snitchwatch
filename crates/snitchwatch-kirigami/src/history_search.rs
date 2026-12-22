//! The History page's server-side search state (H03-3b): when the bridge
//! pages and filters (`historyFilterV1`), what to put on each `historyQuery`,
//! when to keep going on its own, and what to say. Qt-free and clock-free (the
//! caller passes `Instant`s and a time formatter), so the controller's
//! decisions are unit tests, not GUI runs.
//!
//! Without the capability this module sends nothing: `filter` and `range` are
//! refused by an older bridge, and the page keeps filtering client-side.
//!
//! Nothing here logs. A filter value can be a path or a host.

use std::time::{Duration, Instant};

use serde_json::Value;

use crate::history_filter::{parse_history_terms, HistoryTerms, Wire};
use crate::history_range::{resolve, RangeChoice};

/// Zero-match pages followed on their own per user action (OD4), the same as
/// the page's client-side `searchLimit`.
pub const AUTO_CONTINUE_MAX: u8 = 8;
/// A filter edit is sent this long after the last keystroke (OD6).
pub const DEBOUNCE: Duration = Duration::from_millis(300);
/// A `busy` answer is retried once after this long.
pub const BUSY_RETRY: Duration = Duration::from_millis(100);
const BACKOFF_FIRST: Duration = Duration::from_secs(2);
const BACKOFF_MAX: Duration = Duration::from_secs(30);

pub const BUSY_TEXT: &str = "Busy, try again";
pub const TOO_SLOW_TEXT: &str = "History is too slow to search right now";
pub const INVALID_TEXT: &str = "This filter isn't valid";
pub const BLOCKED_TEXT: &str = "Fix the highlighted terms to search.";
/// Shown for a page's gap rows under a filter (`gapsScope: window`): gaps are
/// not filtered, so this never mentions the filter or the matches.
pub const GAPS_NOTE: &str = "During this span, recording had gaps.";

/// Whether and how a request is scoped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    /// No `filter` or `range` was added (no capability, or nothing typed).
    No,
    /// `filter` and/or `range` were added.
    Scoped,
    /// The typed search is not sendable as typed: send nothing.
    Blocked,
}

/// What to do with a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// Show it.
    Show,
    /// Not shown: ask for the page at this cursor (the bridge's, verbatim).
    Continue(Value),
}

/// What to do with a refusal of a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// Send the same request again after this long.
    Retry(Duration),
    /// Say this.
    Notice(&'static str),
    /// Not a scoped request's own failure: the controller's existing text.
    AsToday,
}

/// What the typed search and range come to once committed.
#[derive(Default, Clone, PartialEq)]
enum Scope {
    /// Nothing to filter on: today's request.
    #[default]
    Unscoped,
    Scoped {
        filter: Option<Value>,
        range: Option<Value>,
    },
    /// Not sendable as typed (a blocking chip, or a range that is not one).
    Blocked,
}

/// What the page last showed or failed with.
#[derive(Default, Clone, Copy, PartialEq)]
enum Said {
    #[default]
    Idle,
    Shown,
    NoMatches {
        can_older: bool,
    },
    Busy,
    TooSlow,
    Invalid,
}

#[derive(Default, Clone)]
struct Backoff {
    until: Option<Instant>,
    step: Duration,
}

impl Backoff {
    fn start(&mut self, now: Instant) {
        self.step = if self.step.is_zero() {
            BACKOFF_FIRST
        } else {
            (self.step * 2).min(BACKOFF_MAX)
        };
        self.until = Some(now + self.step);
    }
}

#[derive(Default, Clone)]
pub struct Search {
    capable: bool,
    /// The last edit, kept to tell a real change from the same text again.
    text: String,
    choice: Option<RangeChoice>,
    /// The last edit parsed: the chips are live, the scope is not.
    terms: Option<HistoryTerms>,
    active: Scope,
    /// The request last built by [`Self::apply`] carried a scope.
    inflight_scoped: bool,
    // Per user action.
    continues: u8,
    busy_retried: bool,
    examined: u64,
    hi_ms: Option<i64>,
    lo_ms: Option<i64>,
    result: Said,
    gaps: bool,
    backoff: Backoff,
    /// Which debounce timer may still fire: bumped only by an edit, so a busy
    /// retry or a user action never cancels an edit that is waiting.
    debounce_epoch: u64,
    /// Which busy retry may still fire: bumped by a new retry and by every
    /// user action, so a retry never outlives the action it belonged to.
    retry_epoch: u64,
}

impl Search {
    /// Forget the search (the page was suspended). The timer epochs only move
    /// forward, so a timer armed before cannot fire into the next search.
    pub fn reset(&mut self) {
        *self = Self {
            debounce_epoch: self.debounce_epoch + 1,
            retry_epoch: self.retry_epoch + 1,
            ..Self::default()
        };
    }

    /// An edit arms the debounce: the epoch its timer carries.
    pub fn arm_debounce(&mut self) -> u64 {
        self.debounce_epoch += 1;
        self.debounce_epoch
    }

    /// Whether the debounce timer armed with `epoch` is still the latest.
    pub fn debounce_due(&self, epoch: u64) -> bool {
        epoch == self.debounce_epoch
    }

    /// A busy retry is scheduled: the epoch its timer carries.
    pub fn arm_retry(&mut self) -> u64 {
        self.retry_epoch += 1;
        self.retry_epoch
    }

    /// Whether the retry armed with `epoch` is still wanted.
    pub fn retry_due(&self, epoch: u64) -> bool {
        epoch == self.retry_epoch
    }

    /// Whether this session's bridge advertised `historyFilterV1`.
    pub fn set_capable(&mut self, capable: bool) {
        self.capable = capable;
    }

    /// Take an edit of the search text or range: the chips follow at once.
    /// True when it differs from the last edit, so the caller arms (or
    /// re-arms) the debounce; the scope sent does not change until
    /// [`Self::commit`].
    pub fn edit(&mut self, text: &str, choice: RangeChoice) -> bool {
        if self.text == text && self.choice.unwrap_or(RangeChoice::All) == choice {
            return false;
        }
        self.text = text.to_owned();
        self.choice = Some(choice);
        self.terms = Some(parse_history_terms(text));
        true
    }

    /// The debounce fired: make the last edit the scope, resolving a preset
    /// range once (the bridge binds a cursor to its range). True when the
    /// scope differs from the one before, so the page starts again without a
    /// cursor.
    pub fn commit(&mut self, now_ms: i64) -> bool {
        let wire = self
            .terms
            .as_ref()
            .map_or(Wire::Unfiltered, HistoryTerms::wire);
        let range = resolve(self.choice.unwrap_or(RangeChoice::All), now_ms);
        let scope = match (wire, range) {
            (Wire::Blocked, _) | (_, Err(_)) => Scope::Blocked,
            (wire, Ok(range)) => {
                let filter = match wire {
                    Wire::Filter(value) => Some(value),
                    _ => None,
                };
                let range = range
                    .range
                    .and_then(|range| serde_json::to_value(range).ok());
                if filter.is_none() && range.is_none() {
                    Scope::Unscoped
                } else {
                    Scope::Scoped { filter, range }
                }
            }
        };
        let changed = scope != self.active;
        self.active = scope;
        changed
    }

    /// Add the scope to a `historyQuery`: only for a bridge that advertised
    /// `historyFilterV1`, which refuses the fields otherwise.
    pub fn apply(&mut self, request: &mut Value) -> Applied {
        self.inflight_scoped = false;
        if !self.capable {
            return Applied::No;
        }
        match &self.active {
            Scope::Unscoped => Applied::No,
            Scope::Blocked => Applied::Blocked,
            Scope::Scoped { filter, range } => {
                if let Some(filter) = filter {
                    request["filter"] = filter.clone();
                }
                if let Some(range) = range {
                    request["range"] = range.clone();
                }
                self.inflight_scoped = true;
                Applied::Scoped
            }
        }
    }

    /// A user action (a new scope, Older, Newer) begins: the auto-continue
    /// budget, the busy retry and the checked numbers start again.
    pub fn begin_action(&mut self) {
        self.retry_epoch += 1;
        self.continues = 0;
        self.busy_retried = false;
        self.examined = 0;
        self.hi_ms = None;
        self.lo_ms = None;
        self.result = Said::Idle;
        self.gaps = false;
    }

    /// False while a `tooExpensive` back-off is running, for a scoped query:
    /// an unscoped one (the filter was cleared) is the cheap, ordinary read.
    pub fn allowed(&self, now: Instant) -> bool {
        let scoped = self.capable && matches!(self.active, Scope::Scoped { .. });
        !scoped || self.backoff.until.is_none_or(|until| now >= until)
    }

    /// Decide what a `page` reply to the last request means.
    pub fn on_page(&mut self, page: &Value) -> Next {
        self.backoff = Backoff::default();
        if !self.inflight_scoped {
            self.result = Said::Idle;
            return Next::Show;
        }
        self.examined += page["examined"].as_u64().unwrap_or(0);
        if self.hi_ms.is_none() {
            self.hi_ms = page["scannedToMs"].as_i64();
        }
        self.lo_ms = page["scannedFromMs"].as_i64().or(self.lo_ms);
        let empty = page["events"].as_array().is_none_or(Vec::is_empty);
        let next = page["next_cursor"]
            .is_object()
            .then(|| page["next_cursor"].clone());
        let more = page["end"] == "More";
        let cut = matches!(page["partial"].as_str(), Some("Scan" | "Time" | "Busy"));
        if empty && more && cut && self.continues < AUTO_CONTINUE_MAX {
            if let Some(next) = &next {
                self.continues += 1;
                return Next::Continue(next.clone());
            }
        }
        self.gaps = page["gapsScope"] == "window"
            && page["gaps"].as_array().is_some_and(|gaps| !gaps.is_empty());
        self.result = if empty {
            Said::NoMatches {
                can_older: more && next.is_some(),
            }
        } else {
            Said::Shown
        };
        Next::Show
    }

    /// Decide what a refusal of the last request means.
    pub fn on_failure(&mut self, outcome: &str, now: Instant) -> Failure {
        if !self.inflight_scoped {
            return Failure::AsToday;
        }
        match outcome {
            "busy" if !self.busy_retried => {
                self.busy_retried = true;
                Failure::Retry(BUSY_RETRY)
            }
            "busy" => {
                self.result = Said::Busy;
                Failure::Notice(BUSY_TEXT)
            }
            "tooExpensive" => {
                self.backoff.start(now);
                self.result = Said::TooSlow;
                Failure::Notice(TOO_SLOW_TEXT)
            }
            "invalidRequest" => {
                self.result = Said::Invalid;
                Failure::Notice(INVALID_TEXT)
            }
            _ => Failure::AsToday,
        }
    }

    /// The page was cleared: what it said goes, the chips stay.
    pub fn clear_result(&mut self) {
        self.result = Said::Idle;
        self.gaps = false;
    }

    /// The `searchJson` property: `Null` when the page has nothing of the
    /// server search to show (an older bridge, or nothing typed and nothing
    /// said). `time` formats a millisecond timestamp for the user.
    pub fn to_json(&self, time: &dyn Fn(i64) -> String) -> Value {
        let chips: Value = self
            .terms
            .as_ref()
            .and_then(|terms| serde_json::from_str(&terms.chips_json()).ok())
            .unwrap_or_else(|| Value::Array(vec![]));
        let span = || {
            format!(
                "between {} and {}",
                time(self.lo_ms.unwrap_or(0)),
                time(self.hi_ms.unwrap_or(0))
            )
        };
        let (state, text, can_older) = if self.active == Scope::Blocked {
            ("blocked", BLOCKED_TEXT.to_owned(), false)
        } else {
            match self.result {
                Said::Idle => ("idle", String::new(), false),
                Said::Shown => (
                    "shown",
                    format!("Showing matches {} · {} checked", span(), self.examined),
                    false,
                ),
                Said::NoMatches { can_older } => (
                    "noMatches",
                    format!(
                        "No matches {} ({} events checked).{}",
                        span(),
                        self.examined,
                        if can_older { " Search older?" } else { "" }
                    ),
                    can_older,
                ),
                Said::Busy => ("busy", BUSY_TEXT.to_owned(), false),
                Said::TooSlow => ("tooSlow", TOO_SLOW_TEXT.to_owned(), false),
                Said::Invalid => ("invalid", INVALID_TEXT.to_owned(), false),
            }
        };
        if !self.capable || (state == "idle" && chips.as_array().is_none_or(Vec::is_empty)) {
            return Value::Null;
        }
        serde_json::json!({
            "state": state,
            "text": text,
            "chips": chips,
            "canSearchOlder": can_older,
            "examined": self.examined,
            "fromMs": self.lo_ms,
            "toMs": self.hi_ms,
            "gapsNote": self.gaps.then_some(GAPS_NOTE),
        })
    }
}

/// A search range choice from the page's strings.
pub fn choice_from(name: &str, from_ms: i64, to_ms: i64) -> RangeChoice {
    match name {
        "hour" => RangeChoice::LastHour,
        "day" => RangeChoice::Last24Hours,
        "week" => RangeChoice::Last7Days,
        "custom" => RangeChoice::Custom { from_ms, to_ms },
        _ => RangeChoice::All,
    }
}

/// The evidence key of each event row: its own `(generation, ts_ms, id)`.
/// Never taken from a page's `next_cursor`, which is a paging frontier (and
/// may carry a `filterDigest`, which `historyEvidence` refuses).
pub fn event_keys(page: &Value) -> Vec<Value> {
    page["events"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|event| {
            serde_json::json!({
                "generation": page["generation"], "tsMs": event["ts_ms"], "id": event["id"]
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "history_search/tests.rs"]
mod tests;
