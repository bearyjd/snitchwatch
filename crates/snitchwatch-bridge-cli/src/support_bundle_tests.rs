use std::sync::{Condvar, Mutex as StdMutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use mock_opensnitchd::MockOpensnitchd;
use serde_json::{json, Value};
use snitchwatch_bridge::ws_messages::SupportBundleOutcome as Outcome;
use snitchwatch_proto::protocol::Connection;
use tokio::{net::UnixStream, time::timeout};
use tokio_tungstenite::{client_async, tungstenite::Message, WebSocketStream};

use super::*;

type Client = WebSocketStream<UnixStream>;

struct Release(Arc<(StdMutex<bool>, Condvar)>);

impl Drop for Release {
    fn drop(&mut self) {
        let (open, ready) = &*self.0;
        *open.lock().unwrap() = true;
        ready.notify_all();
    }
}

async fn client(bridge: &RunningBridge) -> Client {
    let stream = UnixStream::connect(&bridge.ws_socket_path).await.unwrap();
    let (mut ws, _) = client_async("ws://localhost/stream", stream).await.unwrap();
    ws.send(Message::Text(bridge.ws_token.as_str().into()))
        .await
        .unwrap();
    let ServerMessage::Authenticated { capabilities } = next(&mut ws).await else {
        panic!("expected authenticated acknowledgement");
    };
    assert!(capabilities.iter().any(|name| name == "supportBundleV1"));
    ws
}

async fn send(ws: &mut Client, frame: Value) {
    ws.send(Message::Text(frame.to_string())).await.unwrap();
}

async fn bundle(ws: &mut Client, id: &str) {
    send(ws, json!({"action":"supportBundle", "requestId":id})).await;
}

async fn next(ws: &mut Client) -> ServerMessage {
    loop {
        if let Message::Text(text) = ws.next().await.unwrap().unwrap() {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

async fn answer(ws: &mut Client, id: &str) -> Outcome {
    loop {
        if let ServerMessage::SupportBundle {
            request_id,
            outcome,
        } = next(ws).await
        {
            assert_eq!(request_id, id, "support reply reached the wrong connection");
            return outcome;
        }
    }
}

#[tokio::test]
async fn slow_support_bundle_keeps_verdicts_moving_and_replies_private() {
    let runtime = tempfile::tempdir().unwrap();
    let grpc_path = runtime.path().join("g").join("daemon.sock");
    let state = runtime.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let incoming = OwnerUnixIncoming {
        listener: user_socket::bind_user_socket(&grpc_path).unwrap(),
        owner_uid: unsafe { libc::geteuid() },
    };
    let config = BridgeConfig {
        grpc_listen: GrpcListen::UserUnix(grpc_path.clone()),
        ws_socket_path: runtime.path().join("w").join("bridge.sock"),
        cache_capacity: 64,
    };
    let mut options = RunOptions::in_process();
    options.storage = Storage::Persistent(state);
    let gate = Release(Arc::default());
    let gate_state = gate.0.clone();
    let (entered, mut starts) = tokio::sync::mpsc::unbounded_channel();
    let bridge = run_with_incoming(
        config,
        GrpcEndpoint::UserUnix(grpc_path.clone()),
        incoming,
        None,
        None,
        options,
        ANSWER_TIMEOUT,
        TestGates {
            support: Some(Arc::new(move || {
                let (open, ready) = &*gate_state;
                let _ = entered.send(());
                let _released = ready
                    .wait_timeout_while(open.lock().unwrap(), Duration::from_secs(12), |open| {
                        !*open
                    })
                    .unwrap();
            })),
            ..TestGates::default()
        },
    )
    .await
    .unwrap();

    let mut first = client(&bridge).await;
    let mut second = client(&bridge).await;
    let mut observer = client(&bridge).await;
    bundle(&mut first, "first").await;
    bundle(&mut second, "second").await;
    for _ in 0..2 {
        timeout(Duration::from_secs(2), starts.recv())
            .await
            .unwrap()
            .unwrap();
    }
    bundle(&mut first, "same-connection").await;
    bundle(&mut observer, "same-uid").await;
    assert!(matches!(
        timeout(
            Duration::from_secs(2),
            answer(&mut first, "same-connection")
        )
        .await
        .unwrap(),
        Outcome::Busy
    ));
    assert!(matches!(
        timeout(Duration::from_secs(2), answer(&mut observer, "same-uid"))
            .await
            .unwrap(),
        Outcome::Busy
    ));

    timeout(Duration::from_secs(2), async {
        let ask = tokio::spawn(async move {
            let mut mock = MockOpensnitchd::connect_unix(grpc_path).await.unwrap();
            mock.ask_rule(Connection {
                protocol: "tcp".into(),
                dst_host: "example.test".into(),
                dst_ip: "203.0.113.77".into(),
                dst_port: 443,
                process_path: "/usr/bin/fixture".into(),
                ..Default::default()
            })
            .await
            .unwrap()
        });
        let row_id = loop {
            if let ServerMessage::InsertConnectionRows { rows } = next(&mut first).await {
                break rows[0].id.clone();
            }
        };
        send(
            &mut first,
            json!({
                "action": "setVerdict", "rowId": row_id, "verdict": "deny",
                "scope": "this_host", "remember": false,
            }),
        )
        .await;
        assert_eq!(ask.await.unwrap().action, "deny");
    })
    .await
    .expect("verdict must finish while both bundle workers are blocked");

    assert!(matches!(
        timeout(Duration::from_secs(7), answer(&mut first, "first"))
            .await
            .unwrap(),
        Outcome::Unavailable
    ));
    assert!(matches!(
        timeout(Duration::from_secs(2), answer(&mut second, "second"))
            .await
            .unwrap(),
        Outcome::Unavailable
    ));
    bundle(&mut observer, "still-busy").await;
    assert!(matches!(
        timeout(Duration::from_secs(2), answer(&mut observer, "still-busy"))
            .await
            .unwrap(),
        Outcome::Busy
    ));
    drop(gate);

    timeout(Duration::from_secs(2), async {
        loop {
            bundle(&mut first, "ready").await;
            match answer(&mut first, "ready").await {
                Outcome::Section { section } => {
                    assert_eq!(section["transport"]["guiSessions"], 3);
                    assert_eq!(section["history"]["gapRows24h"], Value::Null);
                    let text = section.to_string();
                    assert!(!text.contains(bridge.ws_token.as_str()));
                    assert!(!text.contains("example.test"));
                    assert!(!text.contains("203.0.113.77"));
                    assert!(!text.contains("/usr/bin/fixture"));
                    break;
                }
                Outcome::Busy => tokio::task::yield_now().await,
                _ => panic!("support section unavailable after work released"),
            }
        }
    })
    .await
    .unwrap();
    assert!(
        timeout(Duration::from_millis(50), async {
            loop {
                if matches!(
                    next(&mut observer).await,
                    ServerMessage::SupportBundle { .. }
                ) {
                    break;
                }
            }
        })
        .await
        .is_err(),
        "observer received a private reply"
    );
    bridge.shutdown();
}
