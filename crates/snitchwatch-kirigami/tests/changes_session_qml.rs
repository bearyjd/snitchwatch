//! The real page compares private History replies and discards them on invalidation.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::UnixListener;
use tokio_tungstenite::tungstenite::Message;

#[allow(unused_imports)]
use snitchwatch_kirigami::changes_controller as _;

mod common;

const TOKEN: &str = "changes-session-test-token";
const GENERATION: &str = "0000000000000001";
const INVALIDATED: &str = "0000000000000002";
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

fn event(id: i64, ts_ms: i64, host: &str) -> Value {
    json!({
        "id": id, "ts_ms": ts_ms, "process_path": "/usr/bin/example",
        "dst_host": host, "dst_port": 443, "protocol": "tcp",
        "action": "allow", "repeat_count": 1, "truncated": false,
        "possible_duplicate": false
    })
}

fn history_page(now: i64, older: bool) -> Value {
    let (lo, hi, event, end, next) = if older {
        (
            now - 3 * DAY,
            now - HOUR,
            event(1, now - DAY - HOUR, "baseline.example.org"),
            "OldestRecorded",
            Value::Null,
        )
    } else {
        (
            now - HOUR,
            now,
            event(2, now - HOUR, "recent.example.org"),
            "More",
            json!({"generation": GENERATION, "tsMs": now - HOUR, "id": 2}),
        )
    };
    json!({
        "generation": GENERATION, "at_head": !older, "events": [event],
        "window_lo_ms": lo, "window_hi_ms": hi, "coverage": [
            {"kind": "Recorded", "start_ms": lo, "end_ms": hi}
        ],
        "gaps": [], "standing": {"stock_default_unobservable": "No", "no_gui_prompts": "No"},
        "partial": null, "end": end, "next_cursor": next
    })
}

async fn serve(
    listener: UnixListener,
    pages: Arc<AtomicUsize>,
    older_pages: Arc<AtomicUsize>,
    unexpected: Arc<Mutex<Vec<String>>>,
) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
    assert!(matches!(ws.next().await, Some(Ok(Message::Text(t))) if t == TOKEN));
    ws.send(Message::Text(
        json!({"action": "authenticated", "capabilities": ["historyV1"]}).to_string(),
    ))
    .await
    .unwrap();

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let mut invalidated = false;
    while let Some(Ok(Message::Text(text))) = ws.next().await {
        let request: Value = serde_json::from_str(&text).unwrap();
        let id = &request["requestId"];
        let reply = match request["action"].as_str().unwrap() {
            "requestSnapshot" => continue,
            "historyStatus" => {
                // Navigation can start the history feed more than once. Only
                // invalidate after the probe has consumed the older page.
                if !invalidated && older_pages.load(Ordering::SeqCst) > 0 {
                    invalidated = true;
                    ws.send(Message::Text(
                        json!({"action": "historyInvalidated", "generation": INVALIDATED})
                            .to_string(),
                    ))
                    .await
                    .unwrap();
                }
                let enabled = !invalidated;
                let generation = if enabled { GENERATION } else { INVALIDATED };
                json!({
                    "action": "historyResult", "outcome": "status", "requestId": id,
                    "status": {"generation": generation, "enabled": enabled, "recording": enabled,
                               "retentionDays": 14, "budgetMib": 32, "consent": null,
                               "databasePath": null, "health": if enabled { "ready" } else { "off" }}
                })
            }
            "historyQuery" => {
                let older = request["cursor"].is_object();
                pages.fetch_add(1, Ordering::SeqCst);
                if older {
                    assert_eq!(
                        request["cursor"],
                        json!({"generation": GENERATION, "tsMs": now - HOUR, "id": 2})
                    );
                    older_pages.fetch_add(1, Ordering::SeqCst);
                }
                json!({"action": "historyResult", "outcome": "page", "requestId": id,
                       "page": history_page(now, older)})
            }
            other => {
                unexpected.lock().unwrap().push(other.to_owned());
                continue;
            }
        };
        ws.send(Message::Text(reply.to_string())).await.unwrap();
    }
}

#[test]
fn changes_page_uses_real_history_paging_and_invalidates_the_report() {
    common::init_headless_qt_env();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("bridge.sock");
    let token = dir.path().join("token");
    std::fs::write(&token, TOKEN).unwrap();
    std::env::set_var("XDG_RUNTIME_DIR", dir.path());
    std::env::set_var("SNITCHWATCH_WS_SOCKET", &socket);
    std::env::set_var("SNITCHWATCH_WS_TOKEN_PATH", &token);

    let pages = Arc::new(AtomicUsize::new(0));
    let older_pages = Arc::new(AtomicUsize::new(0));
    let unexpected = Arc::new(Mutex::new(Vec::new()));
    let listener = runtime.block_on(async { UnixListener::bind(&socket).unwrap() });
    let fixture = runtime.spawn(serve(
        listener,
        pages.clone(),
        older_pages.clone(),
        unexpected.clone(),
    ));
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
            &QUrl::from("qrc:/changes_session_probe.qml"),
        );
        if created.load(Ordering::SeqCst) {
            app.as_mut().unwrap().exec();
        }
    });
    drop(guard);
    fixture.abort();
    assert!(created.load(Ordering::SeqCst), "{captured}");
    assert!(
        captured.contains("CHANGES_SESSION_OK"),
        "{captured} pages={pages:?}, unexpected={unexpected:?}"
    );
    assert!(pages.load(Ordering::SeqCst) >= 3);
    assert_eq!(older_pages.load(Ordering::SeqCst), 1);
    assert!(unexpected.lock().unwrap().is_empty(), "{unexpected:?}");
}

const PROBE: &str = r#"
import QtQuick

QtObject {
    id: probe
    property var window
    property int phase: 0
    readonly property real deadline: Date.now() + 10000

    function find(item, name) {
        if (!item) return null;
        if (item.objectName === name) return item;
        for (const child of item.children || []) {
            const result = find(child, name);
            if (result) return result;
        }
        return null;
    }
    function finish() {
        drive.stop();
        // The production window intercepts close requests to hide in the tray.
        if (window) window.destroy();
        Qt.callLater(() => Qt.quit());
    }
    function fail(reason) {
        console.warn("CHANGES_SESSION_ERROR: " + reason);
        probe.finish();
    }

    Component.onCompleted: {
        const component = Qt.createComponent("qrc:/qt/qml/com/snitchwatch/shell/qml/main.qml");
        if (component.status !== Component.Ready) {
            fail(component.errorString());
            return;
        }
        window = component.createObject(null, {});
        if (!window) fail("main window could not be created");
    }

    property Timer drive: Timer {
        interval: 40
        running: true
        repeat: true
        onTriggered: {
            if (Date.now() >= probe.deadline) {
                probe.fail("timed out in phase " + probe.phase);
                return;
            }
            if (!probe.window) return;
            if (probe.phase === 0) {
                const item = probe.window.globalDrawer.actions.find(a => a.text === "What's Changed");
                if (!item) return;
                probe.phase = 1;
                item.trigger();
                return;
            }
            const page = probe.window.pageStack.currentItem;
            if (!page || page.objectName !== "changesPage") return;
            if (probe.phase === 1) {
                const button = probe.find(page, "changesCompare");
                if (!button || !button.enabled) return;
                probe.phase = 2;
                button.clicked();
                return;
            }
            if (probe.phase === 2 && !page.scanning && !page.report) {
                probe.fail("comparison stopped: " + page.message + " / " + page.history.notice);
                return;
            }
            if (probe.phase === 2 && page.report) {
                const report = page.report;
                if (report.recentCount !== 1 || report.baselineCount !== 1 ||
                    !report.findings.some(f => f.kind === "destination" && f.value === "recent.example.org")) {
                    probe.fail("two-page findings did not match the fixture");
                    return;
                }
                probe.phase = 3;
                // A fresh status request tells the fixture the report was
                // observed. The fixture invalidates the generation before answering.
                page.history.refresh();
                return;
            }
            if (probe.phase === 3 && !page.canCompare && !page.report && !page.scanning) {
                console.warn("CHANGES_SESSION_OK");
                probe.finish();
            }
        }
    }
}
"#;
