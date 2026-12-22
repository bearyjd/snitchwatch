//! Rule Health sends baseline operations through the authenticated bridge feed.
use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::UnixListener;
use tokio_tungstenite::tungstenite::Message;

#[allow(unused_imports)]
use snitchwatch_kirigami::rules_model as _;

mod common;

const TOKEN: &str = "host-executable-baseline-fixture";

async fn serve(listener: UnixListener) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
    assert!(matches!(ws.next().await, Some(Ok(Message::Text(token))) if token == TOKEN));
    ws.send(Message::Text(
        json!({
            "action": "authenticated",
            "capabilities": ["ruleExecutableEvidenceV1", "ruleExecutableIdentityV1"],
        })
        .to_string(),
    ))
    .await
    .unwrap();

    for (operation, identity) in [
        ("compareBaseline", json!({"state": "noBaseline"})),
        (
            "recordBaseline",
            json!({"state": "recorded", "recorded": 2}),
        ),
        (
            "compareBaseline",
            json!({
                "state": "compared", "recorded": 2, "compared": 1, "current": 1,
                "changes": [{"path": "/usr/bin/example", "kind": "differentFile"}],
            }),
        ),
    ] {
        let request = loop {
            let Some(Ok(Message::Text(text))) = ws.next().await else {
                panic!("missing executable operation {operation}");
            };
            let request: Value = serde_json::from_str(&text).unwrap();
            if request["action"] != "requestSnapshot" {
                break request;
            }
        };
        let id = request["requestId"].as_str().expect("request id");
        assert_eq!(
            request,
            json!({
                "action": "checkRuleExecutables", "operation": operation, "requestId": id,
            })
        );
        ws.send(Message::Text(
            json!({
                "action": "ruleExecutableEvidence", "requestId": id,
                "report": {"eligible": 2, "checked": 1, "missing": [], "identity": identity},
            })
            .to_string(),
        ))
        .await
        .unwrap();
    }
    // A final synthetic read-only check from the probe confirms it consumed
    // the comparison before we close its connection.
    let Some(Ok(Message::Text(text))) = ws.next().await else {
        panic!("missing final presence check");
    };
    let request: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(request["action"], "checkRuleExecutables");
    assert!(
        request.get("operation").is_none(),
        "legacy presence request changed"
    );
    ws.close(None).await.unwrap();
}

#[test]
fn executable_baseline_uses_the_live_session_and_displays_comparison() {
    common::init_headless_qt_env();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("bridge.sock");
    let token = dir.path().join("token");
    std::fs::write(&token, TOKEN).unwrap();
    std::env::set_var("SNITCHWATCH_WS_SOCKET", &socket);
    std::env::set_var("SNITCHWATCH_WS_TOKEN_PATH", &token);

    let listener = runtime.block_on(async { UnixListener::bind(&socket).unwrap() });
    let fixture = runtime.spawn(serve(listener));
    snitchwatch_kirigami::bridge_runtime::ensure_started();
    let deadline = Instant::now() + Duration::from_secs(8);
    while !snitchwatch_kirigami::bridge_runtime::handles().is_some_and(|h| h.is_connected()) {
        assert!(Instant::now() < deadline, "fixture did not authenticate");
        std::thread::sleep(Duration::from_millis(5));
    }

    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let created = Arc::new(AtomicBool::new(false));
    let guard = engine.as_mut().map(|engine| {
        let created = created.clone();
        engine.on_object_created(move |_, object, _| {
            created.store(!object.is_null(), Ordering::SeqCst);
        })
    });
    let captured = common::capture_stderr(|| {
        engine.as_mut().unwrap().load_data(
            &QByteArray::from(PROBE),
            &QUrl::from("qrc:/executable_baseline_probe.qml"),
        );
        if created.load(Ordering::SeqCst) {
            app.as_mut().unwrap().exec();
        }
    });
    drop(guard);
    assert!(captured.contains("EXECUTABLE_BASELINE_OK"), "{captured}");
    runtime
        .block_on(async { tokio::time::timeout(Duration::from_secs(1), fixture).await })
        .expect("fixture did not finish")
        .unwrap();
}

const PROBE: &str = r#"
import QtQuick
import QtQuick.Window
import com.snitchwatch.shell

Window {
    id: window
    visible: true
    width: 1000
    height: 760
    property int phase: 0
    readonly property real deadline: Date.now() + 8000
    RulesPage { id: page; anchors.fill: parent; model: RulesModel { id: rules } }

    function find(node, objectName) {
        if (node.objectName === objectName) return node;
        for (const child of node.children || []) {
            const match = find(child, objectName);
            if (match) return match;
        }
        return null;
    }
    function item(name) { return find(page.healthSheet.contentItem, name); }
    function done(message) { drive.stop(); console.warn(message); Qt.quit(); }

    Component.onCompleted: {
        // Eligibility of the Rules surface is seeded locally. The baseline
        // request and reply travel through the actual bridge runtime.
        rules.applyServerMessageJson(JSON.stringify({action: "setRules", rules: []}));
        page.healthSheet.open();
    }

    Timer {
        id: drive
        repeat: true
        running: true
        interval: 30
        onTriggered: {
            if (Date.now() >= window.deadline) {
                window.done("EXECUTABLE_BASELINE_TIMEOUT phase " + window.phase);
                return;
            }
            const compare = window.item("healthCompareExecutableBaseline");
            const record = window.item("healthRecordExecutableBaseline");
            const status = window.item("healthExecutableIdentityStatus");
            if (window.phase === 0 && page.healthSheet.opened && compare?.enabled) {
                ++window.phase;
                compare.click();
            } else if (window.phase === 1 && status?.text.startsWith("Record an executable baseline")) {
                ++window.phase;
                record.click();
            } else if (window.phase === 2 && status?.text.startsWith("Recorded a baseline for 2")) {
                ++window.phase;
                compare.click();
            } else if (window.phase === 3 && status?.text.startsWith("Compared 1 of 2")) {
                const row = window.item("healthExecutableIdentityChange");
                if (row?.text !== "/usr/bin/example — file identity changed" || row.textFormat !== Text.PlainText) {
                    window.done("EXECUTABLE_BASELINE_BAD_ROW");
                    return;
                }
                ++window.phase;
                window.item("healthCheckExecutables").click();
            } else if (window.phase === 4 && window.item("healthExecutableStatus")?.text.includes("session changed")) {
                window.done("EXECUTABLE_BASELINE_OK");
            }
        }
    }
}
"#;
