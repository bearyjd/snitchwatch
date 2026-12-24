//! One held key on a Connections row's answers must not reach a prompt that
//! arrives, or takes the row over, while the key is down: a group's
//! "Allow all" / "Deny all" and a row's Allow / Deny / Decide later, on the
//! real `ConnectionsPage` and `ConnectionsModel`.
//!
//! Select stands in for Return under platform themes that click on it. A press
//! over unchanged rows answers them once; over changed rows, nothing.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};

#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
#[path = "../src/key_repeat_test.rs"]
mod key_repeat;
use common::{capture_stderr, init_headless_qt_env};

const PROBE_URL: &str = "qrc:/connection_rows_held_key_probe.qml";
const DONE_MARKER: &str = "CONNECTION_ROWS_HELD_KEY_DONE";

#[test]
fn a_held_key_does_not_answer_a_prompt_that_arrives_under_it() {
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
    width: 1400
    height: 700

    property var sent: []
    property var failures: []
    property var steps: []
    property int step: 0
    property int ticks: 0
    property bool stepping: false
    property int serial: 0
    property var ids: []
    readonly property var list: page.connectionList

    QtObject {
        id: feedStub
        property bool ok: true
        function appBoundRulesFor(rowId) { return true; }
        function submitVerdict(rowId, choice, scope, duration, bindable) {
            probe.sent = probe.sent.concat([rowId]);
            return true;
        }
        function decideLaterFor(rowId) { return true; }
        function decideLater(rowId) { probe.sent = probe.sent.concat([rowId]); return true; }
    }
    ConnectionsPage {
        id: page
        anchors.fill: parent
        bridgeFeed: feedStub
        model: ConnectionsModel { id: connModel }
    }
    TestCase { id: tc; name: "heldKey"; when: false }

    function row(id, action) {
        return { id: id, process: "app", processPath: "/usr/bin/app", dstHost: "example.com",
                 dstIp: "1.1.1.1", dstPort: 443, protocol: "tcp", direction: "outgoing",
                 action: action || null, bytesSent: 0, bytesReceived: 0, startedAtMs: 1 };
    }
    function send(action, extra) {
        connModel.applyServerMessageJson(JSON.stringify(Object.assign({ action: action }, extra)));
    }
    function insert(id) { probe.send("insertConnectionRows", { rows: [probe.row(id)] }); }
    function resolve(id) { probe.send("updateConnectionRows", { rows: [probe.row(id, "allow")] }); }
    function remove(id) { probe.send("removeConnectionRows", { ids: [id] }); }
    function find(item, matches) {
        if (matches(item)) return item;
        for (const child of item.children) {
            const hit = probe.find(child, matches);
            if (hit) return hit;
        }
        return null;
    }
    // The answer button starting with `text`: the group header's, or the
    // first pending connection row's.
    function button(text) {
        const header = text.endsWith(" all");
        for (let i = 0; i < probe.list.count; ++i) {
            const item = probe.list.itemAtIndex(i);
            if (!item || item.isGroupHeader !== header) continue;
            const hit = probe.find(item, it => it.clicked !== undefined && it.visible
                                   && String(it.text).indexOf(text) === 0);
            if (hit && hit.enabled && hit.width > 0) return hit;
        }
        return null;
    }
    function expand() {
        for (let i = 0; i < probe.list.count; ++i) {
            const it = probe.list.itemAtIndex(i);
            if (!it || !it.isGroupHeader || it.expanded) continue;
            if (it.groupLevel === 0) connModel.toggleProcessGroup(it.groupKey);
            else if (it.groupLevel === 2)
                connModel.toggleHostGroup(it.groupProcessKey, it.groupParentKey, it.groupKey);
            else connModel.toggleDomainGroup(it.groupParentKey, it.groupKey);
            return;
        }
    }
    function repeat(key) {
        for (let i = 0; i < 3; ++i) {
            tc.keyRelease(key, Qt.GroupSwitchModifier);
            tc.keyPress(key, Qt.GroupSwitchModifier);
        }
    }

    // Press `key` on `name` over one pending prompt, `change` the rows while
    // it is down, and release: nothing but that prompt may be answered.
    // `early`: the rows change before the key starts to auto-repeat. With no
    // change at all, the press answers that prompt once.
    function held(name, key, keyName, how, change, grouped, early) {
        const what = keyName + " held on " + name + (grouped ? " (grouped), " : ", ") + how
            + (early ? ", before the first repeat" : "");
        let first = "";
        probe.steps.push({ run: () => {
            first = "p" + (++probe.serial);
            connModel.setGroupedMode(grouped);
            probe.send("clearConnectionRows", {});
            probe.insert(first);
        } });
        const shown = () => {
            if (grouped && !name.endsWith(" all")) probe.expand();
            return probe.button(name) !== null;
        };
        probe.steps.push({ ready: shown, run: () => {
            probe.sent = [];
            probe.button(name).forceActiveFocus();
            tc.keyPress(key);
            if (!early) probe.repeat(key);
        } });
        const next = () => "p" + (++probe.serial);
        const acts = change(() => first, next);
        for (const act of acts) {
            probe.steps.push({ run: () => { act(); } });
            // Between two repeats the rows can change more than once.
            if (!how.startsWith("quickly")) probe.steps.push({ run: () => probe.repeat(key) });
        }
        probe.steps.push({ run: () => probe.repeat(key) });
        probe.steps.push({ run: () => {
            tc.keyRelease(key);
            const expected = acts.length === 0 ? JSON.stringify([first]) : "[]";
            if (JSON.stringify(probe.sent) !== expected)
                probe.failures.push(what + ": answered " + JSON.stringify(probe.sent) + ", expected " + expected);
        } });
    }

    Component.onCompleted: {
        const replace = (first, next) => () => { probe.remove(first()); probe.insert(next()); };
        const batch = {
            "nothing changes": () => [],
            "quickly answered, then another": (first, next) =>
                [() => probe.resolve(first()), () => probe.insert(next())],
            "another arrives": (first, next) => [() => probe.insert(next())],
            "answered then another arrives": (first, next) =>
                [() => probe.resolve(first()), () => probe.insert(next())]
        };
        const leaf = {
            "nothing changes": () => [],
            "quickly answered, then replaced": (first, next) =>
                [() => probe.resolve(first()), replace(first, next)],
            "quickly replaced": (first, next) => [replace(first, next)],
            "answered and another arrives": (first, next) =>
                [() => probe.resolve(first()), () => probe.insert(next())],
            "removed and another arrives": (first, next) =>
                [() => probe.remove(first()), () => probe.insert(next())],
            "replaced by a reset": (first, next) =>
                [() => { probe.send("clearConnectionRows", {}); probe.insert(next()); }]
        };
        for (const key of [[Qt.Key_Space, "Space"], [Qt.Key_Select, "Select"]]) {
            for (const early of [false, true]) {
                for (const name of ["Allow all", "Deny all"])
                    for (const how in batch) probe.held(name, key[0], key[1], how, batch[how], true, early);
                for (const name of ["Allow", "Deny", "Decide later"])
                    for (const how in leaf)
                        for (const grouped of [false, true])
                            probe.held(name, key[0], key[1], how, leaf[how], grouped, early);
            }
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
            // A tick between steps for the rows to settle.
            const ready = ++probe.ticks > 1 && probe.active && (!next.ready || next.ready());
            if (!ready) {
                if (probe.ticks < 600) return;
                probe.failures.push("never ready for step " + probe.step);
            }
            probe.ticks = 0;
            probe.stepping = true;
            try {
                if (ready) next.run();
            } catch (e) {
                probe.failures.push("step " + probe.step + ": " + e);
            }
            probe.step += 1;
            probe.stepping = false;
            if (probe.step === probe.steps.length || !ready) {
                running = false;
                Qt.quit();
                if (probe.failures.length > 0)
                    throw new Error("held-key probe: " + probe.failures.join("; "));
                console.warn("CONNECTION_ROWS_HELD_KEY_DONE");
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
