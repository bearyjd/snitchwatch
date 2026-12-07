use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use snitchwatch_bridge::history::{enable, locate, Consent, Mode};
use snitchwatch_bridge_cli::{run_with_options, BridgeConfig, RunOptions, RunningBridge, Storage};
use tokio::{net::UnixStream, time::timeout};
use tokio_tungstenite::{client_async, tungstenite::Message, WebSocketStream};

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
    assert!(token
        .bytes()
        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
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
