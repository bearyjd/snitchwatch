//! Saved searches use the real HistoryController and an authenticated socket.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::UnixListener;
use tokio_tungstenite::tungstenite::Message;

#[allow(unused_imports)]
use snitchwatch_kirigami::history_controller as _;

mod common;

const TOKEN: &str = "saved-investigation-test-token";
const GENERATION: &str = "0000000000000001";

async fn serve(listener: UnixListener, queries: Arc<Mutex<Vec<Value>>>) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
    assert!(matches!(ws.next().await, Some(Ok(Message::Text(t))) if t == TOKEN));
    ws.send(Message::Text(
        json!({"action":"authenticated","capabilities":["historyV1","historyFilterV1"]})
            .to_string(),
    ))
    .await
    .unwrap();
    while let Some(Ok(Message::Text(message))) = ws.next().await {
        let request: Value = serde_json::from_str(&message).unwrap();
        let id = &request["requestId"];
        let reply = match request["action"].as_str().unwrap() {
            "requestSnapshot" => continue,
            "historyStatus" => json!({
                "action":"historyResult","outcome":"status","requestId":id,
                "status":{"generation":GENERATION,"enabled":true,"recording":true,
                    "retentionDays":14,"budgetMib":32,"consent":null,"databasePath":null,"health":"ready"}
            }),
            "historyQuery" => {
                let reply = json!({
                    "action":"historyResult","outcome":"page","requestId":id,
                    "page":{"generation":GENERATION,"at_head":true,"events":[],"coverage":[],
                        "gaps":[],"window_lo_ms":0,"window_hi_ms":1,"end":"OldestRecorded","next_cursor":null}
                });
                queries.lock().unwrap().push(request);
                reply
            }
            action => panic!("unexpected request: {action}"),
        };
        ws.send(Message::Text(reply.to_string())).await.unwrap();
    }
}

#[test]
fn save_recreate_reopen_once_and_remove_on_an_older_bridge() {
    common::init_headless_qt_env();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("bridge.sock");
    let token = dir.path().join("token");
    std::fs::write(&token, TOKEN).unwrap();
    std::env::set_var("XDG_RUNTIME_DIR", dir.path());
    std::env::set_var("XDG_CONFIG_HOME", dir.path());
    std::env::set_var("SNITCHWATCH_WS_SOCKET", &socket);
    std::env::set_var("SNITCHWATCH_WS_TOKEN_PATH", &token);
    let queries = Arc::new(Mutex::new(Vec::new()));
    let listener = runtime.block_on(async { UnixListener::bind(&socket).unwrap() });
    let fixture = runtime.spawn(serve(listener, queries.clone()));
    snitchwatch_kirigami::bridge_runtime::ensure_started();
    let deadline = Instant::now() + Duration::from_secs(8);
    while !snitchwatch_kirigami::bridge_runtime::handles().is_some_and(|h| h.is_connected()) {
        assert!(Instant::now() < deadline, "fixture did not authenticate");
        std::thread::sleep(Duration::from_millis(5));
    }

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
            &QUrl::from("qrc:/saved_investigations_probe.qml"),
        );
        if loaded.load(Ordering::SeqCst) {
            app.as_mut().unwrap().exec();
        }
    });
    drop(guard);
    fixture.abort();
    assert!(loaded.load(Ordering::SeqCst), "{captured}");
    assert!(captured.contains("SAVED_INVESTIGATIONS_OK"), "{captured}");
    let queries = queries.lock().unwrap();
    let scoped: Vec<_> = queries
        .iter()
        .filter(|request| request.get("filter").is_some())
        .collect();
    assert_eq!(scoped.len(), 1, "{queries:?}");
    assert_eq!(
        scoped[0]["range"],
        json!({"fromMs": 1720000000000_i64, "toMs": 1720000060000_i64})
    );
}

const PROBE: &str = r#"
import QtQuick
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ApplicationWindow {
    id: root
    width: 900; height: 720; visible: true
    property int phase: 0
    property real verifyAfter
    readonly property real deadline: Date.now() + 12000
    pageStack.initialPage: Kirigami.Page {
        Loader {
            id: loader
            anchors.fill: parent
            sourceComponent: Component {
                HistoryPage {
                    controller: HistoryController {}
                }
            }
        }
    }

    function find(item, name) {
        if (item.objectName === name) return item;
        for (const child of item.children || []) {
            const found = find(child, name);
            if (found) return found;
        }
        return null;
    }
    function fail(message) {
        console.warn("SAVED_INVESTIGATIONS_ERROR " + message);
        Qt.quit();
    }
    Timer {
        interval: 40; running: true; repeat: true
        onTriggered: {
            try {
                if (Date.now() >= root.deadline) {
                    root.fail("timed out in phase " + root.phase);
                    return;
                }
                const page = loader.item;
                if (!page || !page.status || page.controller.busy)
                    return;
                const panel = root.find(page, "savedInvestigations");
                if (root.phase === 0) {
                    if (!panel.canSearch) return;
                    root.find(panel, "savedInvestigationsToggle").click();
                    if (panel.entries.length !== 0)
                        throw new Error("a fresh settings directory was not empty");
                    panel.searchBar.showSaved({query:"host:example.test", range:"custom",
                        fromMs:1720000000000, toMs:1720000060000});
                    root.find(panel, "savedInvestigationName").text = "Example investigation";
                    root.find(panel, "saveInvestigation").click();
                    if (panel.entries.length !== 1)
                        throw new Error(panel.notice || "save failed");
                    root.phase = 1;
                    loader.active = false;
                    Qt.callLater(() => loader.active = true);
                    return;
                }
                if (root.phase === 1) {
                    if (!panel.canSearch) return;
                    root.find(panel, "savedInvestigationsToggle").click();
                    if (panel.entries.length !== 1 || panel.entries[0].name !== "Example investigation")
                        throw new Error("reload did not read the saved search");
                    root.find(panel, "openInvestigation").click();
                    if (panel.searchBar.query !== "host:example.test"
                            || panel.searchBar.rangeName !== "custom"
                            || panel.searchBar.rangeFromMs !== 1720000000000)
                        throw new Error(panel.notice || "reopen did not restore controls");
                    root.phase = 2;
                    root.verifyAfter = Date.now() + 450;
                    return;
                }
                if (Date.now() < root.verifyAfter) return;
                // Simulate a bridge that still offers History but omits the
                // filter capability. Existing local data remains manageable.
                page.controller.filterAvailable = false;
                if (root.find(panel, "openInvestigation").enabled)
                    throw new Error("unfiltered bridge offered to reopen the search");
                root.find(panel, "removeInvestigation").click();
                if (panel.entries.length !== 0)
                    throw new Error(panel.notice || "remove failed");
                console.warn("SAVED_INVESTIGATIONS_OK");
                Qt.quit();
            } catch (error) {
                root.fail(String(error));
            }
        }
    }
}
"#;
