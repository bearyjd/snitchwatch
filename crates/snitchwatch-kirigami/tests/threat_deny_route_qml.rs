//! `main.qml`'s own wiring: a Deny on a finding reaches the rule editor.
//! (A file of its own: one Qt application per test process.)

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

const ROUTE_URL: &str = "qrc:/threat_deny_route_probe.qml";

/// The real line from `main.qml` (`THREAT_PAGE_LINE`) inside a window with the
/// same ids: clicking Deny on a finding goes through the page's signal, the
/// window's route and the Rules page to an open editor, and sends nothing.
const ROUTE: &str = r#"
import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ApplicationWindow {
    id: root
    width: 900; height: 900; visible: true
    pageStack.initialPage: Kirigami.Page { title: "Connections" }
    ThreatFeedsController { id: threatFeedsController }
    RulesModel { id: rulesModel }
    StackNav { id: nav; stack: root.pageStack }
    Component {
        id: rulesPageComponent
        RulesPage { model: rulesModel }
    }
    Component {
        id: threatFeedsPageComponent
        THREAT_PAGE_LINE
    }
    function find(item, name) {
        if (item.objectName === name) return item;
        for (const child of item.children) {
            const found = find(child, name);
            if (found) return found;
        }
        return null;
    }
    function need(cond, message) { if (!cond) throw new Error(message); }

    Timer {
        interval: 400
        running: true
        onTriggered: {
            try {
                const page = nav.replaceMain(threatFeedsPageComponent);
                threatFeedsController.available = true;
                threatFeedsController.statusJson = JSON.stringify({enabled:true, persistent:true,
                    consentTextId:"threat-feeds-v1", refreshIntervalSecs:21600, feeds:[]});
                threatFeedsController.findingsJson = JSON.stringify({cap:200, findings:[{id:1,
                    feedId:"a", feedName:"Feed A", matchedEntry:"203.0.113.0/24",
                    listUpdatedMs:1700000000000, firstSeenMs:1700000001000, lastSeenMs:1700000002000,
                    count:1, connection:{process:"curl", processPath:"/usr/bin/curl",
                    dstIp:"203.0.113.77", dstHost:"", dstPort:443, protocol:"tcp", action:""},
                    choices:{address:"203.0.113.77", network:"", networkText:""}}]});
                root.need(root.find(page, "threatFeedsDenyAddress").visible, "no deny button");
                root.find(page, "threatFeedsDenyAddress").clicked();
                const rules = root.pageStack.currentItem;
                root.need(rules.title === "Rules", "went to " + rules.title);
                const sheet = rules.ruleEditor;
                root.need(sheet.visible, "the editor did not open");
                root.need(sheet.draft.conditions.length === 1
                    && sheet.draft.conditions[0].operand === "dest.ip"
                    && sheet.draft.conditions[0].value === "203.0.113.77", JSON.stringify(sheet.draft));
                root.need(sheet.draft.action === "deny", "action " + sheet.draft.action);
                root.need(!sheet.controller.busy && sheet.controller.statusText === "", "something was sent");
                console.warn("THREAT_ROUTE_COMPLETE");
            } catch (error) {
                console.warn("THREAT_ROUTE_FAILED " + error);
            } finally { Qt.quit(); }
        }
    }
}
"#;

#[test]
fn main_qml_routes_a_deny_to_the_rule_editor() {
    let main = include_str!("../qml/main.qml");
    let line = main
        .lines()
        .find(|line| line.trim_start().starts_with("ThreatFeedsPage {"))
        .expect("main.qml creates the Threat Feeds page")
        .trim();
    assert!(line.contains("openDenyDestination"), "{line}");
    assert!(
        !line.contains("submit") && !line.contains("addRule"),
        "{line}"
    );
    let probe = ROUTE.replace("THREAT_PAGE_LINE", line);

    init_headless_qt_env();
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let loaded = Arc::new(AtomicBool::new(false));
    let guard = engine.as_mut().map(|engine| {
        let loaded = loaded.clone();
        engine.on_object_created(move |_, object, _| {
            loaded.store(!object.is_null(), Ordering::SeqCst);
        })
    });
    let captured = capture_stderr(|| {
        if let Some(engine) = engine.as_mut() {
            engine.load_data(&QByteArray::from(probe.as_str()), &QUrl::from(ROUTE_URL));
        }
        if loaded.load(Ordering::SeqCst) {
            if let Some(app) = app.as_mut() {
                app.exec();
            }
        }
    });
    drop(guard);
    assert!(loaded.load(Ordering::SeqCst), "{captured}");
    assert!(captured.contains("THREAT_ROUTE_COMPLETE"), "{captured}");
    assert!(!captured.contains("THREAT_ROUTE_FAILED"), "{captured}");
}
