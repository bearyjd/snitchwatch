//! `PromptSlotBanner.qml`'s Allow says what it sends, as a list row's does:
//! "Allow (Forever)" where the Settings duration will be remembered, plain
//! "Allow" where the answer is once only. Deny's description says how long it
//! lasts, as a row's does. If either changes under a press, nothing is sent.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};

#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

#[path = "../src/accessibility_test.rs"]
mod accessibility;
mod common;
use common::{capture_stderr, init_headless_qt_env};

const PROBE_URL: &str = "qrc:/prompt_banner_allow_label_probe.qml";
const DONE_MARKER: &str = "PROMPT_BANNER_ALLOW_LABEL_DONE";

#[test]
fn the_allow_label_names_what_is_sent() {
    init_headless_qt_env();

    let mut app = QGuiApplication::new();
    // Qt Quick Controls fill in accessible names only with accessibility on.
    assert!(accessibility::ffi::activate_accessibility());
    let mut engine = QQmlApplicationEngine::new();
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
    property int holders: 0
    property string still: ""
    // Plain object: a change of the bridge's capability raises no signal.
    property var bridge: ({ appBound: true })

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
        function appBoundRulesFor(rowId) { return probe.bridge.appBound; }
        function submitVerdict(rowId, choice, scope, duration, bindable) {
            probe.sent = probe.sent.concat([rowId + ":" + choice + ":" + duration]);
            return true;
        }
        function decideLaterFor(rowId) { return true; }
        function decideLater(rowId) { return true; }
    }
    ConnectionsModel { id: connModel }
    PromptSlotBanner {
        id: banner
        width: parent.width
        status: statusStub
        model: connModel
        bridgeFeed: feedStub
        armDelayMs: 100
    }
    TestCase { id: tc; name: "allowLabel"; when: false }

    function row(id, path) {
        return { id: id, process: "app", processPath: path, dstHost: "example.com",
                 dstIp: "1.1.1.1", dstPort: 443, protocol: "tcp", direction: "outgoing",
                 action: null, bytesSent: 0, bytesReceived: 0, startedAtMs: 1 };
    }
    function apply(action, rows) { connModel.applyServerMessageJson(JSON.stringify({ action: action, rows: rows })); }
    function holder(path, appBound) {
        const id = "1:" + (++probe.holders);
        probe.bridge.appBound = appBound;
        probe.apply("insertConnectionRows", [probe.row(id, path)]);
        statusStub.rowId = id;
    }
    function find(item, matches) {
        if (matches(item)) return item;
        for (const child of item.children) {
            const hit = probe.find(child, matches);
            if (hit) return hit;
        }
        return null;
    }
    function allow() {
        return probe.find(banner, it => String(it.text).startsWith("Allow") && it.clicked !== undefined && it.visible);
    }
    function holderWith(fields) {
        const id = "1:" + (++probe.holders);
        probe.apply("insertConnectionRows", [Object.assign(probe.row(id, "/usr/bin/app"), fields)]);
        statusStub.rowId = id;
    }
    function identity(what, program, destination) {
        const text = name => {
            const l = probe.find(banner, it => it.objectName === name);
            return l ? String(l.Accessible.name) : "(none)";
        };
        probe.check(text("holderProgram") === program, what + ": program '" + text("holderProgram") + "'");
        probe.check(text("holderDestination") === "to " + destination,
                    what + ": destination '" + text("holderDestination") + "'");
    }
    function deny() { return probe.find(banner, it => it.text === "Deny" && it.clicked !== undefined && it.visible); }
    function ready() { const b = probe.allow(); return banner.armed && b !== null && b.enabled && b.width > 0; }
    // What a press is aimed by: the banner's items and the focus.
    function signature(item) {
        let out = item.visible + "," + item.enabled + "," + Math.round(item.x) + "," + Math.round(item.y) + ","
            + Math.round(item.width) + "," + Math.round(item.height) + ";";
        for (let i = 0; i < item.children.length; ++i) out += probe.signature(item.children[i]);
        return out;
    }
    function check(ok, what) { if (!ok) probe.failures.push(what); }

    function answering(run) { run.armed = true; probe.steps.push(run); }
    // The drawn label and the duration a click then sends.
    function clickSends(what, label, duration) {
        probe.answering(() => {
            probe.sent = [];
            const drawn = probe.allow().text;
            probe.check(drawn === label, what + ": the label is '" + drawn + "', not '" + label + "'");
            const name = String(probe.allow().Accessible.name);
            probe.check(name === drawn, what + ": the accessible name is '" + name + "'");
            tc.mouseClick(probe.allow());
            const expected = JSON.stringify([statusStub.rowId + ":allow:" + duration]);
            probe.check(JSON.stringify(probe.sent) === expected,
                        what + ": sent " + JSON.stringify(probe.sent) + ", not " + expected);
        });
    }
    // What Deny's description says and the duration a click then sends.
    function denySends(what, says, duration) {
        probe.answering(() => {
            probe.sent = [];
            const said = String(probe.deny().Accessible.description);
            probe.check(said.indexOf(says) >= 0, what + ": Deny is described as '" + said + "'");
            tc.mouseClick(probe.deny());
            const expected = JSON.stringify([statusStub.rowId + ":deny:" + duration]);
            probe.check(JSON.stringify(probe.sent) === expected,
                        what + ": Deny sent " + JSON.stringify(probe.sent) + ", not " + expected);
        });
    }
    // `change` happens under a press: nothing is sent.
    function pressAcross(what, button, change) {
        probe.steps.push(() => { probe.holder("/usr/bin/app", true); });
        probe.answering(() => {
            probe.sent = [];
            const b = button();
            tc.mousePress(b);
            change();
            tc.mouseRelease(b);
            probe.check(probe.sent.length === 0, what + " under a press: sent " + JSON.stringify(probe.sent));
        });
    }
    function changedUnderDeny(what, change) {
        probe.pressAcross(what + " (Deny)", probe.deny, change);
        probe.denySends("after " + what, "couldn't identify" , "this_time");
    }
    // The next press answers under the new label.
    function changedUnderPress(what, change, label, duration) {
        probe.pressAcross(what, probe.allow, change);
        probe.clickSends("after " + what, label, duration);
    }

    Component.onCompleted: {
        const cases = [["a bindable program", "/usr/bin/app", true, "Allow (Forever)", "forever"],
                       ["an unknown program", null, true, "Allow", "this_time"],
                       ["an old bridge", "/usr/bin/app", false, "Allow", "this_time"]];
        for (const [what, path, appBound, label, duration] of cases) {
            probe.steps.push(() => { probe.holder(path, appBound); });
            probe.clickSends(what, label, duration);
        }
        const denies = [["a bindable program", "/usr/bin/app", true, "until the firewall restarts", "until_restart"],
                        ["an unknown program", null, true, "couldn't identify", "this_time"],
                        ["an old bridge", "/usr/bin/app", false, "too old", "this_time"]];
        for (const [what, path, appBound, says, duration] of denies) {
            probe.steps.push(() => { probe.holder(path, appBound); });
            probe.denySends(what, says, duration);
        }
        // Allow says "Allow" before and after: only Deny's own words change.
        probe.steps.push(() => { Durations.defaultToken = "this_time"; });
        probe.changedUnderDeny("the program's file becoming unknown with the Once setting",
                               () => probe.apply("updateConnectionRows", [probe.row(statusStub.rowId, null)]));
        probe.steps.push(() => { Durations.defaultToken = "forever"; });
        probe.pressAcross("an unannounced bridge change (Deny)", probe.deny, () => { probe.bridge.appBound = false; });
        probe.denySends("after an unannounced bridge change", "too old", "this_time");
        // The identity is the model row's, with hidden characters shown.
        const identities = [
            ["a path and host", {}, "/usr/bin/app", "example.com:443"],
            ["no path", { processPath: null }, "app", "example.com:443"],
            ["no host name", { dstHost: "" }, "/usr/bin/app", "1.1.1.1:443"],
            ["an IPv6 address", { dstHost: "", dstIp: "2001:db8::1" }, "/usr/bin/app", "[2001:db8::1]:443"],
            ["bidi and control characters", { processPath: "/tmp/\u202egnp.exe", dstHost: "a\u200b.example\n.com" },
             "/tmp/\\u{202e}gnp.exe", "a\\u{200b}.example\\n.com:443"],
        ];
        for (const [what, fields, program, destination] of identities) {
            probe.steps.push(() => { probe.holderWith(fields); });
            probe.answering(() => { probe.identity(what, program, destination); });
        }
        // The destination changing under a press: nothing is sent.
        for (const button of [probe.allow, probe.deny]) {
            probe.pressAcross("a new destination", button, () => {
                const changed = probe.row(statusStub.rowId, "/usr/bin/app");
                changed.dstHost = "elsewhere.example";
                probe.apply("updateConnectionRows", [changed]);
            });
            probe.answering(() => { probe.identity("after the change", "/usr/bin/app", "elsewhere.example:443"); });
        }
        probe.changedUnderPress("a Settings duration change", () => { Durations.defaultToken = "for_5_minutes"; },
                                "Allow (5 minutes)", "for_5_minutes");
        probe.steps.push(() => { Durations.defaultToken = "this_time"; probe.holder("/usr/bin/app", true); });
        probe.clickSends("the Once setting", "Allow", "this_time");
        probe.steps.push(() => { Durations.defaultToken = "forever"; });
        probe.changedUnderPress("the program's file becoming unknown",
                                () => probe.apply("updateConnectionRows", [probe.row(statusStub.rowId, null)]),
                                "Allow", "this_time");
        // A row update redraws the label with no press.
        probe.steps.push(() => { probe.holder("/usr/bin/app", true); });
        probe.steps.push(() => {
            probe.apply("updateConnectionRows", [probe.row(statusStub.rowId, null)]);
            probe.check(probe.allow().text === "Allow", "not redrawn: '" + probe.allow().text + "'");
        });
        probe.changedUnderPress("an unannounced bridge change", () => { probe.bridge.appBound = false; },
                                "Allow", "this_time");
        // Grouped, the holder filtered out of the list, and named before its row.
        probe.steps.push(() => {
            connModel.setGroupedMode(true);
            connModel.setFilterQuery("matches-nothing");
            probe.bridge.appBound = true;
            const id = "1:" + (++probe.holders);
            statusStub.rowId = id;
            probe.apply("insertConnectionRows", [probe.row(id, "/usr/bin/app")]);
        });
        probe.clickSends("a hidden grouped holder", "Allow (Forever)", "forever");
        // Grouped, a batch into a list that stays empty says so only with
        // `liveUpdateApplied`: a change still reaches the banner, under a press
        // too, and another program's row turns nothing off.
        probe.pressAcross("a grouped hidden row's new destination", probe.allow, () => {
            const changed = probe.row(statusStub.rowId, "/usr/bin/app");
            changed.dstHost = "elsewhere.example";
            probe.apply("updateConnectionRows", [changed]);
        });
        probe.answering(() => {
            probe.identity("a grouped hidden row after the change", "/usr/bin/app", "elsewhere.example:443");
            probe.apply("insertConnectionRows", [probe.row("1:unrelated", "/usr/bin/other")]);
            probe.check(banner.armed, "another program's row turned the answers off");
        });
        // Flat, the same filter: named before its row, then changing under a press.
        probe.steps.push(() => {
            connModel.setGroupedMode(false);
            const id = "1:" + (++probe.holders);
            statusStub.rowId = id;
            probe.apply("insertConnectionRows", [probe.row(id, "/usr/bin/app")]);
        });
        probe.answering(() => { probe.identity("a hidden flat holder", "/usr/bin/app", "example.com:443"); });
        probe.clickSends("a hidden flat holder", "Allow (Forever)", "forever");
        probe.pressAcross("a hidden row's new destination", probe.allow, () => {
            const changed = probe.row(statusStub.rowId, "/usr/bin/app");
            changed.dstHost = "elsewhere.example";
            probe.apply("updateConnectionRows", [changed]);
        });
        probe.answering(() => {
            probe.identity("a hidden row after the change", "/usr/bin/app", "elsewhere.example:443");
        });
    }

    Timer {
        interval: 50
        running: true
        repeat: true
        onTriggered: {
            if (probe.stepping) return;
            const next = probe.steps[probe.step];
            // A step runs once the tree has held still for a tick.
            const now = probe.signature(banner) + probe.activeFocusItem;
            const held = now === probe.still;
            probe.still = now;
            if (!held || (next.armed && !probe.ready())) {
                if (++probe.stalls < 100) return;
                probe.failures.push("never ready for step " + probe.step);
            }
            const stuck = probe.stalls >= 100;
            probe.stalls = 0;
            probe.stepping = true;
            try {
                if (!stuck) next();
            } catch (e) {
                probe.failures.push("step " + probe.step + ": " + e);
            }
            probe.step += 1;
            probe.stepping = false;
            if (probe.step === probe.steps.length || stuck) {
                running = false;
                Qt.quit();
                if (probe.failures.length > 0)
                    throw new Error("allow-label probe: " + probe.failures.join("; "));
                console.warn("PROMPT_BANNER_ALLOW_LABEL_DONE");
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
        "allow-label probe failed to load:\n{captured}"
    );
    let bad_lines: Vec<&str> = captured
        .lines()
        .filter(|line| !line.contains(DONE_MARKER))
        .filter(|line| line.contains(PROBE_URL) || line.contains("PromptSlotBanner.qml"))
        .collect();
    assert!(
        bad_lines.is_empty() && captured.contains(DONE_MARKER),
        "allow-label probe reported errors:\n{captured}"
    );
}
