use super::*;
use snitchwatch_proto::protocol::{Connection, StringInt};

fn connection(uid: u32) -> Connection {
    Connection {
        user_id: uid,
        process_id: 42,
        process_args: vec!["curl".into(), "--token=ArgCanary".into()],
        process_cwd: "/home/owner/work".into(),
        process_tree: vec![StringInt {
            key: "/home/owner/bin/tool".into(),
            value: 42,
        }],
        ..Default::default()
    }
}

#[test]
fn capture_requires_consent_and_cannot_repopulate_across_disable() {
    let details = ProcessDetails::load(None);
    assert!(details.capture_epoch().is_none());
    details.enable(CONSENT_TEXT_ID, Some(1000), 1).unwrap();
    let original = details.capture_epoch().unwrap();
    let conn = connection(1000);
    let stale = prepare(original, &conn, Some("/home/owner"), Source::Event, 1);
    details.disable().unwrap();
    details.enable(CONSENT_TEXT_ID, Some(1000), 2).unwrap();
    details.insert("event-1", stale);
    assert!(matches!(
        details.lookup("event-1", Some(1000)),
        Lookup::NotRetained
    ));

    let epoch = details.capture_epoch().unwrap();
    details.insert(
        "event-2",
        prepare(epoch, &conn, Some("/home/owner"), Source::Event, 2),
    );
    let Lookup::Details(owner) = details.lookup("event-2", Some(1000)) else {
        panic!("the owner should see details");
    };
    assert_eq!(owner.args.unwrap(), ["curl", "--token=[redacted]"]);
    assert_eq!(owner.cwd.as_deref(), Some("~/work"));
    for (uid, reason) in [
        (Some(1001), "args:otherUser"),
        (None, "args:unknownPeer"),
        (Some(65534), "args:unknownPeer"),
        (Some(u32::MAX), "args:unknownPeer"),
    ] {
        let Lookup::Details(result) = details.lookup("event-2", uid) else {
            panic!("ownership withholding should describe the fields");
        };
        assert!(result.args.is_none() && result.cwd.is_none() && result.tree.is_none());
        assert!(result.withheld.iter().any(|value| value == reason));
    }
    details.disable().unwrap();
    assert!(matches!(details.lookup("event-2", Some(1000)), Lookup::Off));
}

#[test]
fn settings_store_contains_only_consent_and_invalid_files_are_off() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let details = ProcessDetails::load(Some(dir.path()));
    assert!(!details.settings().enabled);
    assert!(details.enable("unrecognized", Some(1000), 1).is_err());
    details.enable(CONSENT_TEXT_ID, Some(1000), 2).unwrap();
    let conn = connection(1000);
    details.insert(
        "prompt-1",
        prepare(
            details.capture_epoch().unwrap(),
            &conn,
            None,
            Source::Prompt,
            3,
        ),
    );
    let path = dir.path().join(FILE_NAME);
    let contents = std::fs::read_to_string(&path).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&contents).unwrap();
    assert_eq!(
        saved,
        serde_json::json!({
            "v": 1, "enabled": true, "consentTextId": CONSENT_TEXT_ID,
            "acceptedMs": 2, "acceptedByUid": 1000
        })
    );
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let restarted = ProcessDetails::load(Some(dir.path()));
    assert!(restarted.settings().enabled);
    assert!(matches!(
        restarted.lookup("prompt-1", Some(1000)),
        Lookup::NotRetained
    ));

    std::fs::write(&path, br#"{"v":1,"enabled":true}"#).unwrap();
    assert!(!ProcessDetails::load(Some(dir.path())).settings().enabled);
    details.disable().unwrap();
    assert!(!ProcessDetails::load(Some(dir.path())).settings().enabled);
}

#[test]
fn store_evicts_by_age_entry_count_and_utf8_bytes() {
    let now = Instant::now();
    let mut store = Store::default();
    let conn = Connection::default();
    for index in 0..=store::MAX_ENTRIES {
        let id = index.to_string();
        store.insert(id, prepare(Epoch(1), &conn, None, Source::Event, 1), now);
    }
    assert!(store.get("0", now).is_none());
    assert!(store.get("1", now).is_some());
    assert!(store.get("1", now + store::MAX_AGE).is_none());

    let conn = Connection {
        process_tree: vec![
            StringInt {
                key: "é".repeat(5000),
                value: 5
            };
            33
        ],
        ..Default::default()
    };
    let entry_bytes = 32 * 4096 * 'é'.len_utf8();
    let kept = store::MAX_BYTES / entry_bytes;
    for index in 0..=kept {
        store.insert(
            index.to_string(),
            prepare(Epoch(1), &conn, None, Source::Event, 1),
            now,
        );
    }
    assert!(store.get("0", now).is_none());
    let latest = store.get(&kept.to_string(), now).unwrap();
    assert!(latest.value.tree_truncated);
    let tree = latest.value.tree.as_ref().unwrap();
    assert_eq!(tree.len(), 32);
    assert_eq!(tree[0].path.chars().count(), 4096);
}

#[test]
fn cache_removal_also_removes_details_for_decided_and_pending_rows() {
    use crate::cache::connections::ConnectionCache;
    use crate::translator::connection::connection_to_row;
    use std::sync::Arc;

    let details = Arc::new(ProcessDetails::load(None));
    details.enable(CONSENT_TEXT_ID, None, 1).unwrap();
    let epoch = details.capture_epoch().unwrap();
    let conn = connection(1000);
    let mut cache = ConnectionCache::new(1).with_process_details(details.clone());

    let mut first = connection_to_row(&conn, 1);
    first.action = Some("allow".into());
    cache.insert_decided(first.clone());
    cache.retain_process_details(
        &first.id,
        Some(prepare(epoch, &conn, None, Source::Event, 1)),
    );
    assert!(matches!(
        details.lookup(&first.id, Some(1000)),
        Lookup::Details(_)
    ));
    let second = connection_to_row(&conn, 2);
    let _verdict = cache.insert_pending(second.clone());
    cache.retain_process_details(
        &second.id,
        Some(prepare(epoch, &conn, None, Source::Prompt, 2)),
    );
    assert!(matches!(
        details.lookup(&first.id, Some(1000)),
        Lookup::NotRetained
    ));
    assert!(matches!(
        details.lookup(&second.id, Some(1000)),
        Lookup::Details(_)
    ));
    assert!(cache.cancel_pending(&second.id));
    assert!(matches!(
        details.lookup(&second.id, Some(1000)),
        Lookup::NotRetained
    ));
}

#[test]
fn root_details_require_a_known_root_peer() {
    let details = ProcessDetails::load(None);
    details.enable(CONSENT_TEXT_ID, None, 1).unwrap();
    let epoch = details.capture_epoch().unwrap();
    details.insert(
        "prompt-1",
        prepare(epoch, &connection(0), None, Source::Prompt, 1),
    );
    let Lookup::Details(root) = details.lookup("prompt-1", Some(0)) else {
        panic!("missing root details");
    };
    let Lookup::Details(unknown) = details.lookup("prompt-1", None) else {
        panic!("missing withheld root details");
    };
    assert!(root.args.is_some());
    assert!(unknown.args.is_none());
}

#[tokio::test]
async fn daemon_intake_keeps_process_fields_private_on_events_and_prompts() {
    use crate::{
        cache::connections::ConnectionCache, filter_pause::FilterPause, grpc_server::UiService,
        notice::NoticeBus, tray_state::TrayStatePublisher, ws_messages::ServerMessage,
    };
    use snitchwatch_proto::protocol::{ui_server::Ui, Event, PingRequest, Rule, Statistics};
    use std::sync::Arc;
    use tokio::sync::{broadcast, Mutex};
    use tonic::Request;

    let details = Arc::new(ProcessDetails::load(None));
    let cache = Arc::new(Mutex::new(
        ConnectionCache::new(8).with_process_details(details.clone()),
    ));
    let (tx, mut rx) = broadcast::channel(16);
    let service = UiService::new(
        cache.clone(),
        tx,
        Arc::new(TrayStatePublisher::new()),
        Arc::new(NoticeBus::new()),
        Arc::new(FilterPause::new()),
    )
    .with_process_details(details.clone());
    let raw = connection(1000);
    let ping = || {
        Request::new(PingRequest {
            id: 1,
            stats: Some(Statistics {
                events: vec![Event {
                    unixnano: 2_000_000,
                    connection: Some(raw.clone()),
                    rule: Some(Rule {
                        action: "allow".into(),
                        name: "test".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                }],
                ..Default::default()
            }),
        })
    };
    service.ping(ping()).await.unwrap();
    let first = cache.lock().await.rows()[0].id.clone();
    assert!(matches!(details.lookup(&first, Some(1000)), Lookup::Off));
    details.enable(CONSENT_TEXT_ID, Some(1000), 1).unwrap();
    service.ping(ping()).await.unwrap();
    let second = cache.lock().await.rows()[1].id.clone();
    assert!(matches!(
        details.lookup(&first, Some(1000)),
        Lookup::NotRetained
    ));
    let Lookup::Details(event) = details.lookup(&second, Some(1000)) else {
        panic!("event details were not captured");
    };
    assert!(matches!(event.source, Source::Event));
    assert_eq!(event.cwd.as_deref(), Some("/home/[user]/work"));
    assert_eq!(event.observed_ms, 2);
    assert!(matches!(event.tree_order, TreeOrder::SelfFirst));

    let _gui = service.client_presence().authenticated_session();
    let task = tokio::spawn(async move { service.ask_rule(Request::new(raw)).await });
    let prompt_id = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let message = rx.recv().await.unwrap();
            let wire = serde_json::to_string(&message).unwrap();
            assert!(!wire.contains("ArgCanary"));
            assert!(!wire.contains("/home/owner"));
            if let ServerMessage::InsertConnectionRows { rows } = message {
                if let Some(row) = rows.iter().find(|row| row.id.starts_with("ask-")) {
                    break row.id.clone();
                }
            }
        }
    })
    .await
    .unwrap();
    let Lookup::Details(prompt) = details.lookup(&prompt_id, Some(1000)) else {
        panic!("prompt details were not captured");
    };
    assert!(matches!(prompt.source, Source::Prompt));
    assert_eq!(prompt.args.unwrap(), ["curl", "--token=[redacted]"]);
    cache.lock().await.cancel_pending(&prompt_id);
    task.await.unwrap().unwrap_err();
}

#[tokio::test(start_paused = true)]
async fn idle_store_wakes_on_first_insert_and_passively_expires_each_entry() {
    use std::{sync::Arc, time::Duration};

    let details = Arc::new(ProcessDetails::load(None));
    details.enable(CONSENT_TEXT_ID, Some(1000), 1).unwrap();
    let expire = tokio::spawn({
        let details = details.clone();
        async move { details.expire_entries().await }
    });
    // Let the worker observe that there is no deadline and wait for an insert.
    tokio::task::yield_now().await;

    let conn = connection(1000);
    let epoch = details.capture_epoch().unwrap();
    let first = Instant::now() + store::MAX_AGE;
    details.insert("event-1", prepare(epoch, &conn, None, Source::Event, 1));
    tokio::task::yield_now().await;

    let gap = Duration::from_secs(30);
    tokio::time::advance(gap).await;
    let second = Instant::now() + store::MAX_AGE;
    details.insert("event-2", prepare(epoch, &conn, None, Source::Event, 2));
    tokio::task::yield_now().await;

    // Lookups expire entries themselves, so examine the passive worker's
    // deadline directly. The newer insert must not postpone the first.
    let deadline = || lock(&details.state).store.next_expiration();
    tokio::time::advance(store::MAX_AGE - gap - Duration::from_secs(1)).await;
    assert_eq!(deadline(), Some(first));
    tokio::time::advance(Duration::from_secs(2)).await;
    tokio::task::yield_now().await;
    assert_eq!(deadline(), Some(second));
    tokio::time::advance(gap).await;
    tokio::task::yield_now().await;
    assert_eq!(deadline(), None);
    expire.abort();
}
