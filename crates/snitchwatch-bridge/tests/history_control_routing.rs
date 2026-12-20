//! Real Unix WebSocket routing while history control is waiting on a reader.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use snitchwatch_bridge::auth::Token;
use snitchwatch_bridge::blocklists::store::BlocklistStore;
use snitchwatch_bridge::blocklists::BlocklistsManager;
use snitchwatch_bridge::history::control::{ControlGate, Limits};
use snitchwatch_bridge::history::{enable, locate, Consent, Mode};
use snitchwatch_bridge::profiles::store::ProfileStore;
use snitchwatch_bridge::profiles::ProfilesManager;
use snitchwatch_bridge::ws_messages::ClientMessage;
use snitchwatch_bridge::ws_server::{WsHandles, WsServer};
use snitchwatch_proto::protocol::{Connection, Event, Rule};
use tokio::net::UnixStream;
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::{tungstenite::Message, WebSocketStream};

const DEADLINE: Duration = Duration::from_secs(3);

async fn send(socket: &mut WebSocketStream<UnixStream>, json: Value) {
    socket.send(Message::Text(json.to_string())).await.unwrap();
}

async fn reply(socket: &mut WebSocketStream<UnixStream>, id: &str) -> Value {
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Message::Text(text) = socket.next().await.unwrap().unwrap() {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["action"] == "historyControlResult" && value["requestId"] == id {
                    return value;
                }
            }
        }
    })
    .await
    .expect("the socket should answer a history request")
}

#[tokio::test]
async fn a_held_history_reader_does_not_block_verdicts_or_queue_full_replies() {
    let state = tempfile::Builder::new()
        .prefix("history-routing-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .unwrap();
    let state_path = state.path().canonicalize().unwrap();
    let location = locate(Mode::User, Some(&state_path)).unwrap();
    enable(
        &location,
        Consent {
            text_id: "routing-test".into(),
            accepted_ms: 1,
        },
    )
    .unwrap();
    let gate = ControlGate::start(
        Mode::User,
        Some(&state_path),
        Limits {
            quiesce: Duration::from_secs(30),
            ..Limits::default()
        },
    );

    let sockets = tempfile::tempdir().unwrap();
    let path = sockets.path().join("bridge.sock");
    let token = Token::generate();
    let (inbound, mut messages) = mpsc::channel(8);
    let (broadcast, _) = broadcast::channel(8);
    let handles = WsHandles {
        broadcast,
        presence: Default::default(),
        inbound,
        blocklists: Arc::new(BlocklistsManager::new(Arc::new(
            BlocklistStore::open_in_memory().unwrap(),
        ))),
        profiles: Arc::new(ProfilesManager::new(Arc::new(
            ProfileStore::open_in_memory().unwrap(),
        ))),
        daemon_version: Default::default(),
    };
    let server = WsServer::new(path.clone(), token.clone(), handles)
        .with_history_control(Some(gate.clone()));
    let listener = server.bind().await.unwrap();
    let task = tokio::spawn(server.serve(listener));
    let transport = UnixStream::connect(path).await.unwrap();
    let (mut socket, _) = tokio_tungstenite::client_async("ws://localhost/stream", transport)
        .await
        .unwrap();
    socket
        .send(Message::Text(token.as_str().into()))
        .await
        .unwrap();

    send(
        &mut socket,
        json!({"action":"historyPreview","requestId":"preview"}),
    )
    .await;
    let preview = reply(&mut socket, "preview").await;
    assert_eq!(preview["outcome"], "previewed");

    let reader = gate.readers().try_acquire().unwrap();
    let cancellation = reader.cancel_token();
    send(
        &mut socket,
        json!({
            "action":"historyClear","requestId":"clear","token":preview["token"],
        }),
    )
    .await;
    tokio::time::timeout(DEADLINE, async {
        while !cancellation.is_cancelled() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("clear blocked waiting for the reader");

    for number in 0..9 {
        send(
            &mut socket,
            json!({"action":"historyPreview","requestId":format!("queued-{number}")}),
        )
        .await;
    }
    send(
        &mut socket,
        json!({
            "action":"setVerdict","rowId":"fixture-row","verdict":"allow","scope":"any_host",
        }),
    )
    .await;
    let message = tokio::time::timeout(DEADLINE, messages.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(message.message, ClientMessage::SetVerdict { row_id, .. } if row_id == "fixture-row"));
    assert_eq!(reply(&mut socket, "queued-8").await["outcome"], "busy");

    drop(reader);
    assert_eq!(reply(&mut socket, "clear").await["outcome"], "cleared");
    socket.close(None).await.unwrap();
    task.abort();
}

// ---- H03-2: filtered `historyQuery` over a real bridge -----------------------

type Socket = WebSocketStream<UnixStream>;

/// A real bridge on a Unix socket in its own temp dir (never the user's
/// runtime dir), history enabled when `history` is true.
struct Bridge {
    socket: Socket,
    gate: Option<ControlGate>,
    ack: Value,
    _state: tempfile::TempDir,
    _sockets: tempfile::TempDir,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn bridge(history: bool) -> Bridge {
    let state = tempfile::Builder::new()
        .prefix("history-filter-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .unwrap();
    let state_path = state.path().canonicalize().unwrap();
    let gate = history.then(|| {
        let location = locate(Mode::User, Some(&state_path)).unwrap();
        enable(
            &location,
            Consent {
                text_id: "filter-test".into(),
                accepted_ms: 1,
            },
        )
        .unwrap();
        ControlGate::start(Mode::User, Some(&state_path), Limits::default())
    });
    let sockets = tempfile::tempdir().unwrap();
    let path = sockets.path().join("bridge.sock");
    let token = Token::generate();
    let (inbound, _messages) = mpsc::channel(8);
    let (broadcast, _) = broadcast::channel(8);
    let handles = WsHandles {
        broadcast,
        presence: Default::default(),
        inbound,
        blocklists: Arc::new(BlocklistsManager::new(Arc::new(
            BlocklistStore::open_in_memory().unwrap(),
        ))),
        profiles: Arc::new(ProfilesManager::new(Arc::new(
            ProfileStore::open_in_memory().unwrap(),
        ))),
        daemon_version: Default::default(),
    };
    let server =
        WsServer::new(path.clone(), token.clone(), handles).with_history_control(gate.clone());
    let listener = server.bind().await.unwrap();
    let task = tokio::spawn(async move {
        let _ = server.serve(listener).await;
    });
    let transport = UnixStream::connect(path).await.unwrap();
    let (mut socket, _) = tokio_tungstenite::client_async("ws://localhost/stream", transport)
        .await
        .unwrap();
    socket
        .send(Message::Text(token.as_str().into()))
        .await
        .unwrap();
    let ack = tokio::time::timeout(DEADLINE, async {
        loop {
            if let Message::Text(text) = socket.next().await.unwrap().unwrap() {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["action"] == "authenticated" {
                    return value;
                }
            }
        }
    })
    .await
    .expect("the bridge acknowledges the token");
    Bridge {
        socket,
        gate,
        ack,
        _state: state,
        _sockets: sockets,
        task,
    }
}

fn capabilities(ack: &Value) -> Vec<String> {
    ack["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn the_filter_capability_is_advertised_exactly_with_history() {
    let with = bridge(true).await;
    let caps = capabilities(&with.ack);
    assert!(caps.contains(&"historyV1".to_owned()), "{caps:?}");
    assert!(caps.contains(&"historyFilterV1".to_owned()), "{caps:?}");
    let without = bridge(false).await;
    let caps = capabilities(&without.ack);
    assert!(!caps.contains(&"historyV1".to_owned()), "{caps:?}");
    assert!(!caps.contains(&"historyFilterV1".to_owned()), "{caps:?}");
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .try_into()
        .unwrap()
}

/// Six events, newest first: firefox, curl, firefox, curl, firefox, curl, one
/// minute apart, ending a minute ago.
fn event(i: i64, now: i64) -> Event {
    let firefox = i % 2 == 0;
    Event {
        time: String::new(),
        connection: Some(Connection {
            protocol: "tcp".into(),
            src_ip: "192.168.1.10".into(),
            src_port: 51544,
            dst_ip: "140.82.121.4".into(),
            dst_host: if firefox { "example.org" } else { "other.net" }.into(),
            dst_port: 443,
            user_id: 1000,
            process_id: 4242,
            process_path: if firefox {
                "/usr/bin/firefox"
            } else {
                "/usr/bin/curl"
            }
            .into(),
            ..Connection::default()
        }),
        rule: Some(Rule {
            name: "allow-web".into(),
            action: "allow".into(),
            duration: "always".into(),
            enabled: true,
            ..Rule::default()
        }),
        unixnano: (now - 60_000 * (i + 1)) * 1_000_000,
    }
}

/// A bridge with six recorded events. Waits on the capture's own count, not
/// on time.
async fn bridge_with_events(now: i64) -> Bridge {
    let b = bridge(true).await;
    let capture = b.gate.as_ref().unwrap().slot().get().expect("recording");
    let events: Vec<Event> = (0..6).map(|i| event(i, now)).collect();
    let refs: Vec<&Event> = events.iter().collect();
    capture.observe(&refs);
    tokio::time::timeout(DEADLINE, async {
        while capture.stats().written < 6 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the writer commits the events");
    b
}

async fn history_reply(socket: &mut Socket, id: &str) -> Value {
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Message::Text(text) = socket.next().await.unwrap().unwrap() {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["action"] == "historyResult" && value["requestId"] == id {
                    return value;
                }
            }
        }
    })
    .await
    .expect("the socket should answer a history request")
}

async fn ask(socket: &mut Socket, id: &str, fields: Value) -> Value {
    let mut request = json!({"action": "historyQuery", "requestId": id});
    request
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    send(socket, request).await;
    history_reply(socket, id).await
}

fn paths(reply: &Value) -> Vec<String> {
    reply["page"]["events"]
        .as_array()
        .unwrap_or_else(|| panic!("a page was expected: {reply}"))
        .iter()
        .map(|e| e["process_path"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_filtered_query_pages_with_a_digest_cursor_and_echoes_its_filter() {
    let now = now_ms();
    let mut b = bridge_with_events(now).await;
    let s = &mut b.socket;

    // The unfiltered page keeps today's shape: no digest, no scan fields.
    let all = ask(s, "all", json!({"cursor": null, "limit": 2})).await;
    assert_eq!(all["outcome"], "page", "{all}");
    let next = all["page"]["next_cursor"].as_object().unwrap();
    let mut keys: Vec<_> = next.keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["generation", "id", "tsMs"]);
    for field in ["filter", "range", "examined", "matched", "gapsScope"] {
        assert!(
            all["page"].get(field).is_none(),
            "{field} on an unfiltered page"
        );
    }

    let filter = json!({"apps": ["FIREFOX"]});
    let first = ask(s, "f1", json!({"limit": 2, "filter": filter})).await;
    assert_eq!(first["outcome"], "page", "{first}");
    assert_eq!(paths(&first), ["/usr/bin/firefox", "/usr/bin/firefox"]);
    assert_eq!(first["page"]["filter"], filter);
    assert_eq!(first["page"]["gapsScope"], "window");
    assert_eq!(first["page"]["end"], "More");
    let cursor = first["page"]["next_cursor"].clone();
    let digest = cursor["filterDigest"].as_str().expect("a bound cursor");
    assert_eq!(digest.len(), 16);

    let second = ask(
        s,
        "f2",
        json!({"limit": 2, "cursor": cursor, "filter": filter}),
    )
    .await;
    assert_eq!(second["outcome"], "page", "{second}");
    assert_eq!(paths(&second), ["/usr/bin/firefox"]);
    assert_ne!(second["page"]["end"], "More");
}

#[tokio::test]
async fn a_filter_that_matches_nothing_is_an_empty_page_not_an_error() {
    let now = now_ms();
    let mut b = bridge_with_events(now).await;
    let none = ask(
        &mut b.socket,
        "none",
        json!({"filter": {"apps": ["no-such-app"]}}),
    )
    .await;
    assert_eq!(none["outcome"], "page", "{none}");
    assert!(paths(&none).is_empty());
    assert_eq!(none["page"]["matched"], 0);
    assert_eq!(none["page"]["filter"], json!({"apps": ["no-such-app"]}));
}

#[tokio::test]
async fn a_ranged_query_ends_at_the_range_start() {
    let now = now_ms();
    let mut b = bridge_with_events(now).await;
    let range = json!({"fromMs": now - 600_000, "toMs": now + 3_600_000});
    let reply = ask(
        &mut b.socket,
        "range",
        json!({"filter": {"apps": ["curl"]}, "range": range}),
    )
    .await;
    assert_eq!(reply["outcome"], "page", "{reply}");
    assert_eq!(paths(&reply).len(), 3);
    assert_eq!(reply["page"]["end"], "RangeStart");
    assert_eq!(reply["page"]["range"], range);
}

#[tokio::test]
async fn a_cursor_that_does_not_belong_to_the_request_is_invalid() {
    let now = now_ms();
    let mut b = bridge_with_events(now).await;
    let s = &mut b.socket;
    let plain = ask(s, "plain", json!({"limit": 1})).await["page"]["next_cursor"].clone();
    let bound = ask(
        s,
        "bound",
        json!({"limit": 1, "filter": {"apps": ["firefox"]}}),
    )
    .await["page"]["next_cursor"]
        .clone();
    assert!(bound["filterDigest"].is_string());

    // A cursor from filter A replayed under filter B.
    let replay = ask(
        s,
        "replay",
        json!({"cursor": bound, "filter": {"apps": ["curl"]}}),
    )
    .await;
    assert_eq!(replay["outcome"], "invalidRequest", "{replay}");
    // A filtered request with a cursor that has no digest.
    let bare = ask(
        s,
        "bare",
        json!({"cursor": plain, "filter": {"apps": ["firefox"]}}),
    )
    .await;
    assert_eq!(bare["outcome"], "invalidRequest", "{bare}");
    // An unfiltered request with a digest cursor, and the same with no filter
    // key at all.
    let digest = ask(s, "digest", json!({"cursor": bound})).await;
    assert_eq!(digest["outcome"], "invalidRequest", "{digest}");
    let empty = ask(s, "empty", json!({"cursor": bound, "filter": {}})).await;
    assert_eq!(empty["outcome"], "invalidRequest", "{empty}");
    // A digest from a different range.
    let moved = ask(
        s,
        "moved",
        json!({"cursor": bound, "filter": {"apps": ["firefox"]},
               "range": {"fromMs": now - 600_000, "toMs": now}}),
    )
    .await;
    assert_eq!(moved["outcome"], "invalidRequest", "{moved}");
    // The honest follow-up still works after all of that.
    let honest = ask(
        s,
        "honest",
        json!({"cursor": bound, "filter": {"apps": ["firefox"]}}),
    )
    .await;
    assert_eq!(honest["outcome"], "page", "{honest}");
}

#[tokio::test]
async fn a_cursor_outside_the_range_is_invalid_even_with_the_right_digest() {
    use snitchwatch_bridge::history::reader_scope::{Filter, Range, ReadScope};
    let now = now_ms();
    let mut b = bridge_with_events(now).await;
    let cursor_ts = ask(&mut b.socket, "c", json!({"limit": 1})).await["page"]["next_cursor"]
        ["tsMs"]
        .as_i64()
        .unwrap();
    // A range that ends before the cursor, with the digest its own scope has,
    // as a client that forges one would send.
    let range = Range {
        from_ms: cursor_ts - 600_000,
        to_ms: cursor_ts,
    };
    let filter = Filter {
        apps: Some(vec!["firefox".into()]),
        ..Filter::default()
    };
    let digest = ReadScope::new(filter, Some(range), None, now)
        .unwrap()
        .digest()
        .unwrap();
    let mut cursor =
        ask(&mut b.socket, "g", json!({"limit": 1})).await["page"]["next_cursor"].clone();
    cursor["filterDigest"] = json!(digest);
    let reply = ask(
        &mut b.socket,
        "outside",
        json!({"cursor": cursor, "filter": {"apps": ["firefox"]},
               "range": {"fromMs": range.from_ms, "toMs": range.to_ms}}),
    )
    .await;
    assert_eq!(reply["outcome"], "invalidRequest", "{reply}");
}

#[tokio::test]
async fn the_range_end_may_not_pass_the_clock_by_more_than_a_day() {
    let now = now_ms();
    let mut b = bridge_with_events(now).await;
    let s = &mut b.socket;
    let far = ask(
        s,
        "far",
        json!({"range": {"fromMs": 0, "toMs": now + 2 * 86_400_000}}),
    )
    .await;
    assert_eq!(far["outcome"], "invalidRequest", "{far}");
    let near = ask(
        s,
        "near",
        json!({"range": {"fromMs": 0, "toMs": now + 3_600_000}}),
    )
    .await;
    assert_eq!(near["outcome"], "page", "{near}");
}

#[tokio::test]
async fn a_wire_bound_violation_and_an_evidence_digest_answer_invalid_request() {
    let now = now_ms();
    let mut b = bridge_with_events(now).await;
    let s = &mut b.socket;
    let many: Vec<String> = (0..5).map(|i| format!("a{i}")).collect();
    let bad = ask(s, "bad", json!({"filter": {"apps": many}})).await;
    assert_eq!(bad["outcome"], "invalidRequest", "{bad}");
    let unknown = ask(s, "unknown", json!({"filter": {"country": ["DE"]}})).await;
    assert_eq!(unknown["outcome"], "invalidRequest", "{unknown}");

    let mut event = ask(s, "row", json!({"limit": 1})).await["page"]["events"][0].clone();
    assert!(event.is_object(), "{event}");
    let key = json!({
        "generation": ask(s, "gen", json!({"limit": 1})).await["page"]["generation"],
        "tsMs": event["ts_ms"],
        "id": event["id"],
    });
    event = key.clone();
    event["filterDigest"] = json!("0123456789abcdef");
    send(
        s,
        json!({"action": "historyEvidence", "requestId": "ev1", "event": event}),
    )
    .await;
    assert_eq!(history_reply(s, "ev1").await["outcome"], "invalidRequest");
    send(
        s,
        json!({"action": "historyEvidence", "requestId": "ev2", "event": key}),
    )
    .await;
    assert_ne!(history_reply(s, "ev2").await["outcome"], "invalidRequest");
}
