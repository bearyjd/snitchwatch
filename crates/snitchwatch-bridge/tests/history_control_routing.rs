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
    assert!(matches!(message, ClientMessage::SetVerdict { row_id, .. } if row_id == "fixture-row"));
    assert_eq!(reply(&mut socket, "queued-8").await["outcome"], "busy");

    drop(reader);
    assert_eq!(reply(&mut socket, "clear").await["outcome"], "cleared");
    socket.close(None).await.unwrap();
    task.abort();
}
