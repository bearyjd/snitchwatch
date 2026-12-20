//! The History controller's server-search surface (H03-3b) as QML sees it:
//! the properties exist, and on a session without `historyFilterV1` (here: no
//! session at all) `setSearch` does nothing, so the page keeps its own
//! client-side filtering.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

#[test]
fn set_search_is_a_no_op_without_the_filter_capability() {
    init_headless_qt_env();
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let loaded = Arc::new(AtomicBool::new(false));
    let qml = r#"
import QtQuick
import com.snitchwatch.shell

Item {
    HistoryController { id: controller }
    Timer {
        interval: 50
        running: true
        onTriggered: {
            try {
                if (controller.filterAvailable !== false)
                    throw new Error("filterAvailable must start false");
                if (controller.searchJson !== "")
                    throw new Error("searchJson must start empty");
                controller.setSearch("app:firefox", "hour", 0, 0);
                controller.setSearch("host:example.org", "custom", 1, 2);
                if (controller.searchJson !== "" || controller.busy || controller.pageJson !== "")
                    throw new Error("Without historyFilterV1 setSearch must change nothing");
                console.warn("SEARCH_COMPLETE");
            } catch (error) {
                console.warn("SEARCH_FAILED: " + error);
            } finally { Qt.quit(); }
        }
    }
}
"#;
    let guard = engine.as_mut().map(|engine| {
        let loaded = loaded.clone();
        engine.on_object_created(move |_, object, _| {
            loaded.store(!object.is_null(), Ordering::SeqCst);
        })
    });
    let captured = capture_stderr(|| {
        if let Some(engine) = engine.as_mut() {
            engine.load_data(
                &QByteArray::from(qml),
                &QUrl::from("qrc:/history_search_probe.qml"),
            );
        }
        if loaded.load(Ordering::SeqCst) {
            if let Some(app) = app.as_mut() {
                app.exec();
            }
        }
    });
    drop(guard);

    assert!(loaded.load(Ordering::SeqCst), "{captured}");
    assert!(captured.contains("SEARCH_COMPLETE"), "{captured}");
    assert!(!captured.contains("SEARCH_FAILED"), "{captured}");
    assert!(!captured.contains("TypeError"), "{captured}");
}
