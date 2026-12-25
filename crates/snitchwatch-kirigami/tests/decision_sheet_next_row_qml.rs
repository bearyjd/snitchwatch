//! The inspector reuses one decision sheet for every prompt. What was chosen
//! for one program must not carry over to the next, and a click meant for the
//! last prompt must not answer the one that takes its place.
//!
//! Same probe shape as `verdict_not_remembered_qml.rs`.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};

#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
#[path = "../src/key_repeat_test.rs"]
mod key_repeat;
use common::{capture_stderr, init_headless_qt_env};

const PROBE_URL: &str = "qrc:/decision_sheet_next_row_probe.qml";

#[test]
fn the_next_prompt_starts_fresh_and_briefly_unanswerable() {
    init_headless_qt_env();

    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    assert!(key_repeat::ffi::install_auto_repeat_keys());
    let root_ok = Arc::new(AtomicBool::new(false));

    let qml = r#"
import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import QtTest
import com.snitchwatch.shell

Controls.ApplicationWindow {
    id: probe
    visible: true
    width: 800
    height: 700

    property var submitted: []
    property var failures: []
    property int step: 0
    property int stalls: 0
    property bool stepping: false
    property string nextRow: ""

    QtObject {
        id: feedStub
        function submitVerdict(rowId, choice, scope, duration, bindable) {
            probe.submitted.push([rowId, choice, scope, duration].join(":"));
            // As the inspector does: the next prompt takes the answered one's place.
            if (probe.nextRow !== "") sheet.rowId = probe.nextRow;
            return true;
        }
    }

    ColumnLayout {
        anchors.fill: parent
        PendingDecisionSheet {
            id: sheet
            Layout.fillWidth: true
            armDelayMs: 200
            process: "app"
            host: "example.com"
            bindableProcessPath: true
            appBoundRules: true
            decideLater: true
            bridgeFeed: feedStub
        }
        MakeRuleSheet {
            id: make
            Layout.fillWidth: true
            bindableProcessPath: true
        }
    }

    TestCase { id: tc; name: "nextRow"; when: false }

    function check(ok, what) { if (!ok) probe.failures.push(what); }
    function find(item, matches) {
        if (matches(item)) return item;
        for (const child of item.children) {
            const hit = probe.find(child, matches);
            if (hit) return hit;
        }
        return null;
    }
    // Allow also names what it would send.
    function button(text) { return probe.find(sheet, it => String(it.text).startsWith(text) && it.clicked !== undefined); }
    function box(name) { return probe.find(make, it => it.objectName === name); }
    function menus() {
        return [sheet.scopeSelector, sheet.durationSelector, probe.box("makeRuleScope"), probe.box("makeRuleDuration")];
    }
    function answerable() { return ["Allow", "Deny", "Decide later"].map(t => probe.button(t).enabled).join(); }
    function choices() { return sheet.scopeSelector.currentValue + "/" + sheet.durationSelector.currentValue; }

    Timer {
        interval: 50
        running: true
        repeat: true
        onTriggered: {
            // Key presses run events, so a tick can arrive inside a step.
            if (probe.stepping) return;
            if (!probe.active) probe.requestActivate();
            if (!probe.active || (probe.step > 0 && !(sheet.armed && sheet.settled))) {
                if (++probe.stalls < 600) return;
                probe.failures.push("never ready for step " + probe.step);
            }
            probe.stalls = 0;
            probe.stepping = true;
            let done = true;
            try {
                const fresh = "this_host/" + Durations.defaultToken;
                const other = Durations.defaultToken === "forever" ? 0 : 3;
                if (probe.step === 0) {
                    sheet.rowId = "1:a";
                    probe.check(probe.answerable() === "false,false,false", "a new prompt is answerable at once");
                    done = false;
                } else if (probe.step === 1) {
                    probe.check(probe.answerable() === "true,true,true", "never answerable: " + probe.answerable());
                    sheet.scopeSelector.currentIndex = 2;
                    sheet.durationSelector.currentIndex = other;
                    // The same prompt refreshed: the owner's choice stays.
                    sheet.host = "www.example.com";
                    sheet.deadlineMs = Date.now() + 9000;
                    probe.check(probe.choices() === "any_host/" + Durations.all[other].token, "a refresh changed the choices: " + probe.choices());
                    probe.check(probe.answerable() === "true,true,true", "a refresh made it unanswerable");
                    probe.button("Allow").clicked();
                    probe.check(probe.submitted.length === 1, "not sent: " + JSON.stringify(probe.submitted));
                    // The next prompt takes its place while a menu is open:
                    // its highlighted entry must not become the new choice.
                    probe.menus().forEach(box => box.popup.open());
                    probe.check(probe.menus().every(box => box.popup.visible), "a menu did not open");
                    sheet.rowId = "1:b";
                    make.rowId = "1:w";
                    probe.check(!sheet.scopeSelector.enabled && !sheet.durationSelector.enabled,
                                "the next prompt's menus take keys at once");
                    probe.check(probe.choices() === fresh, "carried over: " + probe.choices());
                    probe.check(probe.answerable() === "false,false,false", "the next prompt is answerable at once");
                    done = false;
                } else if (probe.step === 2) {
                    probe.check(probe.answerable() === "true,true,true", "the next prompt is never answerable");
                    probe.check(probe.menus().every(box => !box.popup.visible), "a menu stayed open");
                    probe.check(sheet.scopeSelector.enabled && sheet.durationSelector.enabled, "menus never usable");
                    // By way of a program no rule can name (one duration).
                    sheet.durationSelector.currentIndex = other;
                    sheet.rowId = "1:c";
                    sheet.bindableProcessPath = false;
                    probe.check(probe.choices() === "this_host/this_time", "unbindable: " + probe.choices());
                    sheet.rowId = "1:d";
                    sheet.bindableProcessPath = true;
                    probe.check(probe.choices() === fresh, "after an unbindable one: " + probe.choices());

                    make.rowId = "1:x";
                    probe.box("makeRuleScope").currentIndex = 2;
                    probe.box("makeRuleDuration").currentIndex = other === 0 ? 0 : 2;
                    const first = probe.box("makeRuleDuration").currentValue;
                    make.rowId = "1:y";
                    probe.check(probe.box("makeRuleScope").currentValue === "this_host", "Make a rule kept the scope");
                    probe.check(probe.box("makeRuleDuration").currentValue !== first, "Make a rule kept the duration " + first);

                    sheet.rowId = "1:held";
                    done = false;
                } else if (probe.step === 3) {
                    // Space held on Allow: its repeats answer nothing, and its
                    // release answers this prompt only.
                    probe.submitted = [];
                    probe.nextRow = "1:after";
                    probe.button("Allow").forceActiveFocus();
                    tc.keyPress(Qt.Key_Space);
                    for (let i = 0; i < 3; ++i) {
                        tc.keyRelease(Qt.Key_Space, Qt.GroupSwitchModifier);
                        tc.keyPress(Qt.Key_Space, Qt.GroupSwitchModifier);
                    }
                    probe.check(probe.submitted.length === 0, "a held Space answered: " + JSON.stringify(probe.submitted));
                    tc.keyRelease(Qt.Key_Space);
                    probe.check(probe.submitted.length === 1 && sheet.rowId === "1:after",
                                "the release did not answer once: " + JSON.stringify(probe.submitted));
                    done = false;
                } else if (probe.step === 4) {
                    // The focus did not come back to Allow with the buttons.
                    probe.check(!probe.button("Allow").activeFocus, "Allow has the focus on the next prompt");
                    tc.keyClick(Qt.Key_Space);
                    probe.check(probe.submitted.length === 1, "Space answered the next prompt: " + JSON.stringify(probe.submitted));
                    for (const name of ["Deny", "Decide later"]) {
                        probe.button(name).forceActiveFocus();
                        sheet.rowId = "1:" + name;
                        probe.check(!probe.button(name).focus, name + " kept the focus");
                        sheet.armed = true;
                    }
                }
                probe.step += 1;
            } catch (e) {
                probe.failures.push(String(e));
            }
            probe.stepping = false;
            if (done || probe.failures.length > 0) {
                Qt.quit();
                if (probe.failures.length > 0)
                    throw new Error("next-row probe: " + probe.failures.join("; "));
            }
        }
    }
}
"#;

    let guard = engine.as_mut().map(|engine| {
        let root_ok = root_ok.clone();
        engine.on_object_created(move |_engine, obj, _url| {
            // SAFETY: pointer only tested for null, never dereferenced.
            root_ok.store(!obj.is_null(), Ordering::SeqCst);
        })
    });

    let captured = capture_stderr(|| {
        if let Some(engine) = engine.as_mut() {
            engine.load_data(&QByteArray::from(qml), &QUrl::from(PROBE_URL));
        }
        if root_ok.load(Ordering::SeqCst) {
            if let Some(app) = app.as_mut() {
                app.exec();
            }
        }
    });
    drop(guard);

    assert!(
        root_ok.load(Ordering::SeqCst),
        "next-row probe failed to load (QML parse error)"
    );
    let bad_lines: Vec<&str> = captured
        .lines()
        .filter(|line| line.contains(PROBE_URL))
        .collect();
    assert!(
        bad_lines.is_empty(),
        "next-row probe reported errors:\n{}",
        bad_lines.join("\n")
    );
}
