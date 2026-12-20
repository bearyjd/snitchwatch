use super::*;
use snitchwatch_bridge::ws_messages::ProfileAuditConsent;

fn view() -> View {
    let mut view = View::default();
    view.sync_session(Some(7));
    view.open(true);
    view
}

fn request(view: &mut View, action: Action) -> String {
    view.start(action, Instant::now())
        .unwrap()
        .request_id()
        .unwrap()
        .into()
}

fn page(seq: u64, next: Option<u64>, enabled: Option<bool>) -> Outcome {
    Outcome::Page {
        records: serde_json::from_value(json!([{
            "seq": seq, "atMs": 1, "kind": "activated", "trigger": "network", "network": "canary-ssid",
        }])).unwrap(),
        next_before_seq: next,
        persistent: true,
        reason: None,
        dropped_since_load: 0,
        records_kept: MAX_RECORDS,
        max_age_days: MAX_AGE_DAYS,
        network_settings: enabled.map(|enabled| NetworkSettings {
            enabled,
            consent: enabled.then(|| ProfileAuditConsent {
                text_id: PROFILE_AUDIT_NETWORKS_CONSENT_TEXT_ID.into(),
                accepted_ms: 1,
                accepted_by_uid: Some(42),
            }),
        }),
    }
}

#[test]
fn profile_audit_paging_ignores_foreign_and_old_session_replies() {
    let mut view = view();
    let first = request(&mut view, Action::Refresh);
    assert!(!view.reply("other-session", page(53, None, Some(true))));
    assert!(view.reply(&first, page(10, Some(10), Some(true))));
    let older = view.start(Action::Older, Instant::now()).unwrap();
    assert!(matches!(
        older,
        ClientMessage::ProfileAudit {
            before_seq: Some(10),
            ..
        }
    ));
    assert!(view.reply(older.request_id().unwrap(), page(8, None, Some(true))));
    assert_eq!(view.rows.iter().map(|r| r.seq).collect::<Vec<_>>(), [10, 8]);
    assert!(!view.snapshot()["older"].as_bool().unwrap());

    let stale = request(&mut view, Action::Refresh);
    view.sync_session(None);
    view.sync_session(Some(8));
    assert!(!view.reply(&stale, page(99, None, Some(true))));
    assert!(view.rows.is_empty());
    assert!(view.settings.is_none());
    assert!(view.start(Action::Enable, Instant::now()).is_none());
}

#[test]
fn profile_audit_paging_refreshes_when_network_consent_changes() {
    let mut view = view();
    let first = request(&mut view, Action::Refresh);
    view.reply(&first, page(10, Some(10), Some(true)));
    let older = request(&mut view, Action::Older);
    view.reply(&older, page(9, None, Some(false)));
    assert!(view.rows.is_empty());
    assert!(view.refresh);
}

#[test]
fn profile_audit_failed_disk_changes_are_not_reported_as_success() {
    let mut view = view();
    let first = request(&mut view, Action::Refresh);
    view.reply(&first, page(10, None, Some(true)));
    let disable = request(&mut view, Action::Disable);
    view.reply(
        &disable,
        Outcome::Networks {
            enabled: false,
            consent: None,
            erased: Some(false),
            reason: Some("the saved network names couldn't be erased".into()),
        },
    );
    assert!(view.erase_retry && view.refresh);
    assert!(view.rows[0].network.is_none());
    assert!(view.snapshot()["notice"]
        .as_str()
        .unwrap()
        .contains("couldn't be erased"));
    let refresh = request(&mut view, Action::Refresh);
    view.reply(&refresh, Outcome::Busy);
    assert!(view.snapshot()["notice"]
        .as_str()
        .unwrap()
        .contains("couldn't be erased"));
    let retry = request(&mut view, Action::Disable);
    view.reply(
        &retry,
        Outcome::Networks {
            enabled: false,
            consent: None,
            erased: Some(true),
            reason: None,
        },
    );
    assert!(!view.erase_retry);
    let clear = request(&mut view, Action::Clear);
    view.reply(
        &clear,
        Outcome::Cleared {
            cleared: false,
            reason: Some("the saved file was unchanged".into()),
        },
    );
    assert!(view.rows.is_empty());
    assert!(view.snapshot()["notice"]
        .as_str()
        .unwrap()
        .contains("saved file was unchanged"));
}

#[test]
fn older_profile_audit_pages_do_not_enable_recording_controls() {
    let mut view = view();
    let first = request(&mut view, Action::Refresh);
    let wire = json!({
        "action": "profileAudit", "requestId": first, "outcome": "page",
        "records": [], "persistent": true, "reason": null,
        "droppedSinceLoad": 0, "recordsKept": 200, "maxAgeDays": 90
    });
    let parsed: snitchwatch_bridge::ws_messages::ServerMessage =
        serde_json::from_value(wire).unwrap();
    assert!(matches!(
        parsed,
        snitchwatch_bridge::ws_messages::ServerMessage::ProfileAudit {
            outcome: Outcome::Page {
                network_settings: None,
                ..
            },
            ..
        }
    ));
    view.reply(&first, page(10, None, None));
    assert!(view.start(Action::Disable, Instant::now()).is_none());
    assert!(view.start(Action::Enable, Instant::now()).is_none());
}

#[test]
fn profile_audit_reopening_discards_old_reads_but_keeps_mutation_results() {
    let mut view = view();
    let first = request(&mut view, Action::Refresh);
    view.reply(&first, page(10, Some(10), Some(true)));
    let older = request(&mut view, Action::Older);
    view.open(false);
    view.open(true);
    assert_eq!(view.snapshot()["rows"], json!([]));
    assert!(view.snapshot()["settings"].is_null());
    assert!(view.start(Action::Refresh, Instant::now()).is_none());
    assert!(view.reply(&older, page(9, None, Some(true))));
    assert!(view.snapshot()["settings"].is_null());
    assert!(view.rows.is_empty() && view.refresh);

    let fresh = request(&mut view, Action::Refresh);
    view.reply(&fresh, page(12, None, Some(true)));
    let disable = request(&mut view, Action::Disable);
    view.open(false);
    view.open(true);
    assert!(view.reply(
        &disable,
        Outcome::Networks {
            enabled: false,
            consent: None,
            erased: Some(false),
            reason: Some("the saved network names couldn't be erased".into()),
        }
    ));
    assert!(view.erase_retry);
    assert_eq!(view.snapshot()["settings"]["enabled"], false);
    assert!(view.snapshot()["notice"]
        .as_str()
        .unwrap()
        .contains("couldn't be erased"));
}
