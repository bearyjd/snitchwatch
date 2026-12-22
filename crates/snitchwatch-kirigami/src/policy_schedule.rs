//! Read-only projections of policy evidence for the Schedules sheet.

use serde_json::{json, Value};
use snitchwatch_bridge::cache::rules::estimated_expiry_secs;
use snitchwatch_bridge::translator::verdict::strip_display_hazards;

use crate::rules::row_store::Rule;

const MAX_UPCOMING: usize = 64;

pub(crate) fn current(snapshot_session: Option<u64>) -> bool {
    snapshot_session.is_some_and(|id| {
        crate::bridge_runtime::handles().is_some_and(|handles| handles.is_current_session(id))
    })
}

pub(crate) fn display(text: &str) -> String {
    strip_display_hazards(&text.chars().take(256).collect::<String>())
}

pub(crate) fn timed_rules(rules: &[Rule], now: i64, incomplete_list: bool) -> Value {
    let mut next = Vec::new();
    let (mut uncertain, mut once, mut until_restart) = (0, 0, 0);
    for rule in rules.iter().filter(|rule| rule.enabled) {
        match rule.duration.as_str() {
            "always" => {}
            "once" => once += 1,
            "until restart" => until_restart += 1,
            duration => {
                let estimate = estimated_expiry_secs(rule.created, duration)
                    .filter(|&expiry| expiry > now)
                    .and_then(|expiry| expiry.checked_mul(1000))
                    .filter(|&ms| ms <= 8_640_000_000_000_000);
                if let Some(ms) = estimate {
                    next.push((ms, rule));
                } else {
                    // A past stamp is not proof that the daemon's timer ran.
                    uncertain += 1;
                }
            }
        }
    }
    next.sort_unstable_by(|(a, first), (b, second)| (a, &first.name).cmp(&(b, &second.name)));
    let count = next.len();
    let upcoming: Vec<_> = next
        .into_iter()
        .take(MAX_UPCOMING)
        .map(|(at, rule)| {
            json!({
                "display": display(rule.shown_name()),
                "duration": display(&rule.duration),
                "atMs": at,
            })
        })
        .collect();
    json!({
        "upcoming": upcoming, "count": count, "uncertain": uncertain, "once": once,
        "untilRestart": until_restart, "incompleteList": incomplete_list,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(name: &str, duration: &str, created: i64, enabled: bool) -> Rule {
        Rule {
            name: name.to_owned(),
            duration: duration.to_owned(),
            created,
            enabled,
            ..Rule::default()
        }
    }

    #[test]
    fn timed_rules_are_estimates_and_event_driven_rules_have_no_dates() {
        let rows = [
            rule("later", "5m", 100, true),
            rule("early\u{202e}", "1m", 100, true),
            rule("disabled", "1m", 100, false),
            rule("unknown", "1m", 0, true),
            rule("past", "1m", 1, true),
            rule("event", "once", 100, true),
            rule("restart", "until restart", 100, true),
            rule("permanent", "always", 100, true),
        ];
        let snapshot = timed_rules(&rows, 101, true);
        assert_eq!(snapshot["upcoming"][0]["display"], "early");
        assert_eq!(snapshot["upcoming"][0]["atMs"], 160000);
        assert_eq!(snapshot["upcoming"][1]["atMs"], 400000);
        assert_eq!(snapshot["count"], 2);
        assert_eq!(snapshot["uncertain"], 2);
        assert_eq!(snapshot["once"], 1);
        assert_eq!(snapshot["untilRestart"], 1);
        assert_eq!(snapshot["incompleteList"], true);
    }

    #[test]
    fn reporting_is_bounded_and_requires_a_live_snapshot() {
        let rows: Vec<_> = (0..80)
            .map(|i| rule(&i.to_string(), "1h", 100 + i, true))
            .collect();
        let snapshot = timed_rules(&rows, 200, false);
        assert_eq!(snapshot["count"], 80);
        assert_eq!(snapshot["upcoming"].as_array().unwrap().len(), MAX_UPCOMING);
        assert!(!current(None));
    }
}
