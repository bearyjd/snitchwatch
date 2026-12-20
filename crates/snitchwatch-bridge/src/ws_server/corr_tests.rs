//! O04-1: what correlation tag `ws_server` gives each queued message.

use super::tests::{default_handles, no_version};
use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message as TMessage;

async fn next(inbound_rx: &mut mpsc::Receiver<Inbound>) -> Inbound {
    tokio::time::timeout(std::time::Duration::from_secs(2), inbound_rx.recv())
        .await
        .expect("a message was not forwarded")
        .expect("the channel closed")
}

/// A valid `requestId` is the corr; an invalid one is not read at all, so its
/// text is in no corr, and the assigned tag counts the connection's messages.
#[tokio::test]
async fn a_valid_request_id_is_the_corr_and_an_invalid_one_is_replaced() {
    let (inbound_tx, mut inbound_rx) = mpsc::channel(16);
    let handles = WsHandles {
        inbound: inbound_tx,
        ..default_handles()
    };
    let too_long = "x".repeat(65);
    let frames = [
        serde_json::json!({"action": "deleteRule", "ruleId": "r", "requestId": "t-abc-1"}),
        serde_json::json!({"action": "deleteRule", "ruleId": "r", "requestId": too_long}),
        serde_json::json!({"action": "deleteRule", "ruleId": "r", "requestId": "has space"}),
        serde_json::json!({"action": "historyStatus", "requestId": "history-1"}),
        serde_json::json!({"action": "deactivateProfile"}),
    ]
    .map(|frame| Ok(Message::Text(frame.to_string())));
    let frames = futures_util::stream::iter(frames).chain(futures_util::stream::pending());
    let sink = Box::pin(futures_util::sink::drain::<Message>());
    let pump = tokio::spawn(pump_authenticated(
        sink,
        Box::pin(frames),
        handles,
        no_version(),
        Some(42),
        None,
        None,
        7,
    ));

    let got = [
        next(&mut inbound_rx).await,
        next(&mut inbound_rx).await,
        next(&mut inbound_rx).await,
        next(&mut inbound_rx).await,
    ];
    let corrs: Vec<&str> = got.iter().map(|i| i.corr.as_str()).collect();
    assert_eq!(corrs, ["t-abc-1", "b-7-2", "b-7-3", "b-7-5"]);
    assert!(matches!(
        got[3].message,
        ClientMessage::DeactivateProfile { sender_uid: Some(42) }
    ));
    assert!(got.iter().all(|inbound| inbound.corr.conn() == 7));
    let shown = format!("{got:?}");
    assert!(
        !shown.contains("has space") && !shown.contains("xxxx"),
        "{shown}"
    );
    pump.abort();
}

/// Two accepted connections get different `conn` values from the accept-path
/// counter, so a shared `requestId` still tells them apart.
#[tokio::test]
async fn two_connections_get_different_conn_values() {
    let dir = tempfile::tempdir().unwrap();
    let token = Token::generate();
    let (path, _broadcast_tx, mut inbound_rx, _join) =
        super::tests::spawn_server_with_inbound(&dir, token.clone()).await;
    let mut conns = Vec::new();
    for _ in 0..2 {
        let mut ws = super::tests::connect(&path).await;
        ws.send(TMessage::Text(token.as_str().to_string()))
            .await
            .unwrap();
        // The acknowledgement comes first: the session is authenticated.
        ws.next().await.unwrap().unwrap();
        ws.send(TMessage::Text(
            r#"{"action":"deleteRule","ruleId":"r","requestId":"same-id-1"}"#.into(),
        ))
        .await
        .unwrap();
        let got = next(&mut inbound_rx).await;
        assert_eq!(got.corr.as_str(), "same-id-1");
        conns.push(got.corr.conn());
    }
    assert!(
        conns[0] >= 1 && conns[1] >= 1 && conns[0] != conns[1],
        "{conns:?}"
    );
}
