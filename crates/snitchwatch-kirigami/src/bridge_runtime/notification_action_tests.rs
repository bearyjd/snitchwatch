//! Prompt-slot plan Part B, through the runtime's session state: a desktop
//! notification's "Allow" and "Deny" do what the inline buttons do,
//! for the row's own session, and do nothing for a row that no longer waits
//! there. (Kept out of `tests.rs`, which is near the 800-line cap.)

use super::*;
use crate::inline_deny::InlineDeny;
use crate::notification_actions::{act, still_waiting, ActionOutcome, NoticeAction};
use snitchwatch_bridge::ws_messages::{
    ConnectionRow, VerdictAction, VerdictDuration, VerdictScope,
};

fn handles_and_queue() -> (
    BridgeHandles,
    Arc<Mutex<ConnectionState>>,
    mpsc::Receiver<QueuedClientMessage>,
) {
    let (broadcast_tx, _) = broadcast::channel(1);
    let (inbound_tx, inbound_rx) = mpsc::channel(8);
    let connection = Arc::new(Mutex::new(ConnectionState::default()));
    let handles = BridgeHandles {
        broadcast_tx,
        inbound_tx,
        runtime: Handle::current(),
        connection: connection.clone(),
        held_back: HeldBackNotices::default(),
    };
    (handles, connection, inbound_rx)
}

fn row(id: &str, process_path: Option<&str>) -> ConnectionRow {
    ConnectionRow {
        id: id.into(),
        process: "curl".into(),
        process_path: process_path.map(str::to_owned),
        dst_host: "example.com".into(),
        dst_ip: "93.184.216.34".into(),
        dst_port: 443,
        protocol: "tcp".into(),
        src_ip: None,
        src_port: None,
        direction: "outgoing".into(),
        action: None,
        bytes_sent: 0,
        bytes_received: 0,
        started_at_ms: 0,
        matched_rule: None,
        auto_answer: None,
        answer_deadline_ms: None,
        deferred: false,
        decided_by_default: false,
    }
}

fn insert(connection: &Mutex<ConnectionState>, session: u64, rows: Vec<ConnectionRow>) {
    pending_rows::observe(
        connection,
        session,
        &ServerMessage::InsertConnectionRows { rows },
    );
}

/// The next queued verdict: (session, wire row id, verdict, duration).
fn queued(
    inbound_rx: &mut mpsc::Receiver<QueuedClientMessage>,
) -> (u64, String, VerdictAction, VerdictDuration) {
    let queued = inbound_rx.try_recv().expect("a verdict was queued");
    match queued.message {
        ClientMessage::SetVerdict {
            row_id,
            verdict,
            scope,
            duration,
            remember,
        } => {
            assert_eq!(scope, VerdictScope::ThisHost);
            let duration =
                snitchwatch_bridge::ws_messages::effective_verdict_duration(duration, remember);
            (queued.connection_id, row_id, verdict, duration)
        }
        other => panic!("expected SetVerdict, got {other:?}"),
    }
}

#[tokio::test]
async fn allow_with_a_once_default_is_once_and_goes_to_the_rows_session() {
    let (handles, connection, mut inbound_rx) = handles_and_queue();
    let session = mark_connected(&connection, true);
    insert(
        &connection,
        session,
        vec![row("ask-1", Some("/usr/bin/curl"))],
    );

    assert_eq!(
        act(&handles, session, "ask-1", NoticeAction::Allow, "this_time"),
        ActionOutcome::Sent
    );
    assert_eq!(
        queued(&mut inbound_rx),
        (
            session,
            "ask-1".into(),
            VerdictAction::Allow,
            VerdictDuration::Once
        )
    );
}

/// The LS redesign's persistence fix: an Allow from a notification remembers
/// for the Settings duration, where a rule can be bound, and says so when it
/// can't.
#[tokio::test]
async fn allow_follows_the_settings_duration_where_a_rule_can_be_bound() {
    let cases = [
        (
            true,
            Some("/usr/bin/curl"),
            "forever",
            VerdictDuration::Always,
            ActionOutcome::Sent,
        ),
        (
            true,
            Some("/usr/bin/curl"),
            "until_restart",
            VerdictDuration::UntilRestart,
            ActionOutcome::Sent,
        ),
        (
            false,
            Some("/usr/bin/curl"),
            "forever",
            VerdictDuration::Once,
            ActionOutcome::AllowedOnce(InlineDeny::BridgeTooOld),
        ),
        (
            true,
            Some("Kernel connection"),
            "forever",
            VerdictDuration::Once,
            ActionOutcome::AllowedOnce(InlineDeny::ProgramUnknown),
        ),
        // A default of "Once" asked for nothing to remember: nothing to explain.
        (
            true,
            Some("Kernel connection"),
            "this_time",
            VerdictDuration::Once,
            ActionOutcome::Sent,
        ),
    ];
    let (handles, connection, mut inbound_rx) = handles_and_queue();
    for (app_bound_rules, path, default, duration, outcome) in cases {
        disconnect_and_discard(&connection, &mut inbound_rx);
        let session = mark_connected(&connection, app_bound_rules);
        insert(&connection, session, vec![row("ask-1", path)]);
        assert_eq!(
            act(&handles, session, "ask-1", NoticeAction::Allow, default),
            outcome,
            "{app_bound_rules} {path:?} {default}"
        );
        assert_eq!(
            queued(&mut inbound_rx),
            (session, "ask-1".into(), VerdictAction::Allow, duration),
            "{app_bound_rules} {path:?} {default}"
        );
    }
}

#[tokio::test]
async fn deny_is_remembered_only_for_a_known_program_on_a_capable_bridge() {
    let cases = [
        (
            true,
            Some("/usr/bin/curl"),
            VerdictDuration::UntilRestart,
            ActionOutcome::Sent,
        ),
        (
            false,
            Some("/usr/bin/curl"),
            VerdictDuration::Once,
            ActionOutcome::DeniedOnce(InlineDeny::BridgeTooOld),
        ),
        (
            true,
            Some("Kernel connection"),
            VerdictDuration::Once,
            ActionOutcome::DeniedOnce(InlineDeny::ProgramUnknown),
        ),
        (
            true,
            None,
            VerdictDuration::Once,
            ActionOutcome::DeniedOnce(InlineDeny::ProgramUnknown),
        ),
    ];
    let (handles, connection, mut inbound_rx) = handles_and_queue();
    for (app_bound_rules, path, duration, outcome) in cases {
        disconnect_and_discard(&connection, &mut inbound_rx);
        let session = mark_connected(&connection, app_bound_rules);
        insert(&connection, session, vec![row("ask-1", path)]);
        assert_eq!(
            act(&handles, session, "ask-1", NoticeAction::Deny, "this_time"),
            outcome,
            "{app_bound_rules} {path:?}"
        );
        assert_eq!(
            queued(&mut inbound_rx),
            (session, "ask-1".into(), VerdictAction::Deny, duration),
            "{app_bound_rules} {path:?}"
        );
    }
}

#[tokio::test]
async fn an_action_on_a_row_that_no_longer_waits_sends_nothing() {
    let (handles, connection, mut inbound_rx) = handles_and_queue();
    let session = mark_connected(&connection, true);
    insert(
        &connection,
        session,
        vec![
            row("ask-1", Some("/usr/bin/curl")),
            row("ask-2", Some("/usr/bin/curl")),
            row("ask-3", Some("/usr/bin/curl")),
        ],
    );
    // Answered elsewhere, put off, withdrawn.
    pending_rows::observe(
        &connection,
        session,
        &ServerMessage::UpdateConnectionRows {
            rows: vec![
                ConnectionRow {
                    action: Some("allow".into()),
                    ..row("ask-1", Some("/usr/bin/curl"))
                },
                ConnectionRow {
                    deferred: true,
                    ..row("ask-2", Some("/usr/bin/curl"))
                },
            ],
        },
    );
    pending_rows::observe(
        &connection,
        session,
        &ServerMessage::RemoveConnectionRows {
            ids: vec!["ask-3".into()],
        },
    );
    for id in ["ask-1", "ask-2", "ask-3", "ask-9"] {
        for action in [NoticeAction::Allow, NoticeAction::Deny] {
            assert_eq!(
                act(&handles, session, id, action, "this_time"),
                ActionOutcome::NoLongerWaiting,
                "{id} {action:?}"
            );
        }
    }
    assert!(inbound_rx.try_recv().is_err(), "nothing may be sent");

    // A new session that reuses the wire id: the old notice is stale, and a
    // message for the old session doesn't reach the new one's rows.
    insert(
        &connection,
        session,
        vec![row("ask-4", Some("/usr/bin/curl"))],
    );
    disconnect_and_discard(&connection, &mut inbound_rx);
    let next = mark_connected(&connection, true);
    insert(
        &connection,
        session,
        vec![row("ask-5", Some("/usr/bin/curl"))],
    );
    insert(&connection, next, vec![row("ask-4", Some("/usr/bin/curl"))]);
    assert_eq!(
        act(&handles, session, "ask-4", NoticeAction::Allow, "this_time"),
        ActionOutcome::NoLongerWaiting
    );
    assert_eq!(handles.pending_row(next, "ask-5"), None);
    assert!(inbound_rx.try_recv().is_err(), "nothing may be sent");
    assert_eq!(
        act(&handles, next, "ask-4", NoticeAction::Allow, "this_time"),
        ActionOutcome::Sent
    );
}

#[tokio::test]
async fn an_answer_that_cant_be_queued_says_so() {
    let (handles, connection, inbound_rx) = handles_and_queue();
    let session = mark_connected(&connection, true);
    insert(
        &connection,
        session,
        vec![row("ask-1", Some("/usr/bin/curl"))],
    );
    drop(inbound_rx);
    assert_eq!(
        act(&handles, session, "ask-1", NoticeAction::Allow, "this_time"),
        ActionOutcome::NotSent
    );
}

#[tokio::test]
async fn a_pending_notice_is_announced_only_while_its_row_waits_in_its_session() {
    let (handles, connection, mut inbound_rx) = handles_and_queue();
    let session = mark_connected(&connection, true);
    let notice = |row_id| BridgeNotice::Pending {
        row_id,
        process: "curl".into(),
    };
    insert(
        &connection,
        session,
        vec![row("ask-1", Some("/usr/bin/curl")), row("ask-2", None)],
    );
    let (wire_id, waiting) = still_waiting(&handles, session, &notice(1)).expect("still waiting");
    assert_eq!(wire_id, "ask-1");
    assert_eq!(waiting.dst_host, "example.com");

    // Answered during the grace period, e.g. by a tray-only pause.
    pending_rows::observe(
        &connection,
        session,
        &ServerMessage::UpdateConnectionRows {
            rows: vec![ConnectionRow {
                action: Some("allow".into()),
                ..row("ask-1", Some("/usr/bin/curl"))
            }],
        },
    );
    assert!(still_waiting(&handles, session, &notice(1)).is_none());
    assert!(
        still_waiting(&handles, session, &notice(9)).is_none(),
        "an unknown row"
    );
    assert!(
        still_waiting(&handles, session, &BridgeNotice::DaemonAway).is_none(),
        "not a prompt"
    );

    // The session ended: its notice is stale even for a row that waited.
    disconnect_and_discard(&connection, &mut inbound_rx);
    assert!(still_waiting(&handles, session, &notice(2)).is_none());
}

/// What `act_and_confirm` reports for each way the bridge can settle the
/// row after an Allow was sent.
#[tokio::test]
async fn the_bridges_update_tells_a_won_race_from_a_lost_one() {
    use crate::notification_actions::act_and_confirm;
    use snitchwatch_bridge::ws_messages::AutoAnswer;

    let (handles, connection, mut inbound_rx) = handles_and_queue();
    let session = mark_connected(&connection, true);
    let decided = |action: &str| ConnectionRow {
        action: Some(action.into()),
        ..row("ask-1", Some("/usr/bin/curl"))
    };
    let update = |row: ConnectionRow| ServerMessage::UpdateConnectionRows { rows: vec![row] };
    let cases = [
        (update(decided("allow")), ActionOutcome::Sent),
        (update(decided("deny")), ActionOutcome::AlreadyAnswered),
        (
            update(ConnectionRow {
                auto_answer: Some(AutoAnswer::FilterPaused),
                ..decided("allow")
            }),
            ActionOutcome::AlreadyAnswered,
        ),
        (
            update(ConnectionRow {
                deferred: true,
                ..row("ask-1", Some("/usr/bin/curl"))
            }),
            ActionOutcome::AlreadyAnswered,
        ),
        (
            ServerMessage::RemoveConnectionRows {
                ids: vec!["ask-1".into()],
            },
            ActionOutcome::NoLongerWaiting,
        ),
    ];
    for (settling, expected) in cases {
        insert(
            &connection,
            session,
            vec![row("ask-1", Some("/usr/bin/curl"))],
        );
        let asking = handles.clone();
        let answer = tokio::spawn(async move {
            act_and_confirm(&asking, session, "ask-1", NoticeAction::Allow, "this_time").await
        });
        // Sent: so it is already listening for the update.
        inbound_rx.recv().await.expect("the answer was sent");
        handles
            .broadcast_tx
            .send(ReceivedServerMessage {
                connection_id: session,
                message: settling.clone(),
            })
            .unwrap();
        assert_eq!(answer.await.unwrap(), expected, "{settling:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn no_word_from_the_bridge_keeps_the_outcome() {
    use crate::notification_actions::act_and_confirm;

    let (handles, connection, mut inbound_rx) = handles_and_queue();
    let session = mark_connected(&connection, true);
    insert(
        &connection,
        session,
        vec![row("ask-1", Some("/usr/bin/curl"))],
    );
    assert_eq!(
        act_and_confirm(&handles, session, "ask-1", NoticeAction::Deny, "this_time").await,
        ActionOutcome::Sent
    );
    assert!(inbound_rx.try_recv().is_ok(), "the answer was sent");
    // A stale row is still refused at once.
    assert_eq!(
        act_and_confirm(&handles, session, "ask-9", NoticeAction::Deny, "this_time").await,
        ActionOutcome::NoLongerWaiting
    );
}

/// The notification server is replaced while a pending notice is shown: its
/// buttons are void, so the notice is closed on the server that showed it,
/// and the row, unanswered, still waits for the window.
#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_notification_server_closes_the_notice_and_the_row_still_waits() {
    use crate::notification_signals::bus_tests::{closed, notified, PrivateBus};
    use crate::pending_notice::{show_and_answer, NoticeEnd, PendingTarget};

    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let server = bus.notification_server().await;
    let listener = bus.connect().await;
    let (handles, connection, mut inbound_rx) = handles_and_queue();
    let session = mark_connected(&connection, true);
    insert(
        &connection,
        session,
        vec![row("ask-1", Some("/usr/bin/curl"))],
    );
    let notice = BridgeNotice::Pending {
        row_id: 1,
        process: "curl".into(),
    };
    let target = PendingTarget::of(&handles, session, &notice).expect("still waiting");
    let shown = tokio::spawn(async move { show_and_answer(&listener, target, || {}).await });
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while notified(&server).await == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the notice was never shown"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let _newer = bus.notification_server().await;
    let end = tokio::time::timeout(Duration::from_secs(5), shown)
        .await
        .expect("the takeover never ended the notice")
        .unwrap();
    assert_eq!(end, NoticeEnd::Voided);
    assert_eq!(closed(&server).await, [7]);
    assert!(handles.pending_row(session, "ask-1").is_some());
    assert!(inbound_rx.try_recv().is_err(), "nothing was answered");
}

/// r11 (Plasma 6.7.4): a click on the pending notification answers the
/// prompt. The notice is resident, so the server keeps it after the click:
/// it is closed here, on the server that showed it.
#[tokio::test(flavor = "multi_thread")]
async fn a_click_on_the_notification_answers_and_closes_it() {
    use crate::notification_signals::bus_tests::{closed, notified, server_clicks, PrivateBus};
    use crate::pending_notice::{show_and_answer, NoticeEnd, PendingTarget};

    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let server = bus.notification_server().await;
    let listener = bus.connect().await;
    let (handles, connection, mut inbound_rx) = handles_and_queue();
    let session = mark_connected(&connection, true);
    insert(
        &connection,
        session,
        vec![row("ask-1", Some("/usr/bin/curl"))],
    );
    let notice = BridgeNotice::Pending {
        row_id: 1,
        process: "curl".into(),
    };
    let target = PendingTarget::of(&handles, session, &notice).expect("still waiting");
    let shown = tokio::spawn(async move { show_and_answer(&listener, target, || {}).await });
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while notified(&server).await == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the notice was never shown"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    server_clicks(&server, "allow-once").await;
    let sent = tokio::time::timeout(Duration::from_secs(5), inbound_rx.recv())
        .await
        .expect("the click was never answered")
        .expect("the answer was queued");
    match sent.message {
        ClientMessage::SetVerdict {
            row_id, verdict, ..
        } => assert_eq!((row_id.as_str(), verdict), ("ask-1", VerdictAction::Allow)),
        other => panic!("expected SetVerdict, got {other:?}"),
    }
    assert_eq!(sent.connection_id, session);
    // The bridge applies it.
    handles
        .broadcast_tx
        .send(ReceivedServerMessage {
            connection_id: session,
            message: ServerMessage::UpdateConnectionRows {
                rows: vec![ConnectionRow {
                    action: Some("allow".into()),
                    ..row("ask-1", Some("/usr/bin/curl"))
                }],
            },
        })
        .unwrap();
    let end = tokio::time::timeout(Duration::from_secs(5), shown)
        .await
        .expect("the answer never finished")
        .unwrap();
    assert_eq!(end, NoticeEnd::Answered);
    assert_eq!(closed(&server).await, [7]);
}

/// PR #112 review L2: the clicked notice is closed alongside the answer, so
/// a server that never answers `CloseNotification` doesn't delay it, and
/// the close is given up after `CLOSE_WAIT`.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_never_closes_doesnt_delay_the_answer() {
    use crate::notification_signals::bus_tests::{notified, server_clicks, PrivateBus};
    use crate::notification_signals::CLOSE_WAIT;
    use crate::pending_notice::{show_and_answer, NoticeEnd, PendingTarget};

    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let (server, close_calls) = bus.notification_server_stuck_on_close().await;
    let listener = bus.connect().await;
    let (handles, connection, mut inbound_rx) = handles_and_queue();
    let session = mark_connected(&connection, true);
    insert(
        &connection,
        session,
        vec![row("ask-1", Some("/usr/bin/curl"))],
    );
    let notice = BridgeNotice::Pending {
        row_id: 1,
        process: "curl".into(),
    };
    let target = PendingTarget::of(&handles, session, &notice).expect("still waiting");
    let shown = tokio::spawn(async move { show_and_answer(&listener, target, || {}).await });
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while notified(&server).await == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the notice was never shown"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    server_clicks(&server, "allow-once").await;
    // The bound starts once the server has the close in hand, and sits just
    // under CLOSE_WAIT: an answer held up by the close would arrive a whole
    // CLOSE_WAIT after that, and load can't push a prompt answer that far.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while close_calls.load(std::sync::atomic::Ordering::SeqCst) == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the notice was never closed"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::timeout(CLOSE_WAIT - Duration::from_millis(300), inbound_rx.recv())
        .await
        .expect("the answer waited on CloseNotification")
        .expect("the answer was queued");
    handles
        .broadcast_tx
        .send(ReceivedServerMessage {
            connection_id: session,
            message: ServerMessage::UpdateConnectionRows {
                rows: vec![ConnectionRow {
                    action: Some("allow".into()),
                    ..row("ask-1", Some("/usr/bin/curl"))
                }],
            },
        })
        .unwrap();
    let end = tokio::time::timeout(CLOSE_WAIT * 3, shown)
        .await
        .expect("a stuck CloseNotification held the notice forever")
        .unwrap();
    assert_eq!(end, NoticeEnd::Answered);
}

/// 0d: a notice whose row stops waiting (decided by the daemon) or that
/// the user dismisses has run its course: `Ended`, with nothing answered.
#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_or_dismissed_notice_ends() {
    use crate::notification_signals::bus_tests::{notified, server_closes, PrivateBus};
    use crate::pending_notice::{show_and_answer, NoticeEnd, PendingTarget};

    let Some(bus) = PrivateBus::start() else {
        return;
    };
    for dismiss in [false, true] {
        let server = bus.notification_server().await;
        let listener = bus.connect().await;
        let (handles, connection, mut inbound_rx) = handles_and_queue();
        let session = mark_connected(&connection, true);
        insert(
            &connection,
            session,
            vec![row("ask-1", Some("/usr/bin/curl"))],
        );
        let notice = BridgeNotice::Pending {
            row_id: 1,
            process: "curl".into(),
        };
        let target = PendingTarget::of(&handles, session, &notice).expect("still waiting");
        let shown = tokio::spawn(async move { show_and_answer(&listener, target, || {}).await });
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while notified(&server).await == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "the notice was never shown"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        if dismiss {
            server_closes(&server, 2).await;
        } else {
            let decided = ConnectionRow {
                action: Some("allow".into()),
                ..row("ask-1", Some("/usr/bin/curl"))
            };
            insert(&connection, session, vec![decided]);
        }
        let end = tokio::time::timeout(Duration::from_secs(5), shown)
            .await
            .expect("the notice never ended")
            .unwrap();
        assert_eq!(end, NoticeEnd::Ended, "dismissed: {dismiss}");
        assert!(inbound_rx.try_recv().is_err(), "nothing was answered");
    }
}

/// 0d safety, as far as it can be tested without a Qt object: a suppressed
/// repeat is `Gate::Repeat` from `may_post`, maps to `Done`, and nothing is
/// sent. That the `Repeat` arm of `maybe_dispatch` does nothing else lives in
/// that match (it needs a Qt object, so it is covered by reading, not here).
#[tokio::test(flavor = "multi_thread")]
async fn a_suppressed_repeat_leaves_the_pending_row_waiting() {
    use crate::notification_controller::{look_for, may_post, Gate, PendingLook};
    use crate::notifier::CooldownGate;
    use crate::pending_notice::PendingTarget;

    let (handles, connection, mut inbound_rx) = handles_and_queue();
    let session = mark_connected(&connection, true);
    insert(
        &connection,
        session,
        vec![
            row("ask-1", Some("/usr/bin/curl")),
            row("ask-2", Some("/usr/bin/curl")),
        ],
    );
    let notice = |row_id| BridgeNotice::Pending {
        row_id,
        process: "curl".into(),
    };
    let first = PendingTarget::of(&handles, session, &notice(1)).expect("still waiting");
    let second = PendingTarget::of(&handles, session, &notice(2)).expect("still waiting");
    let gate = Mutex::new(CooldownGate::new());
    let now = std::time::Instant::now();
    let flow = first.flow_key();
    assert_eq!(second.flow_key(), flow);
    assert_eq!(
        may_post(&notice(1), Some(&flow), false, &gate, now),
        Gate::Post
    );
    let held = may_post(&notice(2), Some(&flow), false, &gate, now);
    assert_eq!(held, Gate::Repeat);
    assert!(matches!(look_for(held), PendingLook::Done));
    assert!(handles.pending_row(session, "ask-1").is_some());
    assert!(handles.pending_row(session, "ask-2").is_some());
    assert!(inbound_rx.try_recv().is_err(), "nothing was sent");
}
