use super::*;
use snitchwatch_bridge::ws_messages::HistoryControlOutcome as Outcome;

fn token() -> Value {
    json!("0123456789abcdef")
}

#[test]
fn nothing_can_be_spent_without_a_held_preview() {
    let mut held = Previews::default();
    assert_eq!(held.take(Purpose::Clear), None);
    assert_eq!(held.take(Purpose::Delete), None);
    assert!(!held.holds(Purpose::Clear));
}

#[test]
fn a_preview_token_is_spent_once() {
    let mut held = Previews::default();
    held.hold(Purpose::Clear, token());
    assert!(held.holds(Purpose::Clear));
    assert_eq!(held.take(Purpose::Clear), Some(token()));
    assert_eq!(held.take(Purpose::Clear), None, "token reuse is refused");
}

#[test]
fn a_token_is_bound_to_what_it_was_previewed_for() {
    let mut held = Previews::default();
    held.hold(Purpose::Delete, token());
    assert_eq!(held.take(Purpose::Clear), None);
    assert!(held.holds(Purpose::Delete), "a wrong-purpose take keeps it");
    assert_eq!(held.take(Purpose::Delete), Some(token()));
}

#[test]
fn a_new_preview_replaces_the_old_and_discard_drops_it() {
    let mut held = Previews::default();
    held.hold(Purpose::Clear, json!("aaaaaaaaaaaaaaaa"));
    held.hold(Purpose::Delete, json!("bbbbbbbbbbbbbbbb"));
    assert_eq!(held.take(Purpose::Clear), None);
    held.discard();
    assert_eq!(held.take(Purpose::Delete), None);
}

/// One reply per wire kind, built from the bridge's own types so a
/// renamed field or kind breaks this test. The match has no wildcard: a
/// new bridge kind fails to compile until the GUI says something for it.
fn every_kind() -> Vec<(Outcome, bool)> {
    let all = vec![
        Outcome::Cleared,
        Outcome::ClearedNotResumed { kept: 3 },
        Outcome::ClearedNotDurable,
        Outcome::ClearedWithWarnings,
        Outcome::OutcomeUnknown,
        Outcome::DataLeft,
        Outcome::RollbackFailed,
        Outcome::Incomplete,
        Outcome::Failed,
        Outcome::Busy,
        Outcome::Unavailable,
        Outcome::StaleToken,
        Outcome::Changed,
        Outcome::TooManyCarried,
        Outcome::InvalidRequest,
        Outcome::Deleted,
        // Replies to the scoped removals (PR 10b), which this GUI does not
        // send yet: unrecognised here.
        Outcome::Removed { events: 2 },
        Outcome::PartiallyRemoved { events: 2 },
        Outcome::RemovedNotResumed { events: 2 },
        serde_json::from_value(json!({"outcome": "previewed", "token": "0123456789abcdef",
            "count": 1, "fromMs": null, "toMs": null, "approxBytes": 1, "leftover": false}))
        .unwrap(),
    ];
    all.into_iter()
        .map(|outcome| {
            let refreshes = match &outcome {
                Outcome::Cleared
                | Outcome::ClearedNotResumed { .. }
                | Outcome::ClearedNotDurable
                | Outcome::ClearedWithWarnings
                | Outcome::OutcomeUnknown
                | Outcome::DataLeft
                | Outcome::RollbackFailed
                | Outcome::Incomplete
                | Outcome::Failed
                // Not a reply to a clear: treated as unrecognised.
                | Outcome::Deleted
                | Outcome::Removed { .. }
                | Outcome::PartiallyRemoved { .. }
                | Outcome::RemovedNotResumed { .. }
                | Outcome::Previewed { .. } => true,
                Outcome::Busy
                | Outcome::Unavailable
                | Outcome::StaleToken
                | Outcome::Changed
                | Outcome::TooManyCarried
                | Outcome::InvalidRequest => false,
            };
            (outcome, refreshes)
        })
        .collect()
}

fn label(outcome: &Outcome) -> String {
    reply(outcome)["outcome"].to_string()
}

fn reply(outcome: &Outcome) -> Value {
    serde_json::to_value(ServerMessage::HistoryControlResult {
        request_id: "history-ui-1".into(),
        outcome: outcome.clone(),
    })
    .unwrap()
}

#[test]
fn every_clear_outcome_kind_has_its_own_accurate_text() {
    let mut seen = std::collections::HashSet::new();
    for (outcome, refreshes) in every_kind() {
        let result = clear_result(&reply(&outcome));
        assert!(!result.notice.is_empty(), "{}", label(&outcome));
        assert_eq!(result.refresh, refreshes, "{}", label(&outcome));
        let foreign = matches!(
            outcome,
            Outcome::Deleted
                | Outcome::Previewed { .. }
                | Outcome::Removed { .. }
                | Outcome::PartiallyRemoved { .. }
                | Outcome::RemovedNotResumed { .. }
        );
        if foreign {
            assert!(
                result.notice.contains("does not recognise"),
                "{}",
                label(&outcome)
            );
        } else {
            assert!(
                seen.insert(result.notice.clone()),
                "shared text: {}",
                result.notice
            );
        }
    }
}

#[test]
fn partial_and_unknown_outcomes_never_claim_a_clean_result() {
    let text = |outcome| clear_result(&reply(&outcome)).notice;
    let unknown = text(Outcome::OutcomeUnknown);
    assert!(unknown.contains("cannot tell") && !unknown.contains("Nothing was cleared"));
    let kept = text(Outcome::ClearedNotResumed { kept: 3 });
    assert!(kept.contains("cleared") && kept.contains('3') && kept.contains("not be resumed"));
    assert!(text(Outcome::ClearedNotDurable).contains("power loss"));
    assert!(text(Outcome::DataLeft).contains("still be on disk"));
    assert!(text(Outcome::RollbackFailed).contains("recording may be off"));
    for failed in [Outcome::Failed, Outcome::Incomplete] {
        assert!(!text(failed).contains("Nothing was cleared"));
    }
    let ok = text(Outcome::Cleared);
    assert!(ok.contains("cleared") && !ok.contains("could not"));
    // Refused before anything is touched: "Nothing was cleared" is true.
    for refused in [Outcome::StaleToken, Outcome::InvalidRequest] {
        assert!(
            text(refused.clone()).contains("Nothing was cleared"),
            "{}",
            label(&refused)
        );
    }
    // Refused after the bridge may already have finished an earlier removal's
    // leftover: only the current history is certainly untouched.
    for refused in [
        Outcome::Busy,
        Outcome::Unavailable,
        Outcome::Changed,
        Outcome::TooManyCarried,
    ] {
        let notice = text(refused.clone());
        assert!(
            notice.contains("current history was not cleared")
                && !notice.contains("Nothing was cleared"),
            "{}: {notice}",
            label(&refused)
        );
    }
}

#[test]
fn an_unrecognised_clear_reply_asks_for_a_refresh() {
    let result = clear_result(&json!({"outcome": "somethingNew"}));
    assert!(result.refresh && result.notice.contains("Refresh"));
    assert!(clear_result(&json!({})).refresh);
}

fn status(days: u16) -> Value {
    json!({"retentionDays": days, "budgetMib": 64, "enabled": true})
}

#[test]
fn retention_can_only_be_raised_and_keeps_the_budget() {
    let request = retention_request(&status(7), 30).unwrap();
    assert_eq!(request["action"], "historyRetention");
    assert_eq!(request["retentionDays"], 30);
    assert_eq!(request["budgetMib"], 64);
    assert!(retention_request(&status(30), 90).is_ok());
    assert!(retention_request(&status(30), 30).is_err(), "no-op");
    assert!(retention_request(&status(30), 7).is_err(), "reduction");
    assert!(
        retention_request(&status(30), 45).is_err(),
        "not a bridge value"
    );
    assert!(retention_request(&status(30), -1).is_err());
    assert!(retention_request(&json!({}), 30).is_err(), "no status");
    assert!(
        retention_request(&json!({"retentionDays": 7}), 30).is_err(),
        "no budget"
    );
}

#[test]
fn a_lost_reply_to_clear_or_retention_is_never_silent() {
    for op in [Op::Clear, Op::Retention(30)] {
        let held = lost_reply_notice(&op, None).expect("a destructive request lost its reply");
        assert!(
            held.contains("may or may not"),
            "{op:?} must not claim a result: {held}"
        );
    }
    // A clear whose follow-up status check was lost keeps what the clear said.
    let kept = lost_reply_notice(&Op::Other, Some("History cleared.".into())).unwrap();
    assert_eq!(kept, "History cleared.");
    // A lost page or status reply says nothing: the refresh that follows repairs it.
    assert_eq!(lost_reply_notice(&Op::Other, None), None);
    assert_eq!(lost_reply_notice(&Op::Preview(Purpose::Clear), None), None);
}

#[test]
fn a_timed_out_request_keeps_the_outcome_it_was_holding() {
    let plain = unconfirmed_notice(&Op::Other, None);
    assert!(plain.contains("did not confirm") && plain.contains("Refresh"));
    let held = unconfirmed_notice(&Op::Other, Some("History cleared."));
    assert!(
        held.starts_with("History cleared. ") && held.contains("did not confirm"),
        "{held}"
    );
    let clear = unconfirmed_notice(&Op::Clear, None);
    assert!(clear.contains("may or may not"), "{clear}");
    assert!(unconfirmed_notice(&Op::Retention(90), None).contains("retention"));
}
