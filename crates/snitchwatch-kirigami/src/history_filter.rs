//! The History filter bar's grammar (H03-3a): the search text's typed terms
//! turned into the bridge's `historyQuery` `filter` (`historyFilterV1`).
//!
//! Tokenising is the Connections chip grammar (`crate::chip_grammar`): the
//! prefixes `app:`, `host:`, `port:`, `verdict:` and `country:` are shared, and
//! `answered:`, `proto:` and `rule:` are History's own. Matching is the
//! bridge's job; this module only decides what to send. Parsing stays in Rust
//! ("do not reimplement filtering in QML"). Qt-free and pure.
//!
//! Terms of one field are OR-ed and fields are AND-ed (OD1). `app:` and
//! `host:` are substrings (the UI says "contains"; ASCII-only case folding),
//! never domain matches. The client mirrors the bridge's bounds (values per
//! field and in all, lengths, known values, no repeats, no empty value), so a
//! term the bridge would refuse becomes a **problem chip** and is left out of
//! the filter, instead of the whole request coming back `invalidRequest`.
//! Whatever [`HistoryTerms::filter`] holds is always inside the bounds.
//!
//! A problem is either blocking (the search text says something this filter
//! does not, so the caller should not run it: a typo must not silently show
//! every event) or not (`country:`, which history cannot filter, and a
//! repeated term).
//!
//! Nothing here writes a log line, and neither `Debug` impl prints a value:
//! a filter value can be a path or a host.

use crate::chip_grammar::{tokenize, HISTORY_PREFIXES, SHARED_PREFIXES};
use serde::Serialize;
use snitchwatch_bridge::history::reader_scope::Filter;
use std::fmt;

/// The problem on a `country:` chip: history stores no country.
pub const COUNTRY_NOT_AVAILABLE: &str = "country: is not available in history.";

/// The problem on a token whose quote was never closed.
const UNCLOSED_QUOTE: &str = "The quote is not closed, so this took the rest of the text.";

/// The bridge's bounds (`reader_filter`), mirrored; tests probe the bridge so
/// the two cannot drift apart unnoticed.
const SUBSTRING_VALUES_MAX: usize = 4;
const EXACT_VALUES_MAX: usize = 8;
const VALUES_MAX: usize = 24;
const SUBSTRING_CHARS_MAX: usize = 128;
const PROTOCOL_CHARS_MAX: usize = 16;
const RULE_CHARS_MAX: usize = 256;
const ANSWERED_BY: [&str; 6] = [
    "rule",
    "default",
    "filter-paused",
    "no-answer",
    "gui",
    "unknown",
];

/// Which field a chip filters, or `Text` for a word that filters nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryChipKind {
    Verdict,
    App,
    Host,
    Port,
    Country,
    Answered,
    Proto,
    Rule,
    Text,
}

impl HistoryChipKind {
    fn name(self) -> &'static str {
        match self {
            Self::Verdict => "verdict",
            Self::App => "app",
            Self::Host => "host",
            Self::Port => "port",
            Self::Country => "country",
            Self::Answered => "answered",
            Self::Proto => "proto",
            Self::Rule => "rule",
            Self::Text => "text",
        }
    }
}

/// One typed term as the chip bar shows it.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct HistoryChip {
    pub kind: HistoryChipKind,
    /// The value as typed (quotes removed, case kept). For display only.
    pub value: String,
    /// Why the term is not (fully) used. Names no value.
    pub problem: Option<String>,
    /// The problem makes the search unsafe to run as typed.
    pub blocks: bool,
}

// A chip's value is a path or a host: `Debug` shows the shape, never it.
impl fmt::Debug for HistoryChip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistoryChip")
            .field("kind", &self.kind)
            .field("has_problem", &self.problem.is_some())
            .field("blocks", &self.blocks)
            .finish()
    }
}

/// A parsed search text: the filter to send and the chips to show.
#[derive(Clone, PartialEq, Eq)]
pub struct HistoryTerms {
    /// Only terms that passed every bound; always accepted by the bridge.
    pub filter: Filter,
    /// Every typed term in query order, problems included.
    pub chips: Vec<HistoryChip>,
}

impl fmt::Debug for HistoryTerms {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistoryTerms")
            .field("chips", &self.chips.len())
            .field("values", &values_in(&self.filter))
            .finish()
    }
}

impl HistoryTerms {
    /// False when a problem means the search is not what was typed.
    pub fn sendable(&self) -> bool {
        !self.chips.iter().any(|c| c.blocks)
    }

    /// The `filter` to send, or `None` when it holds no field **or** when
    /// [`Self::sendable`] is false: a partly dropped query must never leave as
    /// a wider search than was typed. The partial filter stays in
    /// [`Self::filter`] for display only.
    pub fn wire_json(&self) -> Option<serde_json::Value> {
        if !self.sendable() || self.filter == Filter::default() {
            return None;
        }
        serde_json::to_value(&self.filter).ok()
    }

    /// The chips as a JSON array of `{kind, value, problem, blocks}` for QML.
    pub fn chips_json(&self) -> String {
        serde_json::to_string(&self.chips).unwrap_or_else(|_| "[]".to_string())
    }
}

fn values_in(f: &Filter) -> usize {
    let n = |v: &Option<Vec<String>>| v.as_ref().map_or(0, Vec::len);
    n(&f.apps)
        + n(&f.hosts)
        + f.ports.as_ref().map_or(0, Vec::len)
        + n(&f.actions)
        + n(&f.answered_by)
        + n(&f.protocols)
        + n(&f.rules)
}

/// Why a value could not be added to its field.
enum Refused {
    Repeat,
    TooMany(usize),
    TooManyTotal,
}

impl Refused {
    fn problem(&self, kind: HistoryChipKind) -> (String, bool) {
        match self {
            Self::Repeat => ("Repeats an earlier term, so it is sent once.".into(), false),
            Self::TooMany(max) => (
                format!(
                    "At most {max} {}: terms; this one is not used.",
                    kind.name()
                ),
                true,
            ),
            Self::TooManyTotal => (
                format!("At most {VALUES_MAX} values in all; this one is not used."),
                true,
            ),
        }
    }
}

/// Add `new` to `list` unless it repeats, the field is full or the filter is.
fn push<T>(
    list: &mut Option<Vec<T>>,
    new: Vec<T>,
    max: usize,
    total: usize,
    same: impl Fn(&T, &T) -> bool,
) -> Result<(), Refused> {
    let current = list.as_deref().unwrap_or_default();
    let fresh: Vec<T> = new
        .into_iter()
        .filter(|n| !current.iter().any(|c| same(c, n)))
        .collect();
    if fresh.is_empty() {
        return Err(Refused::Repeat);
    }
    if current.len() + fresh.len() > max {
        return Err(Refused::TooMany(max));
    }
    if total + fresh.len() > VALUES_MAX {
        return Err(Refused::TooManyTotal);
    }
    list.get_or_insert_with(Vec::new).extend(fresh);
    Ok(())
}

/// The stored actions a `verdict:` value stands for (see the spec's
/// "Matching verdict: in the GUI"). `pending` and `blocklist` name none that
/// the History page filters on.
fn verdict_actions(value: &str) -> Option<Vec<String>> {
    let actions: &[&str] = match value.to_ascii_lowercase().as_str() {
        "allow" | "allowed" => &["allow", "default-allow"],
        "deny" | "denied" => &["deny", "default-deny", "blocklist"],
        _ => return None,
    };
    Some(actions.iter().map(|a| a.to_string()).collect())
}

/// Parse `query` into the filter to send and the chips to show.
pub fn parse_history_terms(query: &str) -> HistoryTerms {
    let mut filter = Filter::default();
    let mut chips = Vec::new();
    for token in tokenize(query) {
        let split = if token.phrase {
            None
        } else {
            token.text.split_once(':').and_then(|(prefix, value)| {
                let prefix = prefix.to_ascii_lowercase();
                (SHARED_PREFIXES.contains(&prefix.as_str())
                    || HISTORY_PREFIXES.contains(&prefix.as_str()))
                .then(|| (prefix, value.to_string()))
            })
        };
        let Some((prefix, value)) = split else {
            // A lone `"` is an empty token, but it still swallowed the rest.
            if token.text.is_empty() && !token.unterminated {
                continue;
            }
            let problem = if token.unterminated {
                UNCLOSED_QUOTE
            } else {
                "Search text is not used in history; use app:, host:, port:, verdict:, \
                 answered:, proto: or rule:."
            };
            chips.push(HistoryChip {
                kind: HistoryChipKind::Text,
                value: token.text,
                problem: Some(problem.into()),
                blocks: true,
            });
            continue;
        };
        let kind = match prefix.as_str() {
            "verdict" => HistoryChipKind::Verdict,
            "app" => HistoryChipKind::App,
            "host" => HistoryChipKind::Host,
            "port" => HistoryChipKind::Port,
            "country" => HistoryChipKind::Country,
            "answered" => HistoryChipKind::Answered,
            "proto" => HistoryChipKind::Proto,
            _ => HistoryChipKind::Rule,
        };
        let total = values_in(&filter);
        // A quote left open swallowed the rest of the text, probably more
        // terms: nothing of it is sent, whatever the kind (`country:` too).
        let outcome = if token.unterminated {
            Err((UNCLOSED_QUOTE.to_string(), true))
        } else {
            add(&mut filter, kind, &value, total)
        };
        let (problem, blocks) = match outcome {
            Ok(()) => (None, false),
            Err((text, blocks)) => (Some(text), blocks),
        };
        chips.push(HistoryChip {
            kind,
            value,
            problem,
            blocks,
        });
    }
    HistoryTerms { filter, chips }
}

/// Take `value` into the filter, or say why not.
fn add(
    filter: &mut Filter,
    kind: HistoryChipKind,
    value: &str,
    total: usize,
) -> Result<(), (String, bool)> {
    use HistoryChipKind as K;
    if kind == K::Country {
        // Valid or not, history has no country to filter on.
        return Err((COUNTRY_NOT_AVAILABLE.into(), false));
    }
    if value.is_empty() {
        return Err((
            format!("{}: has no value, so the search is not run.", kind.name()),
            true,
        ));
    }
    let fail = |text: &str| Err((text.to_string(), true));
    // SQLite's LIKE stops reading a pattern at a NUL, which would turn a
    // substring into match-all; no control character is a search term.
    if matches!(kind, K::App | K::Host | K::Proto | K::Rule) && value.chars().any(char::is_control)
    {
        return fail("A value cannot hold control characters.");
    }
    let refused = |r: Refused| r.problem(kind);
    match kind {
        K::App | K::Host => {
            if value.chars().count() > SUBSTRING_CHARS_MAX {
                return fail("A value is too long (at most 128 characters).");
            }
            let list = if kind == K::App {
                &mut filter.apps
            } else {
                &mut filter.hosts
            };
            push(
                list,
                vec![value.to_string()],
                SUBSTRING_VALUES_MAX,
                total,
                |a, b| a.eq_ignore_ascii_case(b),
            )
            .map_err(refused)
        }
        K::Port => {
            let Some(port) = value
                .bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| value.parse::<u16>().ok())
                .flatten()
            else {
                return fail("Not a port number (0 to 65535).");
            };
            push(
                &mut filter.ports,
                vec![i64::from(port)],
                EXACT_VALUES_MAX,
                total,
                |a, b| a == b,
            )
            .map_err(refused)
        }
        K::Verdict => {
            let Some(actions) = verdict_actions(value) else {
                return fail("Not a verdict history can filter on (allow or deny).");
            };
            push(
                &mut filter.actions,
                actions,
                EXACT_VALUES_MAX,
                total,
                |a, b| a == b,
            )
            .map_err(refused)
        }
        K::Answered => {
            let value = value.to_ascii_lowercase();
            if !ANSWERED_BY.contains(&value.as_str()) {
                return fail(
                    "Not a known source of the answer (rule, default, filter-paused, \
                     no-answer, gui or unknown).",
                );
            }
            push(
                &mut filter.answered_by,
                vec![value],
                EXACT_VALUES_MAX,
                total,
                |a, b| a == b,
            )
            .map_err(refused)
        }
        K::Proto => {
            let value = value.to_ascii_lowercase();
            if value.chars().count() > PROTOCOL_CHARS_MAX {
                return fail("A protocol is at most 16 characters.");
            }
            push(
                &mut filter.protocols,
                vec![value],
                EXACT_VALUES_MAX,
                total,
                |a, b| a == b,
            )
            .map_err(refused)
        }
        K::Rule | K::Text | K::Country => {
            // `Text` and `Country` never get here: the first has no term, the
            // second returned above.
            if value.chars().count() > RULE_CHARS_MAX {
                return fail("A rule name is at most 256 characters.");
            }
            push(
                &mut filter.rules,
                vec![value.to_string()],
                EXACT_VALUES_MAX,
                total,
                |a, b| a == b,
            )
            .map_err(refused)
        }
    }
}

#[cfg(test)]
mod tests;
