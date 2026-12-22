//! Tray-controlled Gaming Mode changes prompt presentation, never verdicts.
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::gaming_session as _;

mod common;

#[test]
fn the_tray_controls_gaming_and_reviewing_one_prompt_does_not_release_the_queue() {
    common::init_headless_qt_env();
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let loaded = Arc::new(AtomicBool::new(false));
    let observer = engine.as_mut().map(|engine| {
        let loaded = loaded.clone();
        engine.on_object_created(move |_, object, _| {
            loaded.store(!object.is_null(), Ordering::SeqCst);
        })
    });
    let text = common::capture_stderr(|| {
        engine.as_mut().unwrap().load_data(
            &QByteArray::from(PROBE),
            &QUrl::from("qrc:/gaming_mode_probe.qml"),
        );
        if loaded.load(Ordering::SeqCst) {
            app.as_mut().unwrap().exec();
        }
    });
    drop(observer);
    assert!(loaded.load(Ordering::SeqCst), "{text}");
    assert!(text.contains("GAMING_MODE_OK"), "{text}");
    assert!(
        !text.contains("TypeError") && !text.contains("Binding loop"),
        "{text}"
    );
}

const PROBE: &str = r#"
import QtQuick
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ApplicationWindow {
    id: root
    width: 800; height: 560; visible: true
    property int phase: 0
    readonly property real deadline: Date.now() + 30000

    function raiseAndActivate() { show(); requestActivate(); }
    function ensure(ok, message) { if (!ok) throw new Error(message); }
    function menuItem(name) { return tray.items.find(item => item.objectName === name); }
    function child(item, name) {
        if (item.objectName === name) return item;
        for (const sub of item.children || []) {
            const found = child(sub, name);
            if (found) return found;
        }
        return null;
    }
    function row(id, started) {
        return { id: id, process: "test", processPath: "/usr/bin/test",
            dstHost: "example.test", dstIp: "192.0.2.1", dstPort: 443, protocol: "tcp",
            direction: "outgoing", action: null, bytesSent: 0, bytesReceived: 0,
            startedAtMs: started, answerDeadlineMs: root.deadline };
    }
    function post(action, rows) {
        model.applyServerMessageJson(JSON.stringify({action: action, rows: rows}));
    }

    QtObject {
        id: preferences
        property string defaultDuration: "forever"
        property string silentMode: "off"
    }
    QtObject {
        id: feed
        property int verdicts: 0
        property bool ok: true
        property string state: ""
        function setSilentState(mode) { state = mode; }
        function appBoundRulesFor() { return true; }
        function submitVerdict() { ++verdicts; return true; }
    }
    ConnectionsModel { id: model }
    AlertHost { id: host; settings: preferences; bridgeFeed: feed; model: model }
    TrayController { id: trayController }
    TrayMenu { id: tray; controller: trayController; window: root; gamingHost: host }

    Timer {
        interval: 60
        running: true
        repeat: true
        onTriggered: {
            try {
                if (root.phase === 0) {
                    root.ensure(!host.gamingQuiet, "session started without opting in");
                    root.post("insertConnectionRows", [root.row("42", 1)]);
                    root.ensure(host.alert.shown, "normal pending alert was hidden");
                    root.menuItem("trayGamingMode").triggered();
                    root.phase = 1;
                    return;
                }
                if (root.phase === 1) {
                    root.ensure(host.gamingDialog.visible, "tray did not open Gaming Mode dialog");
                    root.child(host.gamingDialog.footer, "gamingStart").click();
                    root.ensure(host.gamingQuiet && !host.alert.shown && host.gamingDialog.seconds > 0,
                        "starting did not hide the prompt and start a countdown");
                    root.ensure(model.pendingCount === 1 && host.alert.deadlineMs === root.deadline,
                        "starting changed pending availability or deadline");
                    host.gamingDialog.close();
                    const review = root.menuItem("trayReviewGamingPrompt");
                    root.ensure(review.enabled, "tray could not review an unanswered prompt");
                    review.triggered();
                    root.ensure(host.alert.shown && host.alert.rowId === "42", "tray did not reveal the waiting row");
                    feed.ok = false;
                    root.ensure(host.gamingQuiet && !review.enabled && !host.alert.shown,
                        "disconnect left a manual prompt visible or ended Gaming Mode");
                    feed.ok = true;
                    root.ensure(review.enabled && !host.alert.shown,
                        "reconnect made a prompt open automatically");
                    review.triggered();
                    host.alert.close();
                    root.ensure(!host.alert.shown && review.enabled, "dismissing a waiting row disabled review");
                    review.triggered();
                    root.ensure(host.alert.shown, "tray did not reopen a dismissed row");
                    host.alert.armed = true;
                    root.ensure(host.alert.answer("deny") && feed.verdicts === 1, "explicit verdict did not queue");
                    root.ensure(!host.alert.shown && !review.enabled, "submitted row still offered review");
                    host.reviewGamingPrompt();
                    root.ensure(!host.alert.shown, "a second tray review reopened a submitted row");
                    root.post("insertConnectionRows", [root.row("43", 2)]);
                    const resolved = root.row("42", 1);
                    resolved.action = "allow";
                    root.post("updateConnectionRows", [resolved]);
                    root.ensure(!host.alert.shown && host.alert.rowId === "43",
                        "the next prompt appeared without another explicit review");
                    // The model can lose its current pending view while the
                    // presentation timer continues independently of the bridge.
                    const gone = root.row("43", 2);
                    gone.action = "deny";
                    root.post("updateConnectionRows", [gone]);
                    root.ensure(host.gamingQuiet && !review.enabled, "loss of waiting rows stopped the timer");
                    root.post("insertConnectionRows", [root.row("44", 3)]);
                    root.ensure(!host.alert.shown, "a later prompt bypassed Gaming Mode");
                    root.menuItem("trayGamingMode").triggered();
                    root.phase = 2;
                    return;
                }
                root.child(host.gamingDialog.footer, "gamingStop").click();
                root.ensure(!host.gamingQuiet && host.alert.shown && host.alert.rowId === "44",
                    "early stop did not restore ordinary prompt presentation");
                root.ensure(feed.verdicts === 1 && feed.state === "off",
                    "Gaming Mode touched verdicts or Silent Mode");
                console.warn("GAMING_MODE_OK");
                Qt.quit();
            } catch (error) {
                console.warn("GAMING_MODE_ERROR " + error);
                Qt.quit();
            }
        }
    }
}
"#;
