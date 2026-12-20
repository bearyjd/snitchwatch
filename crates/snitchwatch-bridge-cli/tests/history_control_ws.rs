use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use snitchwatch_bridge::history::{Consent, Mode, enable, locate};
use snitchwatch_bridge_cli::{BridgeConfig, RunOptions, RunningBridge, Storage, run_with_options};
use tokio::{net::UnixStream, time::timeout};
use tokio_tungstenite::{WebSocketStream, client_async, tungstenite::Message};

const WAIT: Duration = Duration::from_secs(5);
type Client = WebSocketStream<UnixStream>;

async fn connect(bridge: &RunningBridge, history: bool) -> Client {
    timeout(WAIT, async {
        let transport = UnixStream::connect(&bridge.ws_socket_path).await.unwrap();
        let (mut client, _) = client_async("ws://localhost/stream", transport)
            .await
            .unwrap();
        client
            .send(Message::Text(bridge.ws_token.as_str().into()))
            .await
            .unwrap();
        let ack = client.next().await.unwrap().unwrap().into_text().unwrap();
        let ack: Value = serde_json::from_str(&ack).unwrap();
        assert_eq!(ack["action"], "authenticated");
        let caps = ack["capabilities"].as_array().unwrap();
        assert_eq!(
            caps.iter().any(|value| value == "historyControlV1"),
            history
        );
        assert_eq!(caps.iter().any(|value| value == "historyV1"), history);
        assert_eq!(
            caps.iter().any(|value| value == "historyScopedDeleteV1"),
            history
        );
        client
    })
    .await
    .expect("WebSocket authentication timed out")
}

async fn request(client: &mut Client, action: &str, id: &str, token: Option<&str>) -> Value {
    let mut request = json!({"action": action, "requestId": id});
    if let Some(token) = token {
        request["token"] = json!(token);
    }
    timeout(WAIT, async {
        client
            .send(Message::Text(request.to_string()))
            .await
            .unwrap();
        while let Some(message) = client.next().await {
            let Message::Text(text) = message.unwrap() else {
                continue;
            };
            let reply: Value = serde_json::from_str(&text).unwrap();
            if reply["action"] == "historyControlResult" {
                assert_eq!(reply["requestId"], id, "unexpected private result: {reply}");
                return reply;
            }
        }
        panic!("connection closed before reply to {id}");
    })
    .await
    .unwrap_or_else(|_| panic!("no history reply to {id}"))
}

async fn preview(client: &mut Client, id: &str) -> String {
    let reply = request(client, "historyPreview", id, None).await;
    assert_eq!(reply["outcome"], "previewed", "{reply}");
    assert_eq!(reply["count"], 0);
    assert_eq!(reply["fromMs"], Value::Null);
    assert_eq!(reply["toMs"], Value::Null);
    assert!(reply["approxBytes"].is_u64());
    assert_eq!(reply["leftover"], false);
    let token = reply["token"].as_str().unwrap();
    assert_eq!(token.len(), 16);
    assert!(
        token
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    );
    token.to_owned()
}

async fn expect(client: &mut Client, action: &str, id: &str, token: Option<&str>, outcome: &str) {
    let reply = request(client, action, id, token).await;
    assert_eq!(reply["outcome"], outcome, "{reply}");
}

async fn close(mut client: Client) {
    timeout(WAIT, async {
        client.close(None).await.unwrap();
        while let Some(Ok(message)) = client.next().await {
            if message.is_close() {
                break;
            }
        }
    })
    .await
    .expect("server did not close the WebSocket");
}

#[tokio::test]
async fn authenticated_connections_only_confirm_their_own_history_previews() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    std::fs::create_dir(&state).unwrap();
    enable(
        &locate(Mode::User, Some(&state)).unwrap(),
        Consent {
            text_id: "history-control-ws-test".into(),
            accepted_ms: 1,
        },
    )
    .unwrap();
    let bridge = run_with_options(
        BridgeConfig::user_unix_for_tests(temp.path()),
        RunOptions {
            storage: Storage::Persistent(state),
            ..RunOptions::in_process()
        },
    )
    .await
    .unwrap();

    // Both clients have the same UID and bridge auth token.
    let mut a = connect(&bridge, true).await;
    let mut b = connect(&bridge, true).await;
    let a_token = preview(&mut a, "a-first").await;
    preview(&mut a, "a-second").await;
    expect(&mut a, "historyPreview", "a-full", None, "busy").await;
    preview(&mut b, "b-first").await;
    preview(&mut b, "b-second").await;
    expect(&mut b, "historyPreview", "b-full", None, "busy").await;
    expect(
        &mut b,
        "historyClear",
        "b-cross",
        Some(&a_token),
        "staleToken",
    )
    .await;
    expect(&mut a, "historyClear", "a-clear", Some(&a_token), "cleared").await;

    let old = preview(&mut a, "a-before-close").await;
    preview(&mut a, "a-fills-cap").await;
    preview(&mut b, "b-remains-live").await;
    preview(&mut b, "b-fills-cap").await;
    close(a).await;

    let mut reconnected = connect(&bridge, true).await;
    expect(
        &mut reconnected,
        "historyDelete",
        "reconnected-old",
        Some(&old),
        "staleToken",
    )
    .await;
    let own = preview(&mut reconnected, "reconnected-preview").await;
    expect(
        &mut reconnected,
        "historyDelete",
        "reconnected-delete",
        Some(&own),
        "deleted",
    )
    .await;
    expect(
        &mut b,
        "historyClear",
        "b-invalid",
        Some("000000000000000G"),
        "invalidRequest",
    )
    .await;
    bridge.shutdown();
}

#[tokio::test]
async fn ephemeral_bridge_does_not_advertise_history_control() {
    let temp = tempfile::tempdir().unwrap();
    let bridge = run_with_options(
        BridgeConfig::user_unix_for_tests(temp.path()),
        RunOptions::in_process(),
    )
    .await
    .unwrap();
    let mut client = connect(&bridge, false).await;
    expect(
        &mut client,
        "historyPreview",
        "ephemeral",
        None,
        "unavailable",
    )
    .await;
    bridge.shutdown();
}

async fn history(client: &mut Client, value: Value) -> Value {
    let id = value["requestId"].clone();
    timeout(WAIT, async {
        client.send(Message::Text(value.to_string())).await.unwrap();
        while let Some(message) = client.next().await {
            let Message::Text(text) = message.unwrap() else {
                continue;
            };
            let reply: Value = serde_json::from_str(&text).unwrap();
            if reply["action"] == "historyResult" && reply["requestId"] == id {
                return reply;
            }
        }
        panic!("connection closed before history reply to {id}");
    })
    .await
    .unwrap_or_else(|_| panic!("no history reply to {id}"))
}

#[tokio::test]
async fn v1_records_explicit_consent_and_persists_authoritative_settings() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let location = locate(Mode::User, Some(&state)).unwrap();
    let start = || {
        run_with_options(
            BridgeConfig::user_unix_for_tests(temp.path()),
            RunOptions {
                storage: Storage::Persistent(state.clone()),
                ..RunOptions::in_process()
            },
        )
    };
    let bridge = start().await.unwrap();
    let stream = UnixStream::connect(&bridge.ws_socket_path).await.unwrap();
    let (mut unauthorized, _) = client_async("ws://localhost/stream", stream).await.unwrap();
    unauthorized.send(Message::Text(json!({
        "action": "historyEnable", "requestId": "unauthorized", "consentTextId": "connection-history-v1",
    }).to_string())).await.unwrap();
    let frame = timeout(WAIT, unauthorized.next()).await.unwrap();
    assert!(frame.is_none() || frame.unwrap().unwrap().is_close());
    assert!(!location.dir().exists());

    let mut client = connect(&bridge, true).await;
    let state_before = history(
        &mut client,
        json!({"action": "historyStatus", "requestId": "before"}),
    )
    .await;
    assert_eq!(state_before["outcome"], "status");
    assert_eq!(state_before["status"]["enabled"], false);
    assert_eq!(state_before["status"]["health"], "off");
    assert_eq!(state_before["status"]["consent"], Value::Null);
    assert_eq!(
        state_before["status"]["databasePath"],
        location.db_path().display().to_string()
    );
    let off = history(
        &mut client,
        json!({"action": "historyQuery", "requestId": "off"}),
    )
    .await;
    assert_eq!(off["outcome"], "off");
    assert!(!location.dir().exists());

    for request in [
        json!({"action": "historyEnable", "requestId": "invalid", "consentTextId": "previous-copy"}),
        json!({"action": "historyRetention", "requestId": "invalid", "retentionDays": 8, "budgetMib": 64}),
        json!({"action": "historyQuery", "requestId": "invalid", "limit": 0}),
        json!({"action": "historyQuery", "requestId": "invalid", "cursor": {"generation": 9, "tsMs": 4, "id": 1}}),
        json!({"action": "historyQuery", "requestId": "invalid", "cursor": {"generation": "0123456789abcdef", "tsMs": 4, "id": 1, "unknown": 1}}),
    ] {
        assert_eq!(
            history(&mut client, request).await["outcome"],
            "invalidRequest"
        );
    }
    assert!(!location.dir().exists());

    let enabled = history(&mut client, json!({
        "action": "historyEnable", "requestId": "enable", "consentTextId": "connection-history-v1",
    })).await;
    assert_eq!(enabled["outcome"], "updated", "{enabled}");
    assert_eq!(enabled["status"]["health"], "ready");
    assert_eq!(enabled["status"]["recording"], true);
    assert_eq!(
        enabled["status"]["consent"]["textId"],
        "connection-history-v1"
    );
    assert!(enabled["status"]["consent"]["acceptedMs"].as_i64().unwrap() > 0);

    let enlarged = history(&mut client, json!({
        "action": "historyRetention", "requestId": "retention", "retentionDays": 90, "budgetMib": 256,
    })).await;
    assert_eq!(enlarged["outcome"], "updated", "{enlarged}");
    assert_eq!(enlarged["status"]["retentionDays"], 90);
    assert_ne!(
        enlarged["status"]["generation"],
        enabled["status"]["generation"]
    );
    let disabled = history(
        &mut client,
        json!({"action": "historyDisable", "requestId": "disable"}),
    )
    .await;
    assert_eq!(disabled["outcome"], "updated", "{disabled}");
    assert_eq!(disabled["status"]["enabled"], false);
    assert_eq!(disabled["status"]["recording"], false);
    assert!(location.db_path().is_file());

    let prior_consent = disabled["status"]["consent"].clone();
    close(client).await;
    bridge.shutdown();
    // shutdown signals the transports and returns before the control worker
    // releases its writer lock. A process restart would wait for that exit.
    timeout(WAIT, async {
        loop {
            let gate = snitchwatch_bridge::history::control::ControlGate::start(
                Mode::User,
                Some(&state),
                Default::default(),
            );
            if gate.open_preview_session().handle().preview().is_ok() {
                break;
            }
            drop(gate);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("old bridge did not release history writer lock");
    let restarted = start().await.unwrap();
    let mut client = connect(&restarted, true).await;
    let state_after = history(
        &mut client,
        json!({"action": "historyStatus", "requestId": "after"}),
    )
    .await;
    assert_eq!(state_after["status"]["retentionDays"], 90);
    assert_eq!(state_after["status"]["budgetMib"], 256);
    assert_eq!(state_after["status"]["consent"], prior_consent);
    assert_eq!(state_after["status"]["enabled"], false);
    assert_eq!(state_after["status"]["health"], "off", "{state_after}");
    restarted.shutdown();
}

async fn control(client: &mut Client, message: Value) -> Value {
    let id = message["requestId"].clone();
    timeout(WAIT, async {
        client
            .send(Message::Text(message.to_string()))
            .await
            .unwrap();
        while let Some(frame) = client.next().await {
            let Message::Text(text) = frame.unwrap() else {
                continue;
            };
            let reply: Value = serde_json::from_str(&text).unwrap();
            if reply["action"] == "historyControlResult" && reply["requestId"] == id {
                return reply;
            }
        }
        panic!("connection closed before reply to {id}");
    })
    .await
    .unwrap_or_else(|_| panic!("no history reply to {id}"))
}

#[tokio::test]
async fn scoped_removal_runs_end_to_end_over_the_authenticated_socket() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let location = locate(Mode::User, Some(&state)).unwrap();
    enable(
        &location,
        Consent {
            text_id: "history-control-ws-test".into(),
            accepted_ms: 1,
        },
    )
    .unwrap();
    let bridge = run_with_options(
        BridgeConfig::user_unix_for_tests(temp.path()),
        RunOptions {
            storage: Storage::Persistent(state),
            ..RunOptions::in_process()
        },
    )
    .await
    .unwrap();
    let mut client = connect(&bridge, true).await;
    // The store exists once the bridge records; rows are put in beside it.
    let db = rusqlite::Connection::open(location.db_path()).unwrap();
    // The bridge's writer may hold the lock for a moment.
    db.busy_timeout(Duration::from_secs(10)).unwrap();
    for ts in [100, 200, 300] {
        db.execute(
            "INSERT INTO events (ts_ms, dst_host, action, answered_by) \
             VALUES (?1, 'scoped.example', 'allow', 'rule')",
            [ts],
        )
        .unwrap();
    }
    drop(db);

    for bad in [
        json!({"action": "historyRangePreview", "requestId": "inverted", "fromMs": 5, "toMs": 5}),
        json!({"action": "historyRangePreview", "requestId": "text", "fromMs": "1", "toMs": 9}),
        json!({"action": "historyRangePreview", "requestId": "extra", "fromMs": 1, "toMs": 9, "x": 1}),
        json!({"action": "historyRangeDelete", "requestId": "no-token"}),
        json!({"action": "historyRetentionPreview", "requestId": "no-days"}),
    ] {
        assert_eq!(control(&mut client, bad).await["outcome"], "invalidRequest");
    }
    let whole_store = control(
        &mut client,
        json!({"action": "historyRangePreview", "requestId": "whole", "fromMs": 100, "toMs": 301}),
    )
    .await;
    assert_eq!(whole_store["outcome"], "unavailable", "{whole_store}");
    assert!(whole_store.get("token").is_none(), "{whole_store}");

    let range = control(
        &mut client,
        json!({"action": "historyRangePreview", "requestId": "p1", "fromMs": 150, "toMs": 350}),
    )
    .await;
    assert_eq!(range["outcome"], "previewed", "{range}");
    assert_eq!(
        (range["count"].as_u64(), range["fromMs"].as_i64()),
        (Some(2), Some(200))
    );
    // A range token is spent by its own confirm only: each round previews a
    // fresh one, so that a refusal can only be the kind check.
    for (round, action) in ["historyClear", "historyDelete", "historyRetentionReduce"]
        .into_iter()
        .enumerate()
    {
        let fresh = if round == 0 {
            range.clone()
        } else {
            control(
                &mut client,
                json!({"action": "historyRangePreview", "requestId": "fresh", "fromMs": 150, "toMs": 350}),
            )
            .await
        };
        assert_eq!(fresh["outcome"], "previewed", "{fresh}");
        let token = fresh["token"].as_str().unwrap().to_owned();
        let wrong = control(
            &mut client,
            json!({"action": action, "requestId": "wrong", "token": token}),
        )
        .await;
        assert_eq!(wrong["outcome"], "staleToken", "{action}: {wrong}");
        let again = control(
            &mut client,
            json!({"action": "historyRangePreview", "requestId": "again", "fromMs": 150, "toMs": 350}),
        )
        .await;
        assert_eq!(again["outcome"], "previewed", "{again}");
        let token = again["token"].as_str().unwrap().to_owned();
        let removed = control(
            &mut client,
            json!({"action": "historyRangeDelete", "requestId": "go", "token": token}),
        )
        .await;
        assert_eq!(removed["outcome"], "removed", "{removed}");
        assert_eq!(removed["events"], 2);
        // Put the rows back for the next round.
        let db = rusqlite::Connection::open(location.db_path()).unwrap();
        db.busy_timeout(Duration::from_secs(10)).unwrap();
        for ts in [200, 300] {
            db.execute(
                "INSERT INTO events (ts_ms, dst_host, action, answered_by) \
                 VALUES (?1, 'scoped.example', 'allow', 'rule')",
                [ts],
            )
            .unwrap();
        }
    }

    let not_a_reduction = control(
        &mut client,
        json!({"action": "historyRetentionPreview", "requestId": "up", "retentionDays": 90}),
    )
    .await;
    assert_eq!(
        not_a_reduction["outcome"], "unavailable",
        "{not_a_reduction}"
    );
    // Every stored event is older than 7 days: that is a clear, not a reduction.
    let empties = control(
        &mut client,
        json!({"action": "historyRetentionPreview", "requestId": "r0", "retentionDays": 7}),
    )
    .await;
    assert_eq!(empties["outcome"], "unavailable", "{empties}");
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let db = rusqlite::Connection::open(location.db_path()).unwrap();
    db.busy_timeout(Duration::from_secs(10)).unwrap();
    db.execute(
        "INSERT INTO events (ts_ms, dst_host, action, answered_by) \
             VALUES (?1, 'recent.example', 'allow', 'rule')",
        [now_ms],
    )
    .unwrap();
    let preview = control(
        &mut client,
        json!({"action": "historyRetentionPreview", "requestId": "r1", "retentionDays": 7}),
    )
    .await;
    assert_eq!(preview["outcome"], "previewed", "{preview}");
    assert_eq!(preview["count"], 3, "all three rows are decades old");
    let token = preview["token"].as_str().unwrap().to_owned();
    let reduced = control(
        &mut client,
        json!({"action": "historyRetentionReduce", "requestId": "r2", "token": token}),
    )
    .await;
    assert_eq!(reduced["outcome"], "removed", "{reduced}");
    assert_eq!(reduced["events"], 3);
    let status = history(
        &mut client,
        json!({"action": "historyStatus", "requestId": "s"}),
    )
    .await;
    assert_eq!(status["status"]["retentionDays"], 7);
    bridge.shutdown();
}
