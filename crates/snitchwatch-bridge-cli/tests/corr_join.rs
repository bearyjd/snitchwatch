//! O04-1: one action can be followed from the client's request id to the
//! notification id the daemon received, in the bridge's log, by explicit
//! fields (never span nesting). The real orchestrator with an isolated
//! runtime directory and the loader-backed mock daemon.
//!
//! The log is captured by one process-wide JSON subscriber; every test picks
//! its own request ids and reads only the lines that name them or its `conn`.

mod count_hint_support;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use count_hint_support::{WAIT, start_system};
use futures_util::{SinkExt, StreamExt};
use mock_opensnitchd::MockOpensnitchd;
use mock_opensnitchd::loader::{LoaderModel, spawn_loader_responder};
use serde_json::{Value, json};
use snitchwatch_bridge_cli::RunningBridge;
use snitchwatch_proto::protocol::{ClientConfig, Notification, Operator, Rule};
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::{WebSocketStream, client_async, tungstenite::Message};

type Client = WebSocketStream<UnixStream>;

const CANARY_HOST: &str = "canary.example.invalid";
const CANARY_PATH: &str = "/opt/canarydir/canarytool";
const CANARY_RULE: &str = "canary-rule-name";

#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn buffer() -> &'static Buffer {
    static BUFFER: OnceLock<Buffer> = OnceLock::new();
    BUFFER.get_or_init(|| {
        let buffer = Buffer::default();
        let writer = buffer.clone();
        let subscriber = tracing_subscriber::fmt()
            .json()
            // Explicit fields only: no span fields in the line.
            .with_current_span(false)
            .with_span_list(false)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::set_global_default(subscriber).expect("one subscriber per binary");
        buffer
    })
}

fn raw_log() -> String {
    String::from_utf8(buffer().0.lock().unwrap().clone()).unwrap()
}

/// Tests that read the log by notification id take this first: another
/// bridge in this process numbers its commands from 1 too.
fn serial() -> &'static tokio::sync::Mutex<()> {
    static SERIAL: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    SERIAL.get_or_init(Default::default)
}

/// The parsed log lines written since byte `mark` of the log.
fn lines_since(mark: usize) -> Vec<Value> {
    raw_log()[mark..]
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn lines_with(message: &str, corr: &str) -> Vec<Value> {
    lines_since(0)
        .into_iter()
        .filter(|line| {
            line["fields"]["message"] == message && line["fields"]["corr"].as_str() == Some(corr)
        })
        .collect()
}

async fn client(bridge: &RunningBridge) -> Client {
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
        assert_eq!(
            serde_json::from_str::<Value>(&ack).unwrap()["action"],
            "authenticated"
        );
        client
    })
    .await
    .expect("WebSocket authentication timed out")
}

/// Send `frame` and wait for the `ruleCommandResult` that answers `id`.
async fn rule_result(client: &mut Client, frame: Value, id: &str) -> Value {
    client.send(Message::Text(frame.to_string())).await.unwrap();
    timeout(WAIT, async {
        while let Some(message) = client.next().await {
            let Message::Text(text) = message.unwrap() else {
                continue;
            };
            let reply: Value = serde_json::from_str(&text).unwrap();
            if reply["action"] == "ruleCommandResult" && reply["requestId"] == id {
                return reply;
            }
        }
        panic!("closed before the result for {id}");
    })
    .await
    .unwrap_or_else(|_| panic!("no result for {id}"))
}

/// The wire frame deleting `name`. (The per-user test bridge refuses adds,
/// and allows toggles and deletes: a delete is the simplest daemon command.)
fn delete_rule(id: Option<&str>, name: &str) -> Value {
    let mut frame = json!({"action": "deleteRule", "ruleId": name});
    if let Some(id) = id {
        frame["requestId"] = json!(id);
    }
    frame
}

/// A rule whose host, path and name are canaries.
fn canary_rule(name: &str) -> Rule {
    Rule {
        name: name.into(),
        enabled: true,
        action: "deny".into(),
        duration: "always".into(),
        operator: Some(Operator {
            r#type: "list".into(),
            operand: "list".into(),
            list: vec![
                Operator {
                    r#type: "simple".into(),
                    operand: "process.path".into(),
                    data: CANARY_PATH.into(),
                    sensitive: true,
                    ..Default::default()
                },
                Operator {
                    r#type: "simple".into(),
                    operand: "dest.host".into(),
                    data: CANARY_HOST.into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// A mock daemon that answers from a loader model and reports what it saw.
async fn daemon(
    bridge: &RunningBridge,
    names: &[&str],
) -> (MockOpensnitchd, mpsc::Receiver<Notification>) {
    let rules: Vec<Rule> = names.iter().map(|name| canary_rule(name)).collect();
    let model = LoaderModel::with_rules(&rules).shared();
    let mut mock = MockOpensnitchd::connect_unix(bridge.grpc_endpoint.unix_path().unwrap())
        .await
        .unwrap();
    mock.subscribe_with_config(ClientConfig {
        name: "mock".into(),
        rules,
        ..Default::default()
    })
    .await
    .unwrap();
    let (replies, inbound) = mock.open_notifications().await.unwrap();
    let seen = spawn_loader_responder(model, replies, inbound);
    let mut ready = bridge.daemon_stream_ready();
    timeout(WAIT, ready.wait_for(|g| *g >= 1))
        .await
        .expect("no HELLO")
        .unwrap();
    (mock, seen)
}

async fn next_command(seen: &mut mpsc::Receiver<Notification>) -> Notification {
    timeout(WAIT, seen.recv())
        .await
        .expect("no command reached the daemon")
        .unwrap()
}

/// Wait on the observable (the log line), never a sleep.
async fn wait_for_lines(message: &str, corr: &str) -> Vec<Value> {
    timeout(WAIT, async {
        loop {
            let found = lines_with(message, corr);
            if !found.is_empty() {
                return found;
            }
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {message:?} line for {corr}; log:\n{}", raw_log()))
}

#[tokio::test]
async fn a_rule_change_is_followed_from_its_request_id_to_the_daemons_notification_id() {
    buffer();
    let _serial = serial().lock().await;
    let (_sockets, _state, bridge) = start_system().await;
    let (_mock, mut seen) = daemon(&bridge, &[CANARY_RULE]).await;
    let mut ws = client(&bridge).await;

    let result = rule_result(
        &mut ws,
        delete_rule(Some("t-abc-1"), CANARY_RULE),
        "t-abc-1",
    )
    .await;
    assert_eq!(result["outcome"]["status"], "ok", "{result}");
    let received = next_command(&mut seen).await;

    let sent = wait_for_lines("daemon command sent", "t-abc-1").await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let fields = &sent[0]["fields"];
    assert_eq!(fields["notif"], received.id, "the id the mock received");
    assert_eq!(fields["kind"], "DELETE_RULE");
    assert!(fields["conn"].as_u64().unwrap() >= 1, "{fields}");

    let replies = wait_for_lines("daemon reply", "t-abc-1").await;
    assert_eq!(replies.len(), 1, "{replies:?}");
    assert_eq!(replies[0]["fields"]["notif"], received.id);
    assert_eq!(replies[0]["fields"]["ok"], true);
    assert_eq!(replies[0]["fields"]["conn"], fields["conn"]);
    assert!(replies[0]["fields"]["elapsed_ms"].is_u64());
}

#[tokio::test]
async fn an_invalid_request_id_gets_an_assigned_corr_and_its_text_is_never_logged() {
    buffer();
    let _serial = serial().lock().await;
    let mark = raw_log().len();
    let (_sockets, _state, bridge) = start_system().await;
    let names: Vec<String> = (0..3).map(|n| format!("{CANARY_RULE}-{n}")).collect();
    let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let (_mock, mut seen) = daemon(&bridge, &name_refs).await;
    let mut ws = client(&bridge).await;

    for (n, bad) in [
        "x".repeat(65),
        "has space CANARYBADID".to_string(),
        "quote\"CANARYBADID".to_string(),
    ]
    .into_iter()
    .enumerate()
    {
        // No usable id, so no result frame is sent back: the command's own
        // effect on the daemon is the observable.
        ws.send(Message::Text(
            delete_rule(Some(&bad), &names[n]).to_string(),
        ))
        .await
        .unwrap();
        let received = next_command(&mut seen).await;
        let sent = timeout(WAIT, async {
            loop {
                let found: Vec<_> = lines_since(mark)
                    .into_iter()
                    .filter(|l| {
                        l["fields"]["message"] == "daemon command sent"
                            && l["fields"]["notif"] == received.id
                    })
                    .collect();
                if let Some(line) = found.into_iter().next() {
                    return line;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("no command line");
        let corr = sent["fields"]["corr"].as_str().unwrap();
        let conn = sent["fields"]["conn"].as_u64().unwrap();
        assert!(conn >= 1);
        assert!(corr.starts_with(&format!("b-{conn}-")), "{corr}");
    }
    let log = raw_log();
    assert!(
        !log.contains("CANARYBADID"),
        "an invalid request id was logged"
    );
    assert!(
        !log.contains(&"x".repeat(65)),
        "an invalid request id was logged"
    );
}

#[tokio::test]
async fn two_connections_get_different_conn_values_for_server_assigned_corrs() {
    buffer();
    let _serial = serial().lock().await;
    let mark = raw_log().len();
    let (_sockets, _state, bridge) = start_system().await;
    let (_mock, mut seen) = daemon(&bridge, &["canary-rule-a", "canary-rule-b"]).await;
    let mut a = client(&bridge).await;
    let mut b = client(&bridge).await;
    let mut conns = Vec::new();
    for (ws, name) in [(&mut a, "canary-rule-a"), (&mut b, "canary-rule-b")] {
        ws.send(Message::Text(delete_rule(None, name).to_string()))
            .await
            .unwrap();
        let received = next_command(&mut seen).await;
        let line = timeout(WAIT, async {
            loop {
                if let Some(line) = lines_since(mark).into_iter().find(|l| {
                    l["fields"]["message"] == "daemon command sent"
                        && l["fields"]["notif"] == received.id
                }) {
                    return line;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("no command line");
        assert!(line["fields"]["corr"].as_str().unwrap().starts_with("b-"));
        conns.push(line["fields"]["conn"].as_u64().unwrap());
    }
    assert_ne!(conns[0], conns[1], "{conns:?}");
}

#[tokio::test]
async fn the_command_lines_carry_no_host_path_or_rule_name() {
    buffer();
    let _serial = serial().lock().await;
    let (_sockets, _state, bridge) = start_system().await;
    let (_mock, mut seen) = daemon(&bridge, &[CANARY_RULE]).await;
    let mut ws = client(&bridge).await;
    let result = rule_result(
        &mut ws,
        delete_rule(Some("t-canary-1"), CANARY_RULE),
        "t-canary-1",
    )
    .await;
    assert_eq!(result["outcome"]["status"], "ok", "{result}");
    next_command(&mut seen).await;
    wait_for_lines("daemon reply", "t-canary-1").await;
    for corr in ["t-canary-1"] {
        for message in ["daemon command sent", "daemon reply"] {
            for line in lines_with(message, corr) {
                let text = line.to_string();
                for canary in [CANARY_HOST, CANARY_PATH, CANARY_RULE, "canarydir"] {
                    assert!(!text.contains(canary), "{canary} in {text}");
                }
            }
        }
    }
}

/// Wait for the "daemon command sent" line of the command the mock received.
async fn command_line(mark: usize, received: &Notification) -> Value {
    timeout(WAIT, async {
        loop {
            if let Some(line) = lines_since(mark).into_iter().find(|l| {
                l["fields"]["message"] == "daemon command sent"
                    && l["fields"]["notif"] == received.id
            }) {
                return line;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("no command line")
}

#[tokio::test]
async fn a_profile_activation_without_a_request_id_gets_a_b_corr_and_its_enforcement_an_i_tag() {
    buffer();
    let _serial = serial().lock().await;
    let mark = raw_log().len();
    let (_sockets, _state, bridge) = start_system().await;
    let (_mock, mut seen) = daemon(&bridge, &[]).await;
    let mut ws = client(&bridge).await;

    let profile = json!({"action": "createProfile", "id": "home", "name": "Home",
        "networkMatchers": [], "requestId": "t-prof-1"});
    assert_eq!(
        rule_result(&mut ws, profile, "t-prof-1").await["outcome"]["status"],
        "ok"
    );
    let rule = json!({"action": "addProfileRule", "profileId": "home", "requestId": "t-prof-2",
    "rule": {"id": "r1", "action": "deny", "operator": {"type": "list", "operand": "list",
        "operands": [
            {"type": "simple", "operand": "process.path", "data": CANARY_PATH, "sensitive": true},
            {"type": "simple", "operand": "dest.host", "data": CANARY_HOST},
        ]}}});
    assert_eq!(
        rule_result(&mut ws, rule, "t-prof-2").await["outcome"]["status"],
        "ok"
    );
    ws.send(Message::Text(
        json!({"action": "activateProfile", "id": "home"}).to_string(),
    ))
    .await
    .unwrap();

    // The rule reaches the daemon from the bridge's enforcer, not from the
    // client message: it carries the enforcer's own tag.
    let received = next_command(&mut seen).await;
    let sent = command_line(mark, &received).await;
    let corr = sent["fields"]["corr"].as_str().unwrap();
    assert!(corr.starts_with("i-enforce-"), "{corr}");
    assert_eq!(sent["fields"]["conn"], 0);

    // The activation itself had no `requestId`: the bridge gave it a `b-`
    // corr on this connection, and the profile request line names it.
    let request = lines_since(mark)
        .into_iter()
        .find(|l| {
            l["fields"]["message"] == "profile request"
                && l["fields"]["action"] == "activateProfile"
        })
        .expect("no profile request line for the activation");
    let conn = request["fields"]["conn"].as_u64().unwrap();
    assert!(conn >= 1);
    assert!(
        request["fields"]["corr"]
            .as_str()
            .unwrap()
            .starts_with(&format!("b-{conn}-")),
        "{request}"
    );
}
