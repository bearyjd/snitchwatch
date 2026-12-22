//! The desktop confirms only the live scoped preview on its authenticated
//! History session, and shows partial or uncertain outcomes honestly.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::UnixListener;
use tokio_tungstenite::tungstenite::Message;

#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;

const TOKEN: &str = "history-scoped-fixture-token";
const FROM: i64 = 1_577_836_800_000; // 2020-01-01 00:00 UTC
const TO: i64 = FROM + 60_000;
const RANGE_TOKEN: &str = "0000000000000013";
const RETENTION_TOKEN: &str = "0000000000000014";

async fn serve(listener: UnixListener, transcript: Arc<Mutex<Vec<Value>>>) {
    let mut generation = "0000000000000001";
    let mut previews = 0;
    let mut days = 30;
    for reconnect in [false, true] {
        if reconnect {
            generation = "0000000000000005";
        }
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        assert!(matches!(socket.next().await, Some(Ok(Message::Text(token))) if token == TOKEN));
        socket
            .send(Message::Text(
                json!({"action":"authenticated", "capabilities":[
                    "historyV1", "historyControlV1", "historyScopedDeleteV1"
                ]})
                .to_string(),
            ))
            .await
            .unwrap();

        while let Some(Ok(Message::Text(text))) = socket.next().await {
            let request: Value = serde_json::from_str(&text).unwrap();
            let action = request["action"].as_str().unwrap();
            let id = &request["requestId"];
            if matches!(
                action,
                "historyRangePreview"
                    | "historyRangeDelete"
                    | "historyRetentionPreview"
                    | "historyRetentionReduce"
            ) {
                transcript.lock().unwrap().push(request.clone());
            }
            let invalidated = |generation| {
                Message::Text(
                    json!({"action":"historyInvalidated", "generation": generation}).to_string(),
                )
            };
            let reply = match action {
                "requestSnapshot" => continue,
                "historyStatus" => {
                    if previews == 4 && !reconnect {
                        socket.send(Message::Close(None)).await.unwrap();
                        break;
                    }
                    json!({"action":"historyResult", "outcome":"status", "requestId":id, "status":{
                        "generation":generation, "enabled":true, "recording":days != 7, "retentionDays":days,
                        "budgetMib":32, "consent":{"textId":"fixture", "acceptedMs":1},
                        "databasePath":null, "health":"ready"
                    }})
                }
                "historyQuery" => {
                    json!({"action":"historyResult", "outcome":"page", "requestId":id, "page":{
                        "generation":generation, "events":[], "coverage":[], "gaps":[],
                        "window_lo_ms":FROM, "window_hi_ms":TO, "at_head":true, "next_cursor":null
                    }})
                }
                "historyRangePreview" => {
                    previews += 1;
                    let token = match previews {
                        1 => "0000000000000011",
                        2 => {
                            generation = "0000000000000002";
                            socket.send(invalidated(generation)).await.unwrap();
                            "0000000000000012"
                        }
                        3 => RANGE_TOKEN,
                        _ => "0000000000000015",
                    };
                    json!({"action":"historyControlResult", "outcome":"previewed", "requestId":id,
                    "token":token, "count":3, "fromMs":FROM, "toMs":TO-1, "approxBytes":50, "leftover":false})
                }
                "historyRangeDelete" => {
                    generation = "0000000000000003";
                    socket.send(invalidated(generation)).await.unwrap();
                    json!({"action":"historyControlResult", "outcome":"partiallyRemoved", "requestId":id, "events":2})
                }
                "historyRetentionPreview" => {
                    json!({"action":"historyControlResult", "outcome":"previewed", "requestId":id,
                    "token":RETENTION_TOKEN, "count":1, "fromMs":FROM, "toMs":FROM, "approxBytes":50, "leftover":false})
                }
                "historyRetentionReduce" => {
                    generation = "0000000000000004";
                    days = 7;
                    socket.send(invalidated(generation)).await.unwrap();
                    json!({"action":"historyControlResult", "outcome":"removedNotResumed", "requestId":id, "events":1})
                }
                _ => panic!("unexpected request: {action}"),
            };
            socket.send(Message::Text(reply.to_string())).await.unwrap();
        }
    }
}

#[test]
fn desktop_scoped_controls_confirm_only_the_live_preview() {
    common::init_headless_qt_env();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("bridge.sock");
    let token = directory.path().join("token");
    std::fs::write(&token, TOKEN).unwrap();
    std::env::set_var("XDG_RUNTIME_DIR", directory.path());
    std::env::set_var("SNITCHWATCH_WS_SOCKET", &socket);
    std::env::set_var("SNITCHWATCH_WS_TOKEN_PATH", &token);

    let transcript = Arc::new(Mutex::new(Vec::new()));
    let listener = runtime.block_on(async { UnixListener::bind(&socket).unwrap() });
    let fixture = runtime.spawn(serve(listener, transcript.clone()));
    snitchwatch_kirigami::bridge_runtime::ensure_started();

    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let loaded = Arc::new(AtomicBool::new(false));
    let guard = engine.as_mut().map(|engine| {
        let loaded = loaded.clone();
        engine.on_object_created(move |_, object, _| {
            loaded.store(!object.is_null(), Ordering::SeqCst);
        })
    });
    let captured = common::capture_stderr(|| {
        engine.as_mut().unwrap().load_data(
            &QByteArray::from(PROBE),
            &QUrl::from("qrc:/history_scoped_probe.qml"),
        );
        if loaded.load(Ordering::SeqCst) {
            app.as_mut().unwrap().exec();
        }
    });
    drop(guard);
    fixture.abort();
    assert!(loaded.load(Ordering::SeqCst), "{captured}");
    assert!(captured.contains("SCOPED_COMPLETE"), "{captured}");
    assert!(!captured.contains("TypeError"), "{captured}");
    assert!(!captured.contains("Unable to assign"), "{captured}");
    let sent = transcript.lock().unwrap();
    let actions: Vec<_> = sent
        .iter()
        .map(|entry| entry["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        [
            "historyRangePreview",
            "historyRangePreview",
            "historyRangePreview",
            "historyRangeDelete",
            "historyRetentionPreview",
            "historyRetentionReduce",
            "historyRangePreview",
        ]
    );
    for request in [&sent[0], &sent[1], &sent[2], &sent[6]] {
        assert_eq!(request["fromMs"], FROM);
        assert_eq!(request["toMs"], TO);
    }
    assert_eq!(sent[3]["token"], RANGE_TOKEN);
    assert_eq!(sent[4]["retentionDays"], 7);
    assert_eq!(sent[5]["token"], RETENTION_TOKEN);
}

const PROBE: &str = r#"
import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ApplicationWindow {
    id: probe
    width: 500
    height: 610
    visible: true
    property int phase: 0
    readonly property double deadline: Date.now() + 12000

    HistoryController { id: historyController }
    HistoryController { id: connectionProbe }
    pageStack.initialPage: HistoryPage { controller: historyController }

    function find(item, name) {
        if (!item) return null;
        if (item.objectName === name) return item;
        for (const child of (item.children || [])) {
            const result = find(child, name);
            if (result) return result;
        }
        return null;
    }
    function item(name) { return find(pageStack.currentItem, name); }
    function popup(name) {
        const candidate = find(probe.overlay, name);
        return candidate && candidate.visible ? candidate : null;
    }
    function require(ok, reason) {
        if (!ok) throw new Error(reason);
    }
    function openRange() { item("historyRangeDelete").clicked(); }
    function previewRange() {
        const from = popup("historyDeleteFrom");
        const to = popup("historyDeleteTo");
        if (!from || !to) return false;
        const preview = popup("historyRangeDeletePreview");
        from.text = "2020-02-31 00:00";
        to.text = "2020-04-01 00:00";
        require(!preview.enabled, "an invalid date normalized into an accepted range");
        from.text = "2020-01-01 00:00";
        to.text = "2020-01-01 00:01";
        require(preview.enabled, "valid UTC bounds could not be previewed");
        preview.clicked();
        return true;
    }

    Timer {
        interval: 30
        running: true
        repeat: true
        onTriggered: {
            try {
                require(Date.now() < probe.deadline,
                        "timeout in phase " + probe.phase + " notice=" + historyController.notice);
                switch (probe.phase) {
                case 0:
                    if (!probe.item("historyRangeDelete").enabled) break;
                    probe.openRange();
                    probe.phase++;
                    break;
                case 1:
                    if (probe.previewRange()) probe.phase++;
                    break;
                case 2: {
                    const label = probe.popup("historyScopedPreviewText");
                    if (!label) break;
                    require(label.text.includes("2020-01-01 00:00 UTC") && label.text.includes("excluded")
                            && label.text.includes("3 recorded events"), "range and count not shown");
                    require(!historyController.scopedJson.includes("token"), "token leaked to QML");
                    probe.popup("historyScopedCancel").clicked();
                    probe.phase++;
                    break;
                }
                case 3:
                    if (probe.popup("historyScopedConfirm") || historyController.busy) break;
                    historyController.confirmScoped();
                    probe.openRange();
                    probe.phase++;
                    break;
                case 4:
                    if (probe.previewRange()) probe.phase++;
                    break;
                case 5:
                    if (historyController.busy || probe.pageStack.currentItem.status?.generation !== "0000000000000002") break;
                    require(historyController.scopedJson === "", "obsolete preview reopened after invalidation");
                    historyController.confirmScoped();
                    probe.openRange();
                    probe.phase++;
                    break;
                case 6:
                    if (probe.previewRange()) probe.phase++;
                    break;
                case 7: {
                    const confirm = probe.popup("historyScopedConfirm");
                    if (!confirm || !confirm.enabled) break;
                    confirm.clicked();
                    probe.phase++;
                    break;
                }
                case 8:
                    if (historyController.busy || !historyController.notice.includes("before finishing")) break;
                    probe.item("historyShorterRetentionPreview").clicked();
                    probe.phase++;
                    break;
                case 9: {
                    const label = probe.popup("historyScopedPreviewText");
                    if (!label) break;
                    require(label.text.includes("Keep 7 days"), "retention target not shown");
                    probe.popup("historyScopedConfirm").clicked();
                    probe.phase++;
                    break;
                }
                case 10:
                    if (historyController.busy || !historyController.notice.includes("could not restart")) break;
                    require(probe.pageStack.currentItem.status.retentionDays === 7, "status did not refresh");
                    require(probe.item("historyContinueRetention").visible,
                            "an ambiguous removal hid the continuation check");
                    probe.openRange();
                    probe.phase++;
                    break;
                case 11:
                    if (probe.previewRange()) probe.phase++;
                    break;
                case 12:
                    if (!probe.popup("historyScopedConfirm")) break;
                    // Request status through a different controller, leaving
                    // this page's preview live until the socket closes.
                    connectionProbe.start();
                    connectionProbe.suspend();
                    probe.phase++;
                    break;
                case 13:
                    if (historyController.busy || probe.pageStack.currentItem.status?.generation !== "0000000000000005") break;
                    require(historyController.scopedJson === "", "preview crossed an authenticated reconnect");
                    require(!probe.popup("historyScopedConfirm"), "old confirmation stayed visible");
                    historyController.confirmScoped();
                    require(!historyController.busy, "stale confirmation issued a new request");
                    console.warn("SCOPED_COMPLETE");
                    Qt.quit();
                    break;
                }
            } catch (error) {
                console.warn("SCOPED_FAILED: " + error);
                Qt.quit();
            }
        }
    }
}
"#;
