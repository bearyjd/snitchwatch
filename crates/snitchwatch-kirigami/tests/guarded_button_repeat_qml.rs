//! A held key must not press a GuardedButton, GuardedToolButton or
//! GuardedMenuItem: Qt clicks on Space, and some platform themes also on
//! Return, Enter or Select.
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
import QtQuick.Controls as Controls
import QtTest
import com.snitchwatch.shell

Window {
    id: probe
    visible: true
    width: 400
    height: 700
    property int clicks: 0
    property int passed: 0
    Item {
        anchors.fill: parent
        Keys.onPressed: probe.passed++
        Keys.onReleased: probe.passed++
        Column {
            GuardedButton { id: plain; text: "Plain"; onClicked: probe.clicks++ }
            GuardedButton { id: returning; text: "Return"; returnActivates: true; onClicked: probe.clicks++ }
            GuardedToolButton { id: tool; text: "Tool"; onClicked: probe.clicks++ }
            // The inspector's "Make a rule" answers.
            MakeRuleSheet {
                id: sheet
                width: parent.width
                rowId: "a"
                bindableProcessPath: true
                controller: QtObject {
                    property bool busy: false
                    property string rowId: ""
                    property string statusText: ""
                    function begin(id) { probe.clicks++; return ""; }
                }
            }
        }
        Controls.Menu {
            id: menu
            popupType: Controls.Popup.Item
            GuardedMenuItem { id: entry; text: "Item"; onTriggered: probe.clicks++ }
        }
    }
    // The header rule button's own menus.
    RuleButton { id: rule; y: 500 }
    function prepare(button) {
        if (button === entry) menu.open();
        for (const m of [rule.chooseMenu, rule.removeMenu])
            for (let i = 0; i < m.count; ++i)
                if (m.itemAt(i) === button) m.popup();
        button.forceActiveFocus();
    }
    function done(button) {
        if (button === entry) menu.close();
        rule.closeMenus();
    }
    TestCase { id: tc; name: "repeat"; when: false }
    function find(item, text) {
        if (item.text === text && item.clicked !== undefined) return item;
        for (const child of item.children) {
            const found = probe.find(child, text);
            if (found) return found;
        }
        return null;
    }
    Timer {
        interval: 10
        running: true
        repeat: true
        onTriggered: {
            if (!probe.active) { probe.requestActivate(); return; }
            stop();
            sheet.form.visible = true;
            const allow = probe.find(sheet.form, "Allow"), deny = probe.find(sheet.form, "Deny");
            // A press on a rule answer held while the inspector moves to
            // another connection answers neither.
            probe.clicks = 0;
            tc.mousePress(allow);
            if (!allow.down) console.warn("REPEAT_FAILURE the press did not reach Allow");
            sheet.rowId = "b";
            tc.mouseRelease(allow);
            if (probe.clicks !== 0) console.warn("REPEAT_FAILURE a held press answered another connection");
            sheet.rowId = "a";
            sheet.form.visible = true;
            const ruleItems = [rule.chooseMenu.itemAt(0), rule.chooseMenu.itemAt(1), rule.removeMenu.itemAt(0)];
            for (const item of ruleItems) item.triggered.connect(() => probe.clicks++);
            for (const button of [plain, returning, tool, entry, allow, deny, ...ruleItems]) {
                for (const key of ["Space", "Return", "Enter", "Select"]) {
                    probe.prepare(button);
                    if (!button.activeFocus) console.warn("REPEAT_FAILURE " + button.text + " has no focus");
                    probe.clicks = 0;
                    probe.passed = 0;
                    for (let i = 0; i < 3; ++i) {
                        tc.keyPress(Qt["Key_" + key], Qt.GroupSwitchModifier);
                        tc.keyRelease(Qt["Key_" + key], Qt.GroupSwitchModifier);
                    }
                    if (probe.clicks !== 0 || probe.passed !== 0)
                        console.warn("REPEAT_FAILURE " + button.text + " " + key + ": clicks "
                                     + probe.clicks + ", passed on " + probe.passed);
                    probe.done(button);
                }
                // A key pressed elsewhere and let go here clicks nothing.
                probe.prepare(button);
                for (const key of ["Space", "Return", "Enter", "Select"]) {
                    probe.clicks = 0;
                    tc.keyRelease(Qt["Key_" + key]);
                    if (probe.clicks !== 0)
                        console.warn("REPEAT_FAILURE " + button.text + " " + key + " release only: clicks "
                                     + probe.clicks);
                }
                // A fresh press still clicks, once.
                probe.prepare(button);
                probe.clicks = 0;
                tc.keyClick(Qt.Key_Space);
                if (probe.clicks !== 1) console.warn("REPEAT_FAILURE " + button.text + ": Space clicks " + probe.clicks);
                probe.done(button);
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
