//! A held key must not press a GuardedButton: Qt clicks on Space, and some
//! platform themes also on Return, Enter or Select.
use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
#[path = "../src/key_repeat_test.rs"]
mod key_repeat;

const PROBE_URL: &str = "qrc:/guarded_button_repeat_probe.qml";

#[test]
fn a_repeated_click_key_is_dropped() {
    common::init_headless_qt_env();
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    assert!(key_repeat::ffi::install_auto_repeat_keys());
    let qml = r#"
import QtQuick
import QtQuick.Window
import QtTest
import com.snitchwatch.shell

Window {
    id: probe
    visible: true
    width: 400
    height: 200
    property int clicks: 0
    property int passed: 0
    Item {
        anchors.fill: parent
        Keys.onPressed: probe.passed++
        Keys.onReleased: probe.passed++
        Column {
            GuardedButton { id: plain; text: "Plain"; onClicked: probe.clicks++ }
            GuardedButton { id: returning; text: "Return"; returnActivates: true; onClicked: probe.clicks++ }
        }
    }
    TestCase { id: tc; name: "repeat"; when: false }
    Timer {
        interval: 10
        running: true
        repeat: true
        onTriggered: {
            if (!probe.active) { probe.requestActivate(); return; }
            stop();
            for (const button of [plain, returning]) {
                for (const key of ["Space", "Return", "Enter", "Select"]) {
                    button.forceActiveFocus();
                    probe.clicks = 0;
                    probe.passed = 0;
                    for (let i = 0; i < 3; ++i) {
                        tc.keyPress(Qt["Key_" + key], Qt.GroupSwitchModifier);
                        tc.keyRelease(Qt["Key_" + key], Qt.GroupSwitchModifier);
                    }
                    if (probe.clicks !== 0 || probe.passed !== 0)
                        console.warn("REPEAT_FAILURE " + button.text + " " + key + ": clicks "
                                     + probe.clicks + ", passed on " + probe.passed);
                }
                // A fresh press still clicks, once.
                probe.clicks = 0;
                tc.keyClick(Qt.Key_Space);
                if (probe.clicks !== 1) console.warn("REPEAT_FAILURE " + button.text + ": Space clicks " + probe.clicks);
            }
            console.warn("REPEAT_DONE");
            Qt.quit();
        }
    }
}
"#;
    let captured = common::capture_stderr(|| {
        engine
            .pin_mut()
            .load_data(&QByteArray::from(qml), &QUrl::from(PROBE_URL));
        app.as_mut().expect("QGuiApplication").exec();
    });
    println!("{captured}");
    let bad: Vec<_> = captured
        .lines()
        .filter(|line| !line.contains("REPEAT_DONE") && line.contains("qml"))
        .collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert!(
        captured.contains("REPEAT_DONE"),
        "did not finish: {captured}"
    );
}
