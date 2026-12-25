//! A key, click or touch on `PromptSlotBanner.qml` answers only the prompt
//! drawn when it began, though the next holder takes over while it is down.
//!
//! Qt's buttons click on Space and Select, and on Return and Enter under some
//! platform themes. Under Basic those two never click, so for them the probe
//! also asks that an auto-repeat stays on the button.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};

#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
#[path = "../src/key_repeat_test.rs"]
mod key_repeat;
use common::{capture_stderr, init_headless_qt_env};

const PROBE_URL: &str = "qrc:/prompt_banner_held_key_probe.qml";
const DONE_MARKER: &str = "PROMPT_BANNER_HELD_KEY_DONE";

#[test]
fn a_press_answers_only_the_prompt_it_began_on() {
    init_headless_qt_env();

    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    assert!(key_repeat::ffi::install_auto_repeat_keys());
    let root_ok = Arc::new(AtomicBool::new(false));

    let qml = r#"
import QtQuick
import QtQuick.Controls as Controls
import QtTest
import com.snitchwatch.shell

Controls.ApplicationWindow {
    id: probe
    visible: true
    width: 900
    height: 600

    property var sent: []
    property var failures: []
    property var steps: []
    property int step: 0
    property int stalls: 0
    property bool stepping: false
    property bool slotReleased: false
    property bool laterOffered: true
    property int reviews: 0
    property var bubbled: []
    readonly property var verdicts: ({ "Allow (Forever)": "allow", "Deny": "deny", "Decide later": "later" })

    // What a holder's answer on `name` sends.
    function answerTo(name) { return JSON.stringify([statusStub.rowId + ":" + probe.verdicts[name]]); }
    // The key events no answer took.
    function record(what, event) {
        probe.bubbled = probe.bubbled.concat([what + (event.isAutoRepeat ? " repeat" : "")]);
    }

    // The next holder takes over as soon as one is answered.
    function answered(what) {
        probe.sent = probe.sent.concat([what]);
        if (probe.slotReleased) statusStub.held = false;
        probe.nextHolder();
        statusStub.held = true;
    }
    // A new pending row each time, so no holder is one already answered.
    property int holders: 0
    function nextHolder() {
        const id = "1:" + (++probe.holders);
        connModel.applyServerMessageJson(JSON.stringify({ action: "insertConnectionRows", rows: [probe.row(id)] }));
        statusStub.rowId = id;
    }

    QtObject {
        id: statusStub
        property bool supported: true
        property bool held: true
        property string rowId: ""
        property string text: "app has been waiting for your answer for 12 s."
    }
    QtObject {
        id: feedStub
        property bool ok: true
        function appBoundRulesFor(rowId) { return true; }
        function submitVerdict(rowId, choice, scope, duration, bindable) {
            probe.answered(rowId + ":" + choice);
            return true;
        }
        function decideLaterFor(rowId) { return probe.laterOffered; }
        function decideLater(rowId) { probe.answered(rowId + ":later"); return true; }
    }
    ConnectionsModel { id: connModel }

    Column {
        width: parent.width
        Keys.onPressed: event => probe.record("press", event)
        Keys.onReleased: event => probe.record("release", event)
        Controls.Button { id: start; text: "Start here" }
        PromptSlotBanner {
            id: banner
            width: parent.width
            status: statusStub
            model: connModel
            bridgeFeed: feedStub
            armDelayMs: 100
            onReviewRequested: probe.reviews += 1
        }
    }
    TestCase { id: tc; name: "heldKey"; when: false }

    function row(id) {
        return { id: id, process: "app", processPath: "/usr/bin/app", dstHost: "example.com",
                 dstIp: "1.1.1.1", dstPort: 443, protocol: "tcp", direction: "outgoing",
                 action: null, bytesSent: 0, bytesReceived: 0, startedAtMs: 1 };
    }
    function check(ok, what) { if (!ok) probe.failures.push(what); }
    function find(item, matches) {
        if (matches(item)) return item;
        for (const child of item.children) {
            const hit = probe.find(child, matches);
            if (hit) return hit;
        }
        return null;
    }
    function button(text) {
        return probe.find(banner, it => it.text === text && it.clicked !== undefined && it.visible);
    }
    function ready(name) {
        const b = probe.button(name);
        return banner.armed && b !== null && b.enabled && b.width > 0;
    }
    function press(key) { tc.keyPress(key); }
    function repeat(key) {
        for (let i = 0; i < 3; ++i) {
            tc.keyRelease(key, Qt.GroupSwitchModifier);
            tc.keyPress(key, Qt.GroupSwitchModifier);
        }
    }
    function tabTo(name) {
        start.forceActiveFocus();
        for (let i = 0; i < 12; ++i) {
            tc.keyClick(Qt.Key_Tab);
            if (probe.activeFocusItem === probe.button(name)) return true;
        }
        return false;
    }

    function held(name, key, keyName, released) {
        const what = keyName + " held on " + name + (released ? ", slot released between holders" : "");
        probe.steps.push({ name: name, run: () => {
            probe.slotReleased = released;
            probe.sent = [];
            probe.button(name).forceActiveFocus();
            probe.press(key);
            probe.repeat(key);
        } });
        for (let i = 0; i < 3; ++i) probe.steps.push({ name: name, run: () => probe.repeat(key) });
        probe.steps.push({ name: name, run: () => {
            probe.check(probe.sent.length === 0, what + " answered before its release: " + JSON.stringify(probe.sent));
            const expected = probe.answerTo(name);
            tc.keyRelease(key);
            probe.check(JSON.stringify(probe.sent) === expected, what + " answered " + JSON.stringify(probe.sent)
                        + ", not " + expected);
            probe.sent = [];
        } });
        probe.steps.push({ name: name, run: () => {
            probe.check(!probe.button(name).focus, what + ": the focus came back");
            tc.keyClick(key);
            probe.check(probe.sent.length === 0, what + ": a later press answered " + JSON.stringify(probe.sent));
            // The keyboard still gets there, and a fresh press answers once.
            probe.check(probe.tabTo(name), what + ": Tab does not reach it");
            const expected = probe.answerTo(name);
            tc.keyClick(key);
            probe.check(JSON.stringify(probe.sent) === expected, what + ": a fresh press sent "
                        + JSON.stringify(probe.sent) + ", not " + expected);
        } });
    }
    // Return and Enter: no answer, and no repeat gets past the button.
    function inert(name, key, keyName) {
        probe.steps.push({ name: name, run: () => {
            probe.sent = [];
            probe.button(name).forceActiveFocus();
            probe.bubbled = [];
            probe.press(key);
            probe.repeat(key);
        } });
        probe.steps.push({ name: name, run: () => {
            probe.repeat(key);
            probe.check(probe.button(name).activeFocus, keyName + " on " + name + ": the button lost the focus");
            // The fresh press shows the recorder hears what the button leaves.
            probe.check(JSON.stringify(probe.bubbled) === '["press"]',
                        keyName + " held on " + name + " passed on " + JSON.stringify(probe.bubbled));
            probe.nextHolder();
        } });
        probe.steps.push({ name: name, run: () => {
            tc.keyRelease(key);
            probe.check(probe.sent.length === 0, keyName + " held on " + name + " answered "
                        + JSON.stringify(probe.sent));
        } });
    }
    // The holder changes under a key that has answered nothing yet.
    function replaced(name, key, keyName) {
        probe.steps.push({ name: name, run: () => {
            probe.sent = [];
            probe.button(name).forceActiveFocus();
            probe.press(key);
            probe.nextHolder();
        } });
        probe.steps.push({ name: name, run: () => {
            probe.repeat(key);
            tc.keyRelease(key);
            probe.check(probe.sent.length === 0, keyName + " pressed on " + name + " answered the next holder: "
                        + JSON.stringify(probe.sent));
        } });
    }
    // A key that began elsewhere, under an earlier holder, reaches the button.
    function arrived(name, key, keyName, repeats) {
        probe.steps.push({ name: name, run: () => {
            probe.sent = [];
            start.forceActiveFocus();
            probe.press(key);
            probe.nextHolder();
        } });
        probe.steps.push({ name: name, run: () => {
            probe.button(name).forceActiveFocus();
            if (repeats) probe.repeat(key);
            tc.keyRelease(key);
            probe.check(probe.sent.length === 0, keyName + (repeats ? " repeating" : " released")
                        + " onto " + name + " answered the next holder: " + JSON.stringify(probe.sent));
        } });
    }
    // Withdrawn while it has the focus: hidden, disabled, and no key reaches it.
    function withdrawn() {
        const name = "Decide later";
        probe.steps.push({ name: name, run: () => {
            probe.sent = [];
            const b = probe.button(name);
            b.forceActiveFocus();
            probe.laterOffered = false;
            probe.check(!b.visible, "Decide later is still shown");
            probe.check(!b.enabled, "Decide later is hidden but enabled");
            tc.keyClick(Qt.Key_Space);
            tc.keyClick(Qt.Key_Select);
            probe.check(probe.sent.length === 0, "a key reached the hidden Decide later: " + JSON.stringify(probe.sent));
            probe.laterOffered = true;
        } });
        // Nor Review, once the whole banner has gone.
        probe.steps.push({ name: "Review", run: () => {
            const b = probe.button("Review");
            b.forceActiveFocus();
            probe.reviews = 0;
            statusStub.held = false;
            probe.check(!b.enabled, "Review is hidden but enabled");
            tc.keyClick(Qt.Key_Space);
            tc.keyClick(Qt.Key_Select);
            probe.check(probe.reviews === 0, "a key reached the hidden Review " + probe.reviews + " times");
            statusStub.held = true;
        } });
    }
    // Review opens nothing for a holder that replaced the one pressed on.
    function reviewReplaced(kind) {
        const button = () => probe.button("Review");
        const press = () => { if (kind === "Space") probe.press(Qt.Key_Space); else tc.mousePress(button()); };
        const release = () => { if (kind === "Space") tc.keyRelease(Qt.Key_Space); else tc.mouseRelease(button()); };
        probe.steps.push({ name: "Review", run: () => {
            probe.reviews = 0;
            button().forceActiveFocus();
            press();
            probe.nextHolder();
        } });
        probe.steps.push({ name: "Review", run: () => {
            release();
            probe.check(probe.reviews === 0, kind + " held on Review opened the next holder");
            // A fresh press opens it, as does a click with no press.
            button().forceActiveFocus();
            press();
            release();
            probe.check(probe.reviews === 1, kind + ": a fresh press on Review opened " + probe.reviews);
            button().clicked();
            probe.check(probe.reviews === 2, kind + ": a click with no press opened nothing");
        } });
    }
    // The same by mouse and by touch.
    function pointer(name, kind) {
        const button = () => probe.button(name);
        let touch = null;
        const press = () => {
            if (kind === "mouse") { tc.mousePress(button()); return; }
            touch = tc.touchEvent(button());
            touch.press(0, button()).commit();
        };
        const release = () => {
            if (kind === "mouse") tc.mouseRelease(button());
            else touch.release(0, button()).commit();
        };
        const nothing = what => probe.check(probe.sent.length === 0, kind + " on " + name + ", " + what
                                            + ": answered " + JSON.stringify(probe.sent));
        // Positive control: an undisturbed click answers once.
        probe.steps.push({ name: name, run: () => {
            probe.sent = [];
            const expected = probe.answerTo(name);
            press();
            release();
            probe.check(JSON.stringify(probe.sent) === expected, kind + " on " + name + " sent "
                        + JSON.stringify(probe.sent) + ", not " + expected);
        } });
        const changes = {
            "the next holder takes over": () => probe.nextHolder(),
            "the slot is released in between": () => {
                statusStub.held = false;
                probe.nextHolder();
                statusStub.held = true;
            }
        };
        for (const how in changes) {
            probe.steps.push({ name: name, run: () => { probe.sent = []; press(); changes[how](); } });
            // Held until the next holder can be answered.
            probe.steps.push({ name: name, run: () => { release(); nothing(how); } });
            probe.steps.push({ name: name, run: () => { press(); changes[how](); release(); nothing(how + ", released at once"); } });
        }
        probe.steps.push({ name: name, run: () => { probe.nextHolder(); press(); } });
        probe.steps.push({ name: name, run: () => { release(); nothing("pressed before the holder could be answered"); } });
    }

    Component.onCompleted: {
        probe.nextHolder();
        probe.withdrawn();
        probe.reviewReplaced("Space");
        probe.reviewReplaced("mouse");
        for (const name of ["Allow (Forever)", "Deny", "Decide later"]) {
            for (const released of [false, true]) {
                probe.held(name, Qt.Key_Space, "Space", released);
                probe.held(name, Qt.Key_Select, "Select", released);
            }
            probe.inert(name, Qt.Key_Return, "Return");
            probe.inert(name, Qt.Key_Enter, "Enter");
            for (const key of [[Qt.Key_Space, "Space"], [Qt.Key_Select, "Select"],
                               [Qt.Key_Return, "Return"], [Qt.Key_Enter, "Enter"]]) {
                probe.replaced(name, key[0], key[1]);
                for (const repeats of [false, true]) probe.arrived(name, key[0], key[1], repeats);
            }
            for (const kind of ["mouse", "touch"]) probe.pointer(name, kind);
        }
    }

    Timer {
        interval: 50
        running: true
        repeat: true
        onTriggered: {
            // Key presses run events, so a tick can arrive inside a step.
            if (probe.stepping) return;
            if (!probe.active) probe.requestActivate();
            const next = probe.steps[probe.step];
            if (!probe.active || !probe.ready(next.name)) {
                if (++probe.stalls < 1200) return;
                probe.failures.push("never ready for step " + probe.step + " (" + next.name + ")");
            }
            probe.stalls = 0;
            probe.stepping = true;
            try {
                if (probe.failures.length === 0) next.run();
            } catch (e) {
                probe.failures.push(String(e));
            }
            probe.step += 1;
            probe.stepping = false;
            if (probe.step === probe.steps.length || probe.failures.length > 0) {
                running = false;
                Qt.quit();
                if (probe.failures.length > 0)
                    throw new Error("held-key probe: " + probe.failures.join("; "));
                console.warn("PROMPT_BANNER_HELD_KEY_DONE");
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
        "held-key probe failed to load (QML parse error):\n{captured}"
    );
    let bad_lines: Vec<&str> = captured
        .lines()
        .filter(|line| !line.contains(DONE_MARKER))
        .filter(|line| line.contains(PROBE_URL))
        .collect();
    assert!(
        bad_lines.is_empty(),
        "held-key probe reported errors:\n{}",
        bad_lines.join("\n")
    );
    assert!(
        captured.contains(DONE_MARKER),
        "never finished:\n{captured}"
    );
}
