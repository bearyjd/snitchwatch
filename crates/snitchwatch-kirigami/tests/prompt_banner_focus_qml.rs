//! What the keys and the pointer meant for `PromptSlotBanner.qml` do once it
//! has gone: nothing, on the page around it.
//!
//!   * A click key still held, or tapped twice, reaches no page control. The
//!     focus goes back to where it was once the key is up and a double-click
//!     interval has passed; Tab works meanwhile, and a control that has gone
//!     is not traded for one never focused. Review behaves the same.
//!   * A second click at an answer's old place is covered for that interval,
//!     counted from the answer, whichever prompt the banner showed since.
//!   * Allow and Deny work only when both are wholly inside the window.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};

#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
#[path = "../src/key_repeat_test.rs"]
mod key_repeat;
use common::{capture_stderr, init_headless_qt_env};

const PROBE_URL: &str = "qrc:/prompt_banner_focus_probe.qml";
const DONE_MARKER: &str = "PROMPT_BANNER_FOCUS_DONE";

#[test]
fn nothing_meant_for_the_banner_reaches_the_page() {
    init_headless_qt_env();
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    assert!(key_repeat::ffi::install_auto_repeat_keys());
    let root_ok = Arc::new(AtomicBool::new(false));
    let _guard = engine.as_mut().map(|engine| {
        let root_ok = root_ok.clone();
        engine.on_object_created(move |_engine, obj, _url| {
            root_ok.store(!obj.is_null(), Ordering::SeqCst);
        })
    });
    let captured = capture_stderr(|| {
        if let Some(engine) = engine.as_mut() {
            engine.load_data(&QByteArray::from(QML), &QUrl::from(PROBE_URL));
        }
        if root_ok.load(Ordering::SeqCst) {
            app.pin_mut().exec();
        }
    });
    assert!(
        root_ok.load(Ordering::SeqCst),
        "probe failed to load:\n{captured}"
    );
    let errors: Vec<&str> = captured
        .lines()
        .filter(|line| !line.contains(DONE_MARKER))
        .filter(|line| {
            ["probe:", PROBE_URL, "PromptSlotBanner"]
                .iter()
                .any(|m| line.contains(m))
        })
        .collect();
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    assert!(
        captured.contains(DONE_MARKER),
        "never finished:\n{captured}"
    );
}

const QML: &str = r##"
import QtQuick
import QtQuick.Controls as Controls
import QtTest
import com.snitchwatch.shell

Controls.ApplicationWindow {
    id: probe
    visible: true
    width: 900
    height: 700

    property var failures: []
    property var steps: []
    property int step: 0
    property int waited: 0
    property bool stepping: false
    property int sent: 0
    property int startClicks: 0
    property int underClicks: 0
    property int reviews: 0
    property bool frees: true
    property int holders: 0
    property var spot: null
    readonly property int gap: Qt.styleHints.mouseDoubleClickInterval

    function nextHolder() {
        const id = "1:" + (++probe.holders);
        connModel.applyServerMessageJson(JSON.stringify({ action: "insertConnectionRows", rows: [
            { id: id, process: "app", processPath: "/usr/bin/app", dstHost: "example.com",
              dstIp: "1.1.1.1", dstPort: 443, protocol: "tcp", direction: "outgoing",
              action: null, bytesSent: 0, bytesReceived: 0, startedAtMs: 1 }] }));
        statusStub.rowId = id;
    }
    // The slot frees, or the next prompt takes it.
    function answered() {
        probe.sent += 1;
        if (probe.frees) statusStub.held = false;
        else probe.nextHolder();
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
            if (probe.fails) return false;
            probe.answered();
            return true;
        }
        function decideLaterFor(rowId) { return true; }
        function decideLater(rowId) {
            if (probe.fails) return false;
            probe.answered();
            return true;
        }
    }
    ConnectionsModel { id: connModel }
    Window { id: other; transientParent: null; width: 100; height: 100; visible: false }
    Controls.Popup { id: dialog; modal: true; focus: true; width: 100; height: 100 }
    property bool fails: false
    property bool away: false
    function named(name) { return probe.find(banner, it => it.objectName === name); }
    function keeper() { return probe.find(banner.parent, it => it.objectName === "bannerFocusKeeper"); }

    Column {
        width: parent.width
        Controls.Button { id: start; text: "Start here"; onClicked: probe.startClicks += 1 }
        PromptSlotBanner {
            id: banner
            width: parent.width
            status: statusStub
            model: connModel
            bridgeFeed: feedStub
            armDelayMs: 50
            onReviewRequested: probe.reviews += 1
        }
        Controls.Button { id: under; width: parent.width; height: 600; text: "Under"; onClicked: probe.underClicks += 1 }
    }
    TestCase { id: tc; name: "focus"; when: false }

    function check(ok, what) { if (!ok) probe.failures.push(what); }
    function find(item, matches) {
        if (matches(item)) return item;
        for (const child of item.children) {
            const hit = probe.find(child, matches);
            if (hit) return hit;
        }
        return null;
    }
    function button(prefix) {
        return probe.find(banner, it => it.clicked !== undefined && it.visible && String(it.text).startsWith(prefix));
    }
    function centre(item) { return item.mapToItem(probe.contentItem, item.width / 2, item.height / 2); }
    function repeat(key) {
        for (let i = 0; i < 3; ++i) {
            tc.keyRelease(key, Qt.GroupSwitchModifier);
            tc.keyPress(key, Qt.GroupSwitchModifier);
        }
    }
    function add(ms, run, ready) { probe.steps.push({ ms: ms, run: run, ready: ready }); }
    // A fresh prompt, ready to answer, the focus having come from `start`.
    function prompt(what) {
        probe.add(0, () => {
            start.enabled = true;
            start.visible = true;
            probe.width = 900;
            statusStub.held = false;
            probe.nextHolder();
            statusStub.held = true;
        });
        probe.add(probe.gap + 100, () => {
            probe.sent = 0;
            probe.startClicks = 0;
            probe.underClicks = 0;
            probe.frees = true;
            start.forceActiveFocus(Qt.TabFocusReason);
        }, () => banner.armed && probe.button("Deny").enabled);
    }
    function quiet(what) {
        probe.check(probe.startClicks === 0 && probe.underClicks === 0,
                    what + ": the page was clicked " + probe.startClicks + " and " + probe.underClicks + " times");
    }
    function onPage(item) { return item === start || item === under; }

    // The slot frees under a click key held on Allow.
    function held(key, name) {
        probe.prompt();
        probe.add(0, () => {
            probe.button("Allow").forceActiveFocus(Qt.TabFocusReason);
            tc.keyPress(key);
            statusStub.held = false;
        });
        // Longer than the interval before the first repeat.
        probe.add(probe.gap + 200, () => {
            probe.check(!probe.onPage(probe.activeFocusItem), name + ": focus back under a held key");
            probe.repeat(key);
            probe.quiet(name + " repeating");
        });
        probe.add(probe.gap + 200, () => {
            probe.repeat(key);
            probe.check(!probe.onPage(probe.activeFocusItem), name + ": focus back while repeating");
            tc.keyRelease(key);
            probe.quiet(name + " released");
            probe.check(!probe.onPage(probe.activeFocusItem), name + ": focus back at the release");
        });
        probe.add(probe.gap + 200, () => {
            probe.check(probe.activeFocusItem === start, name + ": the focus is on " + probe.activeFocusItem);
            probe.quiet(name + " after");
            probe.check(probe.sent === 0, name + " answered");
        });
    }

    Component.onCompleted: {
        probe.held(Qt.Key_Space, "Space");
        probe.held(Qt.Key_Select, "Select");

        // Tapped again and again after the last answer.
        probe.prompt();
        probe.add(0, () => {
            probe.button("Deny").forceActiveFocus(Qt.TabFocusReason);
            tc.keyClick(Qt.Key_Space);
            tc.keyClick(Qt.Key_Space);
            probe.check(probe.sent === 1, "double tap answered " + probe.sent + " times");
            probe.quiet("the second tap");
        });
        probe.add(probe.gap / 2, () => { tc.keyClick(Qt.Key_Space); probe.quiet("a later tap"); });
        // The interval runs from the last release.
        probe.add(probe.gap * 3 / 4, () => {
            probe.check(!probe.onPage(probe.activeFocusItem), "focus back inside the interval of the last tap");
            tc.keyClick(Qt.Key_Select);
            probe.quiet("a third tap");
        });
        probe.add(probe.gap + 200, () => {
            probe.check(probe.activeFocusItem === start, "after the taps the focus is on " + probe.activeFocusItem);
            probe.quiet("after the taps");
        });

        // Tab works meanwhile, and the focus then stays where it was taken.
        probe.prompt();
        probe.add(0, () => {
            probe.button("Deny").forceActiveFocus(Qt.TabFocusReason);
            tc.keyClick(Qt.Key_Space);
            tc.keyClick(Qt.Key_Tab);
            probe.check(probe.activeFocusItem === under, "Tab right after reaches " + probe.activeFocusItem);
        });
        probe.add(probe.gap + 200, () => {
            probe.check(probe.activeFocusItem === under, "the focus was pulled back to " + probe.activeFocusItem);
        });

        // Where it was has gone: nowhere else.
        for (const how of ["enabled", "visible"]) {
            probe.prompt();
            probe.add(0, () => {
                probe.button("Deny").forceActiveFocus(Qt.TabFocusReason);
                start[how] = false;
                tc.keyClick(Qt.Key_Space);
            });
            probe.add(probe.gap + 200, () => {
                probe.check(!probe.onPage(probe.activeFocusItem),
                            "with the way back not " + how + " the focus is on " + probe.activeFocusItem);
                tc.keyClick(Qt.Key_Space);
                probe.quiet("Space with the way back not " + how);
                tc.keyClick(Qt.Key_Tab);
                probe.check(probe.activeFocusItem === under, "Tab then reaches " + probe.activeFocusItem);
            });
        }

        // Review, which is disabled as the banner goes.
        probe.prompt();
        probe.add(0, () => {
            probe.button("Review").forceActiveFocus(Qt.TabFocusReason);
            statusStub.held = false;
            tc.keyClick(Qt.Key_Space);
            probe.quiet("Space as Review went");
        });
        probe.add(probe.gap + 200, () => {
            probe.check(probe.activeFocusItem === start, "after Review the focus is on " + probe.activeFocusItem);
        });
        // The next prompt goes without the focus: the page keeps it.
        probe.add(0, () => {
            under.forceActiveFocus(Qt.TabFocusReason);
            probe.nextHolder();
            statusStub.held = true;
        });
        probe.add(0, () => { statusStub.held = false; });
        probe.add(probe.gap + 200, () => {
            probe.check(probe.activeFocusItem === under, "a banner without the focus moved it to " + probe.activeFocusItem);
        });

        // Answer one, the next takes over and goes: the second click is covered.
        probe.prompt();
        probe.add(0, () => {
            probe.frees = false;
            probe.spot = probe.centre(probe.button("Deny"));
            tc.mouseClick(probe.contentItem, probe.spot.x, probe.spot.y);
            probe.check(probe.sent === 1, "the first click did not answer");
            statusStub.held = false;
        });
        probe.add(30, () => {
            tc.mouseClick(probe.contentItem, probe.spot.x, probe.spot.y);
            probe.quiet("a second click after the next prompt went");
        });
        // Long after an answer nothing is covered.
        probe.prompt();
        probe.add(0, () => {
            probe.frees = false;
            probe.spot = probe.centre(probe.button("Deny"));
            tc.mouseClick(probe.contentItem, probe.spot.x, probe.spot.y);
        });
        probe.add(probe.gap + 200, () => { statusStub.held = false; });
        probe.add(30, () => {
            tc.mouseClick(probe.contentItem, probe.spot.x, probe.spot.y);
            probe.check(probe.underClicks === 1, "long after the answer the page got " + probe.underClicks + " clicks");
        });
        // The interval runs from the answer, not from when the banner goes.
        probe.prompt();
        probe.add(0, () => {
            probe.frees = false;
            probe.spot = probe.centre(probe.button("Deny"));
            tc.mouseClick(probe.contentItem, probe.spot.x, probe.spot.y);
        });
        probe.add(probe.gap / 2, () => { statusStub.held = false; });
        probe.add(30, () => {
            tc.mouseClick(probe.contentItem, probe.spot.x, probe.spot.y);
            probe.quiet("a click inside the answer's interval");
        });
        probe.add(probe.gap * 3 / 4, () => {
            tc.mouseClick(probe.contentItem, probe.spot.x, probe.spot.y);
            probe.check(probe.underClicks === 1, "past the answer's interval the page got " + probe.underClicks);
        });

        // The clock stepping back after an answer doesn't stretch the cover.
        probe.prompt();
        probe.add(0, () => {
            probe.frees = false;
            probe.spot = probe.centre(probe.button("Deny"));
            tc.mouseClick(probe.contentItem, probe.spot.x, probe.spot.y);
            banner.answeredAt += 3600000;
            statusStub.held = false;
        });
        probe.add(probe.gap + 200, () => {
            tc.mouseClick(probe.contentItem, probe.spot.x, probe.spot.y);
            probe.check(probe.underClicks === 1, "after the clock stepped back the page got " + probe.underClicks);
        });
        // An answer that couldn't be sent leaves the prompt answerable here.
        for (const name of ["Allow", "Deny", "Decide later"]) {
            probe.prompt();
            probe.add(0, () => {
                probe.fails = true;
                tc.mouseClick(probe.button(name));
                probe.fails = false;
            });
            probe.add(300, () => {
                probe.check(probe.button(name).enabled, name + " stays off after a send that failed");
                tc.mouseClick(probe.button(name));
                probe.check(probe.sent === 1, name + " then answered " + probe.sent + " times");
            });
        }

        // Where the keyboard rests is said only while it is there.
        probe.prompt();
        probe.add(0, () => {
            probe.check(probe.keeper().Accessible.ignored, "a reader meets the closed prompt with a prompt open");
            probe.button("Deny").forceActiveFocus(Qt.TabFocusReason);
            tc.keyClick(Qt.Key_Space);
        });
        probe.add(30, () => {
            probe.check(probe.keeper().activeFocus && !probe.keeper().Accessible.ignored,
                        "a reader doesn't meet where the focus is");
            // A dialog opens over it, and outlasts the wait.
            dialog.open();
        });
        probe.add(probe.gap + 200, () => dialog.close());
        probe.add(probe.gap + 200, () => {
            probe.check(probe.activeFocusItem === start, "after a dialog the focus is on " + probe.activeFocusItem);
        });

        // The banner goes while another window has the keyboard.
        probe.prompt();
        probe.add(0, () => {
            probe.button("Deny").forceActiveFocus(Qt.TabFocusReason);
            probe.away = true;
            other.visible = true;
            other.requestActivate();
        });
        probe.add(100, () => { statusStub.held = false; }, () => { other.requestActivate(); return !probe.active; });
        probe.add(100, () => { probe.away = false; other.visible = false; probe.requestActivate(); });
        probe.add(probe.gap + 200, () => {
            probe.check(probe.activeFocusItem === start, "back in the window the focus is on " + probe.activeFocusItem);
        });

        // A name drawn wider than the banner counted on answers nothing.
        probe.prompt();
        probe.add(0, () => { probe.named("holderProgram").font.letterSpacing = 60; });
        probe.add(300, () => {
            probe.check(!probe.button("Allow").enabled && !probe.button("Deny").enabled, "answers on over a name cut off");
            probe.named("holderProgram").font.letterSpacing = 0;
        });

        // Allow inside, Deny below the window: neither answer works.
        probe.prompt();
        probe.add(0, () => { probe.width = 260; });
        probe.add(300, () => {
            const allow = probe.button("Allow"), deny = probe.button("Deny");
            probe.check(deny.mapToItem(probe.contentItem, 0, 0).y >= allow.mapToItem(probe.contentItem, 0, allow.height).y,
                        "Deny is not on a row below Allow");
            // The names' area goes as the window shrinks, and the answers move up.
            const names = probe.find(banner, it => it.objectName === "holderProgram").parent;
            probe.height = Math.ceil(allow.mapToItem(probe.contentItem, 0, allow.height).y - names.height) + 2;
        });
        probe.add(300, () => {
            const allow = probe.button("Allow"), deny = probe.button("Deny");
            probe.check(allow.mapToItem(probe.contentItem, 0, allow.height).y <= probe.height, "Allow is outside");
            probe.check(deny.mapToItem(probe.contentItem, 0, deny.height).y > probe.height, "Deny is inside");
            probe.check(!allow.enabled && !deny.enabled, "answers on with Deny cut off: " + allow.enabled + " " + deny.enabled);
            probe.height = 700;
        });
        // Allow wider than the window: neither answer works, though the names fit.
        probe.prompt();
        probe.add(0, () => { probe.width = 180; });
        probe.add(300, () => {
            const allow = probe.button("Allow"), deny = probe.button("Deny");
            probe.check(banner.identityShown, "the names do not fit at 180, so this proves nothing");
            probe.check(allow.mapToItem(probe.contentItem, allow.width, 0).x > probe.width, "Allow fits at 180");
            probe.check(!allow.enabled && !deny.enabled, "answers on with Allow cut off: " + allow.enabled + " " + deny.enabled);
        });
        ticker.running = true;
    }

    Timer {
        id: ticker
        interval: 10
        repeat: true
        onTriggered: {
            // Key presses run events, so a tick can arrive inside a step.
            if (probe.stepping) return;
            if (!probe.active && !probe.away) probe.requestActivate();
            const next = probe.steps[probe.step];
            probe.waited += 10;
            if ((!probe.active && !probe.away) || probe.waited < next.ms || (next.ready && !next.ready())) {
                if (probe.waited < 5000) return;
                probe.failures.push("never ready for step " + probe.step);
            }
            probe.waited = 0;
            probe.stepping = true;
            try {
                next.run();
            } catch (e) {
                probe.failures.push("step " + probe.step + ": " + e);
            }
            probe.step += 1;
            probe.stepping = false;
            if (probe.step < probe.steps.length && probe.failures.length < 20) return;
            running = false;
            for (const failure of probe.failures) console.error("probe:", failure);
            console.warn("PROMPT_BANNER_FOCUS_DONE");
            Qt.quit();
        }
    }
}
"##;
