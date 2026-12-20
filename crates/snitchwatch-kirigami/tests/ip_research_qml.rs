//! Real QML consent and lifetime gates, with native connection/research models
//! and a counting browser substitute. No provider is contacted by this probe.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
use futures_util::{SinkExt, StreamExt};
use tokio::net::UnixListener;
use tokio_tungstenite::tungstenite::Message;

#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;

const PROBE_URL: &str = "qrc:/ip_research_probe.qml";
const DONE_MARKER: &str = "IP_RESEARCH_PROBE_DONE";
const QML: &str = include_str!("probes/ip_research_probe.qml");

#[test]
fn research_requires_explicit_consent_and_a_current_public_connection() {
    common::init_headless_qt_env();
    std::env::remove_var("SNITCHWATCH_DEMO");
    // Use the production authenticated session path over a temporary local
    // Unix socket. Demo mode intentionally cannot change research settings.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("bridge.sock");
    let token = directory.path().join("token");
    std::fs::write(&token, "ip-research-probe-token").unwrap();
    std::env::set_var("XDG_RUNTIME_DIR", directory.path());
    std::env::set_var("SNITCHWATCH_WS_SOCKET", &socket);
    std::env::set_var("SNITCHWATCH_WS_TOKEN_PATH", &token);
    let listener = runtime.block_on(async { UnixListener::bind(&socket).unwrap() });
    let server = runtime.spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        assert!(matches!(ws.next().await, Some(Ok(Message::Text(text))) if text == "ip-research-probe-token"));
        ws.send(Message::Text(
            r#"{"action":"authenticated","capabilities":[]}"#.into(),
        ))
        .await
        .unwrap();
        let rows: Vec<_> = [
            ("public", "8.8.8.8"),
            ("private", "10.0.0.1"),
            ("ipv6", "2606:4700::1111"),
            ("removed", "1.1.1.1"),
            ("retry-removed", "9.9.9.9"),
        ]
        .into_iter()
        .map(|(id, ip)| {
            serde_json::json!({
                "id": id, "process": "app", "processPath": "/usr/bin/app",
                "dstHost": "www.example.com", "dstIp": ip, "dstPort": 443,
                "protocol": "tcp", "direction": "outgoing", "action": "allow",
                "bytesSent": 0, "bytesReceived": 0, "startedAtMs": 1
            })
        })
        .collect();
        let mut snapshots = 0;
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let request: serde_json::Value = serde_json::from_str(&text).unwrap();
            if request["action"] == "requestSnapshot" {
                snapshots += 1;
                // The runtime requests once on connect, then the QML model
                // requests its initial feed. Subsequent feed starts exercise
                // Retry after removal, then direct confirmation after removal.
                // Real deltas preserve the authenticated source session.
                if snapshots > 2 {
                    ws.send(Message::Text(
                        serde_json::json!({ "action": "removeConnectionRows", "ids": [if snapshots == 3 { "retry-removed" } else { "removed" }] })
                            .to_string(),
                    ))
                    .await
                    .unwrap();
                    continue;
                }
                for message in [
                    serde_json::json!({ "action": "clearConnectionRows" }),
                    serde_json::json!({ "action": "insertConnectionRows", "rows": rows }),
                    serde_json::json!({ "action": "setRules", "rules": [] }),
                ] {
                    ws.send(Message::Text(message.to_string())).await.unwrap();
                }
            }
        }
    });
    snitchwatch_kirigami::bridge_runtime::ensure_started();
    let deadline = Instant::now() + Duration::from_secs(8);
    while !snitchwatch_kirigami::bridge_runtime::handles().is_some_and(|h| h.is_connected()) {
        assert!(
            Instant::now() < deadline,
            "fixture bridge did not authenticate"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let root_ok = Arc::new(AtomicBool::new(false));
    let seen = root_ok.clone();
    let guard = engine.pin_mut().on_object_created(move |_, object, _| {
        seen.store(!object.is_null(), Ordering::SeqCst);
    });
    let captured = common::capture_stderr(|| {
        engine
            .pin_mut()
            .load_data(&QByteArray::from(QML), &QUrl::from(PROBE_URL));
        if root_ok.load(Ordering::SeqCst) {
            app.pin_mut().exec();
        }
    });
    drop(guard);
    server.abort();
    assert!(
        root_ok.load(Ordering::SeqCst),
        "QML root failed: {captured}"
    );
    let errors: Vec<_> = captured
        .lines()
        .filter(|line| {
            line.contains(PROBE_URL)
                || line.contains("TypeError")
                || line.contains("ReferenceError")
                || line.contains("Error:")
                || line.contains("Binding loop")
        })
        .filter(|line| !line.contains(DONE_MARKER))
        .collect();
    assert!(errors.is_empty(), "research probe failed: {captured}");
    assert!(
        captured.contains(DONE_MARKER),
        "research probe never finished: {captured}"
    );
}
