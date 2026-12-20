use super::*;
use futures_util::{SinkExt, StreamExt};
use mock_opensnitchd::MockOpensnitchd;
use serde_json::{json, Value};
use snitchwatch_bridge::profiles::audit_writer_gates::{Gate, Gates};
use snitchwatch_proto::protocol::Connection;
use tokio::net::UnixStream;
use tokio::time::timeout;
use tokio_tungstenite::{client_async, tungstenite::Message, WebSocketStream};

type Client = WebSocketStream<UnixStream>;

async fn send(ws: &mut Client, frame: Value) {
    ws.send(Message::Text(frame.to_string())).await.unwrap();
}

async fn next(ws: &mut Client) -> ServerMessage {
    loop {
        if let Message::Text(text) = ws.next().await.unwrap().unwrap() {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

#[tokio::test]
async fn stalled_profile_audit_does_not_hold_up_a_verdict() {
    let runtime = tempfile::tempdir().unwrap();
    let grpc_path = runtime.path().join("g").join("daemon.sock");
    let state = runtime.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let listener = user_socket::bind_user_socket(&grpc_path).unwrap();
    let incoming = OwnerUnixIncoming {
        listener,
        owner_uid: unsafe { libc::geteuid() },
    };
    let config = BridgeConfig {
        grpc_listen: GrpcListen::UserUnix(grpc_path.clone()),
        ws_socket_path: runtime.path().join("w").join("bridge.sock"),
        cache_capacity: 64,
    };
    let mut options = RunOptions::in_process();
    options.storage = Storage::Persistent(state);
    let write_gate = Gate::closed();
    let bridge = run_with_incoming(
        config,
        GrpcEndpoint::UserUnix(grpc_path.clone()),
        incoming,
        None,
        None,
        options,
        ANSWER_TIMEOUT,
        TestGates {
            audit: Gates {
                in_write: Some(write_gate.share()),
                ..Gates::default()
            },
            ..TestGates::default()
        },
    )
    .await
    .unwrap();

    let stream = UnixStream::connect(&bridge.ws_socket_path).await.unwrap();
    let (mut ws, _) = client_async("ws://localhost/stream", stream).await.unwrap();
    ws.send(Message::Text(bridge.ws_token.as_str().into()))
        .await
        .unwrap();
    assert!(matches!(
        next(&mut ws).await,
        ServerMessage::Authenticated { .. }
    ));
    send(
        &mut ws,
        json!({"action": "profileAuditClear", "requestId": "clear"}),
    )
    .await;
    timeout(Duration::from_secs(2), write_gate.arrived())
        .await
        .unwrap();
    for frame in [
        json!({"action": "profileAudit", "requestId": "read"}),
        json!({"action": "profileAuditNetworks", "requestId": "disable", "enabled": false}),
        json!({"action": "profileAudit", "requestId": "read-again"}),
        json!({"action": "profileAudit", "requestId": "busy"}),
    ] {
        send(&mut ws, frame).await;
    }

    timeout(Duration::from_secs(2), async {
        loop {
            if let ServerMessage::ProfileAudit {
                request_id,
                outcome,
            } = next(&mut ws).await
            {
                assert_eq!(request_id, "busy");
                assert!(matches!(
                    outcome,
                    snitchwatch_bridge::ws_messages::ProfileAuditOutcome::Busy
                ));
                break;
            }
        }
        let ask = tokio::spawn(async move {
            let mut mock = MockOpensnitchd::connect_unix(grpc_path).await.unwrap();
            mock.ask_rule(Connection {
                protocol: "tcp".into(),
                dst_host: "example.com".into(),
                dst_ip: "93.184.216.34".into(),
                dst_port: 443,
                process_path: "/usr/bin/curl".into(),
                ..Default::default()
            })
            .await
            .unwrap()
        });
        let row_id = loop {
            if let ServerMessage::InsertConnectionRows { rows } = next(&mut ws).await {
                break rows[0].id.clone();
            }
        };
        send(
            &mut ws,
            json!({
                "action": "setVerdict", "rowId": row_id, "verdict": "deny",
                "scope": "this_host", "remember": false,
            }),
        )
        .await;
        assert_eq!(ask.await.unwrap().action, "deny");
    })
    .await
    .expect("the verdict must complete while the audit file write is held");
    write_gate.open();
    bridge.shutdown();
}
