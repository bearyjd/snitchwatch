//! `PromptSlotBanner.qml` where it really sits: the real `main.qml`, over a
//! real page, at the minimum window width and at three font sizes.
//!
//!   * Every answer is in the banner's own row, inside the window, and the
//!     holder line can be read.
//!   * The banner takes every click, touch, wheel turn and hover over its own
//!     area, so a second click on a just-disabled answer reaches nothing
//!     beneath; outside it, and with it hidden, the page gets them.
//!   * After an answer the keyboard stays in the banner, on no answer.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QString, QUrl};

#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

const PROBE_URL: &str = "qrc:/prompt_banner_in_place_probe.qml";
const DONE_MARKER: &str = "PROMPT_BANNER_IN_PLACE_DONE";

const TEST: &str = "the_banner_keeps_its_answers_and_its_area_to_itself";
const SIZE_VAR: &str = "SNITCHWATCH_BANNER_TEST_PT";

// One process per font size: the application font is process-wide.
#[test]
fn the_banner_keeps_its_answers_and_its_area_to_itself() {
    if let Ok(size) = std::env::var(SIZE_VAR) {
        return at_point_size(size.parse().expect("point size"));
    }
    let exe = std::env::current_exe().expect("test binary");
    let mut failed = Vec::new();
    for size in [10, 16, 24] {
        let run = std::process::Command::new(&exe)
            .args(["--exact", TEST, "--nocapture"])
            .env(SIZE_VAR, size.to_string())
            .output()
            .expect("run the child test");
        if !run.status.success() {
            failed.push(format!(
                "{size} pt:\n{}{}",
                String::from_utf8_lossy(&run.stdout),
                String::from_utf8_lossy(&run.stderr)
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

fn at_point_size(size: i32) {
    init_headless_qt_env();
    let mut app = QGuiApplication::new();
    let mut font = app.font();
    assert!(font.from_string(&QString::from(&format!("Sans Serif,{size}"))));
    app.pin_mut().set_application_font(&font);

    let mut engine = QQmlApplicationEngine::new();
    let root_ok = Arc::new(AtomicBool::new(false));
    let _guard = engine.as_mut().map(|engine| {
        let root_ok = root_ok.clone();
        engine.on_object_created(move |_engine, obj, _url| {
            root_ok.store(!obj.is_null(), Ordering::SeqCst);
        })
    });
    let captured = capture_stderr(|| {
        if let Some(engine) = engine.as_mut() {
            let qml = QML.replace("@PT@", &size.to_string());
            engine.load_data(&QByteArray::from(qml.as_str()), &QUrl::from(PROBE_URL));
        }
        if root_ok.load(Ordering::SeqCst) {
            app.pin_mut().exec();
        }
    });
    assert!(
        root_ok.load(Ordering::SeqCst),
        "probe failed to load:\n{captured}"
    );
    let shell: Vec<&str> = captured
        .lines()
        .filter(|line| !line.contains(DONE_MARKER))
        .filter(|line| line.contains(PROBE_URL) || line.contains("PromptSlotBanner"))
        .collect();
    assert!(
        shell.is_empty() && captured.contains(DONE_MARKER),
        "{captured}"
    );
}

const QML: &str = r#"
import QtQuick
import QtTest
import com.snitchwatch.shell

QtObject {
    id: probe

    readonly property int pointSize: @PT@
    readonly property var answers: ["Allow (Until firewall restarts)", "Deny", "Decide later"]
    readonly property var verdicts: ({ "Allow (Until firewall restarts)": "allow", "Deny": "deny", "Decide later": "later" })
    property var main: null
    property var banner: null
    property var sentinel: null
    property var failures: []
    property var notes: []
    property var sent: []
    property var reached: []
    property var heard: []
    property var steps: []
    property int step: 0
    property int ticks: 0
    property int holders: 0
    property string still: ""
    property bool stepping: false

    property QtObject statusStub: QtObject {
        property bool supported: true
        property bool held: false
        property string rowId: ""
        property string text: "/usr/lib64/firefox/firefox → detectportal.firefox.com has been waiting"
            + " for your answer for 1 min 5 s. 3 prompts are open; this is the oldest. Until you"
            + " answer, other new connections usually get the firewall's default action. Meanwhile"
            + " the firewall applied its default action 12 times (retries count again)."
    }
    property QtObject feedStub: QtObject {
        property bool ok: true
        function appBoundRulesFor(rowId) { return true; }
        function submitVerdict(rowId, choice, scope, duration, bindable) {
            probe.sent = probe.sent.concat([rowId + ":" + choice]);
            return true;
        }
        function decideLaterFor(rowId) { return true; }
        function decideLater(rowId) { probe.sent = probe.sent.concat([rowId + ":later"]); return true; }
    }
    property TestCase tc: TestCase { name: "inPlace"; when: false }

    function check(ok, what) { if (!ok) probe.failures.push(what); }
    function find(item, matches) {
        if (!item) return null;
        if (matches(item)) return item;
        for (let i = 0; i < item.children.length; ++i) {
            const hit = probe.find(item.children[i], matches);
            if (hit) return hit;
        }
        return null;
    }
    function button(text) {
        return probe.find(probe.banner, it => it.text === text && it.clicked !== undefined && it.visible);
    }
    // The rectangle of `item` in the window's content, where events are sent.
    function rect(item) {
        const p = item.mapToItem(probe.main.contentItem, 0, 0);
        return { x: p.x, y: p.y, w: item.width, h: item.height };
    }
    function centre(item) {
        const r = probe.rect(item);
        return { x: r.x + r.w / 2, y: r.y + r.h / 2 };
    }
    function contains(r, p) { return p.x >= r.x && p.x < r.x + r.w && p.y >= r.y && p.y < r.y + r.h; }
    // Real pointer events at a window point.
    function click(p, button) { probe.tc.mouseClick(probe.main.contentItem, p.x, p.y, button || Qt.LeftButton); }
    function doubleClick(p) { probe.tc.mouseDoubleClickSequence(probe.main.contentItem, p.x, p.y); }
    function tap(p) {
        const touch = probe.tc.touchEvent(probe.main.contentItem);
        touch.press(0, probe.main.contentItem, p.x, p.y).commit();
        touch.release(0, probe.main.contentItem, p.x, p.y).commit();
    }
    function wheel(p) { probe.tc.mouseWheel(probe.main.contentItem, p.x, p.y, 0, -120); }
    function hover(p) {
        probe.tc.mouseMove(probe.main.contentItem, p.x - 1, p.y);
        probe.tc.mouseMove(probe.main.contentItem, p.x, p.y);
    }

    function nextHolder() {
        const id = "1:" + (++probe.holders);
        probe.main.connectionsModelRef.applyServerMessageJson(JSON.stringify(
            { action: "insertConnectionRows", rows: [probe.row(id)] }));
        probe.statusStub.rowId = id;
    }
    function row(id) {
        return { id: id, process: "app", processPath: "/usr/bin/app", dstHost: "example.com",
                 dstIp: "1.1.1.1", dstPort: 443, protocol: "tcp", direction: "outgoing",
                 action: null, bytesSent: 0, bytesReceived: 0, startedAtMs: 1 };
    }
    function armed() {
        return probe.banner.armed && probe.button("Allow (Until firewall restarts)") !== null && probe.button("Allow (Until firewall restarts)").enabled;
    }
    // What a press is aimed by: the banner's items and the focus.
    function signature(item) {
        let out = item.visible + "," + item.enabled + "," + Math.round(item.x) + "," + Math.round(item.y) + ","
            + Math.round(item.width) + "," + Math.round(item.height) + ";";
        for (let i = 0; i < item.children.length; ++i) out += probe.signature(item.children[i]);
        return out;
    }
    function add(run, ready) { probe.steps.push({ run: run, ready: ready }); }

    // Enabled page controls (not the banner's) whose rectangle passes `matches`.
    function pageControls(matches) {
        const out = [];
        const walk = item => {
            if (item === probe.banner || item === probe.sentinel || !item.visible) return;
            if (item.enabled && (item.clicked !== undefined || item.cursorPosition !== undefined)
                    && item.width > 0 && item.height > 0 && matches(probe.rect(item)))
                out.push(item);
            for (let i = 0; i < item.children.length; ++i) walk(item.children[i]);
        };
        walk(probe.main.contentItem);
        return out;
    }

    // The holder text's viewport: what of it is on screen.
    function viewport() { return probe.banner.label.parent.parent; }

    // `above`: another banner sits over this one, which may then run short of
    // height at the minimum window.
    function layout(height, above) {
        probe.add(() => { probe.main.height = height; });
        probe.add(() => {
            const at = probe.pointSize + " pt, 500x" + height + (above ? ", under a banner" : "") + ": ";
            const inside = r => r.x >= 0 && r.y >= 0 && r.x + r.w <= probe.main.width + 0.5
                && r.y + r.h <= probe.main.height + 0.5;
            probe.check(probe.main.width === 500, at + "width " + probe.main.width);
            for (const name of probe.answers.concat(["Review"])) {
                const b = probe.button(name);
                if (!b) { probe.check(false, at + name + " is not in the banner"); continue; }
                probe.check(b.font.pointSize === probe.pointSize, at + name + " font " + b.font.pointSize);
                probe.check(inside(probe.rect(b)), at + name + " outside: " + JSON.stringify(probe.rect(b)));
            }
            const label = probe.banner.label;
            probe.check(label.font.pointSize === probe.pointSize, at + "holder font " + label.font.pointSize);
            probe.check(label.contentWidth <= label.width + 0.5, at + "holder line cut at the side");
            const view = probe.viewport();
            const shown = probe.rect(view);
            const text = probe.rect(label);
            // The first two lines carry "program → host".
            const two = 2 * label.contentHeight / Math.max(1, label.lineCount);
            probe.notes.push(at + "banner " + Math.round(probe.banner.height) + ", text " + Math.round(text.h)
                             + " shown " + Math.round(Math.min(shown.h, text.h)));
            if (above && height < 640) return;
            probe.check(shown.x >= 0 && shown.x + shown.w <= probe.main.width + 0.5 && text.y >= shown.y - 0.5
                        && text.y + two <= Math.min(shown.y + shown.h, probe.main.height) + 0.5,
                        at + "program and host not on screen: " + JSON.stringify(text));
            probe.check(inside(shown) || inside(text), at + "holder text runs off the window: " + JSON.stringify(shown));
            const end = () => { const t = probe.rect(label); return t.y + t.h; };
            const bottom = Math.min(shown.y + shown.h, probe.main.height) + 0.5;
            const middle = { x: shown.x + shown.w / 2, y: shown.y + Math.min(shown.h, text.h) / 2 };
            for (let i = 0; i < 40 && end() > bottom; ++i) { probe.wheel(middle); probe.tc.wait(50); }
            probe.tc.wait(600);
            probe.check(end() <= bottom, at + "the last line cannot be reached: ends at " + end() + " of " + bottom);
            if (view.contentY !== undefined) view.contentY = 0;
        });
    }

    Component.onCompleted: {
        try {
            setUp();
        } catch (e) {
            probe.failures.push("setUp failed: " + e + " at line " + e.lineNumber);
            probe.finish();
        }
    }

    function setUp() {
        const component = Qt.createComponent("qrc:/qt/qml/com/snitchwatch/shell/qml/main.qml");
        if (component.status !== Component.Ready) throw new Error("main.qml: " + component.errorString());
        probe.main = component.createObject(null, {});
        probe.main.width = 500;
        probe.main.height = 640;
        probe.main.visible = true;
        // Key events go to the window the TestCase is in.
        probe.tc.parent = probe.main.contentItem;
        probe.banner = probe.find(probe.main.contentItem, it => it.answeredRowId !== undefined);
        probe.banner.status = probe.statusStub;
        probe.banner.bridgeFeed = probe.feedStub;
        probe.banner.armDelayMs = 150;
        // The longest Allow label.
        Durations.defaultToken = "until_restart";

        // Startup may push onboarding; then a real page with rows to hit.
        probe.add(() => {}, () => probe.ticks > 8);
        probe.add(() => {
            probe.main.pageStack.clear();
            probe.main.pageStack.push(probe.main.globalDrawer.pages.connections.createObject(probe.main));
            const model = probe.main.connectionsModelRef;
            model.setGroupedMode(false);
            const rows = [];
            for (let i = 0; i < 30; ++i) rows.push(probe.row("2:" + i));
            model.applyServerMessageJson(JSON.stringify({ action: "insertConnectionRows", rows: rows }));
            probe.nextHolder();
            probe.statusStub.held = true;
        });
        probe.add(() => {}, () => probe.armed() && probe.ticks > 6);
        // With the bridge banner above, then without it, as when a prompt is
        // held: a held prompt means a connected bridge.
        probe.layout(400, true);
        probe.layout(640, true);
        probe.add(() => {
            const siblings = probe.banner.parent.children;
            for (let i = 0; i < siblings.length; ++i)
                if (siblings[i] !== probe.banner && siblings[i].z === 999) siblings[i].visible = false;
        });
        probe.add(() => {}, () => probe.armed() && probe.ticks > 6);
        probe.layout(400, false);
        probe.layout(640, false);

        // A second click on a just-answered button: nothing beneath gets it.
        for (const name of probe.answers) {
            probe.add(() => { probe.nextHolder(); });
            probe.add(() => {
                const b = probe.button(name);
                if (!b) return;
                const p = probe.centre(b);
                const under = probe.pageControls(r => probe.contains(r, p));
                for (const control of under) {
                    probe.notes.push(probe.pointSize + " pt: under " + name + ": '" + control.text + "' " + control);
                    if (control.clicked !== undefined) control.clicked.connect(() => probe.reached.push(name));
                }
                probe.sent = [];
                const holder = probe.statusStub.rowId;
                probe.click(p);
                probe.check(probe.sent.join() === holder + ":" + probe.verdicts[name],
                            name + ": sent " + JSON.stringify(probe.sent));
                probe.reached = [];
                probe.click(p);
                probe.doubleClick(p);
                probe.tap(p);
                probe.check(probe.reached.length === 0, name + ": a second click reached the page");
                probe.check(probe.sent.length === 1, name + ": a second click sent " + JSON.stringify(probe.sent));
            }, () => probe.armed() && probe.ticks > 3);
        }
        // Every real page control the banner covers: a click or touch on it stays
        // with the banner.
        probe.add(() => { probe.banner.armDelayMs = 100000; probe.nextHolder(); });
        probe.add(() => {
            const area = probe.rect(probe.banner);
            const mid = r => ({ x: r.x + r.w / 2, y: r.y + r.h / 2 });
            const covered = probe.pageControls(r => probe.contains(area, mid(r)) && mid(r).y < probe.main.height);
            probe.check(covered.length > 0, "no real page control under the banner: proves nothing");
            for (const control of covered) {
                const what = "'" + control.text + "' " + control;
                probe.notes.push(probe.pointSize + " pt: covered " + what);
                if (control.clicked !== undefined) control.clicked.connect(() => probe.reached.push(what));
                probe.reached = [];
                probe.click(mid(probe.rect(control)));
                probe.tap(mid(probe.rect(control)));
                probe.check(probe.reached.length === 0, "a click on the banner reached " + what);
                probe.check(control.activeFocus !== true, "a click on the banner focused " + what);
            }
            probe.banner.armDelayMs = 150;
            probe.nextHolder();
        });

        // The keyboard stays in the banner, on nothing that answers.
        const onAnswer = () => probe.answers.some(n => probe.button(n) !== null && probe.button(n) === probe.main.activeFocusItem);
        const inBanner = () => {
            for (let it = probe.main.activeFocusItem; it; it = it.parent) if (it === probe.banner) return true;
            return false;
        };
        for (const name of probe.answers) {
            let spot = null;
            probe.add(() => { probe.nextHolder(); });
            probe.add(() => {
                // The offscreen focus-in is queued until a synthetic key flushes it.
                probe.main.requestActivate();
                probe.tc.keyClick(Qt.Key_Shift);
                probe.button(name).forceActiveFocus(Qt.TabFocusReason);
            },
                      () => probe.main.active && probe.armed() && probe.ticks > 3);
            probe.add(() => {
                probe.check(probe.button(name).activeFocus, name + " did not take the focus");
                probe.sent = [];
                const holder = probe.statusStub.rowId;
                probe.tc.keyClick(Qt.Key_Space);
                probe.check(probe.sent.join() === holder + ":" + probe.verdicts[name],
                            "Space on " + name + " sent " + JSON.stringify(probe.sent));
                probe.check(inBanner() && !onAnswer(), "after " + name + " the focus is on " + probe.main.activeFocusItem);
                spot = probe.main.activeFocusItem;
                probe.nextHolder();
            }, () => probe.armed() && probe.ticks > 3);
            probe.add(() => {
                probe.check(probe.main.activeFocusItem === spot, "the next holder moved the focus off the spot");
                probe.sent = [];
                for (const key of [Qt.Key_Space, Qt.Key_Return, Qt.Key_Enter, Qt.Key_Select]) probe.tc.keyClick(key);
                probe.check(probe.sent.length === 0, "a key on the spot sent " + JSON.stringify(probe.sent));
                probe.tc.keyClick(Qt.Key_Tab);
                probe.check(probe.main.activeFocusItem === probe.button("Allow (Until firewall restarts)"),
                            "Tab from the spot reaches " + probe.main.activeFocusItem);
            }, () => probe.armed() && probe.ticks > 3);
        }
        // Focus that is elsewhere stays there when the holder changes.
        let field = null;
        probe.add(() => {
            probe.button("Allow (Until firewall restarts)").forceActiveFocus(Qt.TabFocusReason);
            field = probe.find(probe.main.pageStack, it => it.cursorPosition !== undefined && it.visible && it.enabled);
            probe.check(field !== null, "no page text field");
            if (field) field.forceActiveFocus();
            probe.nextHolder();
        }, () => probe.armed() && probe.ticks > 3);
        probe.add(() => {
            probe.check(probe.main.activeFocusItem === field, "the holder change took the focus from the page field: "
                        + probe.main.activeFocusItem);
        }, () => probe.armed() && probe.ticks > 3);

        // Every kind of event, over the banner and beside it.
        const kinds = {
            "left": p => probe.click(p), "right": p => probe.click(p, Qt.RightButton),
            "double": p => probe.doubleClick(p), "touch": p => probe.tap(p),
            "wheel": p => probe.wheel(p), "hover": p => probe.hover(p)
        };
        const got = (kind, p) => {
            probe.hover({ x: 1, y: probe.main.height - 1 });
            probe.heard = [];
            kinds[kind](p);
            // A touch moves no cursor: the HoverHandler's report is the mouse's.
            const out = probe.heard.some(what => kind !== "touch" || what !== "handler");
            // Close a context menu a right click opened.
            if (kind === "right") probe.tc.keyClick(Qt.Key_Escape);
            return out;
        };
        probe.add(() => {
            probe.sentinel = Qt.createQmlObject(
                'import QtQuick\n'
                + 'MouseArea {\n'
                + '    z: 500; anchors.fill: parent; acceptedButtons: Qt.AllButtons; hoverEnabled: true\n'
                + '    signal heard(string what)\n'
                + '    onPressed: heard("press")\n'
                + '    onWheel: heard("wheel")\n'
                + '    onPositionChanged: heard("move")\n'
                + '    onEntered: heard("enter")\n'
                + '    TapHandler { onTapped: parent.heard("tap") }\n'
                + '    HoverHandler { onPointChanged: if (hovered) parent.heard("handler") }\n'
                + '}', probe.main.contentItem);
            probe.sentinel.heard.connect(what => probe.heard.push(what));
        });
        const below = () => ({ x: probe.main.width / 2, y: probe.rect(probe.banner).y + probe.banner.height + 8 });
        const points = () => {
            const b = probe.rect(probe.banner);
            const out = { "heading": { x: b.x + 6, y: b.y + 6 },
                          "bottom edge": { x: b.x + b.w - 3, y: b.y + b.h - 2 },
                          "holder text": probe.centre(probe.viewport()) };
            for (const name of probe.answers) if (probe.button(name)) out["disabled " + name] = probe.centre(probe.button(name));
            const review = probe.button("Review");
            if (review) out["beside Review"] = { x: probe.rect(review).x + probe.rect(review).w + 2, y: probe.centre(review).y };
            return out;
        };
        // Room below the banner for the controls outside it.
        probe.add(() => { probe.main.height = 1400; });
        probe.add(() => { probe.nextHolder(); });
        probe.add(() => {
            probe.banner.armDelayMs = 100000;
            probe.nextHolder();
            for (const kind in kinds) {
                const all = points();
                for (const where in all) {
                    if (all[where].y >= probe.main.height) continue;
                    probe.check(!got(kind, all[where]), kind + " on the banner's " + where + " went through: "
                                + JSON.stringify(probe.heard));
                }
                probe.check(got(kind, below()), "positive control: " + kind + " below the banner was not heard");
            }
        });
        probe.add(() => { probe.main.height = 400; });
        probe.add(() => {
            const p = probe.centre(probe.viewport());
            probe.heard = [];
            for (let i = 0; i < 40; ++i) probe.wheel(p);
            for (let i = 0; i < 40; ++i) probe.tc.mouseWheel(probe.main.contentItem, p.x, p.y, 0, 120);
            probe.check(probe.heard.indexOf("wheel") < 0, "a wheel over the holder text reached the page");
        });
        probe.add(() => { probe.main.height = 1400; });
        // The next holder is read from its first line.
        probe.add(() => {
            probe.main.height = 400;
        });
        probe.add(() => {
            const view = probe.viewport();
            if (view.contentY === undefined || view.contentHeight <= view.height) return;
            view.contentY = view.contentHeight - view.height;
            probe.nextHolder();
            probe.check(view.contentY === 0, "the next holder starts scrolled: " + view.contentY);
        });
        probe.add(() => { probe.main.height = 1400; });
        // The holder text is still selectable and has its menu.
        probe.add(() => {
            const label = probe.banner.label;
            probe.tc.mouseDrag(label, 2, 4, label.width / 2, 0);
            probe.check(label.selectedText.length > 0, "the holder text cannot be selected");
            probe.tc.mouseClick(label, 4, 4, Qt.RightButton);
            probe.check(label.contextMenu !== null && label.contextMenu.visible, "no menu on the holder text");
            if (label.contextMenu) label.contextMenu.close();
        });
        let was = {};
        probe.add(() => { was = points(); probe.statusStub.held = false; }, () => probe.ticks > 10);
        // The same spot, with the banner gone.
        probe.add(() => {
            for (const kind in kinds)
                probe.check(got(kind, was["holder text"]), "with the banner hidden, " + kind + " was not heard");
            probe.sentinel.destroy();
            probe.statusStub.held = true;
            probe.banner.armDelayMs = 150;
            probe.main.height = 640;
            probe.nextHolder();
        });

        probe.ticker.running = true;
    }

    // A hang still reports: quit, and the missing marker fails the test.
    property Timer watchdog: Timer {
        interval: 100000
        running: true
        onTriggered: {
            probe.failures.push("watchdog: stuck at step " + probe.step + " of " + probe.steps.length);
            probe.finish();
        }
    }

    property Timer ticker: Timer {
        interval: 50
        repeat: true
        onTriggered: {
            if (probe.stepping) return;
            if (!probe.main.active) probe.main.requestActivate();
            const next = probe.steps[probe.step];
            // A step runs once the tree has held still for a tick.
            const now = probe.signature(probe.banner) + probe.main.activeFocusItem;
            const held = now === probe.still;
            probe.still = now;
            const ready = ++probe.ticks > 2 && held && (!next.ready || next.ready());
            if (!ready && probe.ticks < 300) return;
            if (!ready) probe.failures.push("never ready for step " + probe.step);
            probe.ticks = 0;
            probe.stepping = true;
            try {
                if (ready) next.run();
            } catch (e) {
                probe.failures.push("step " + probe.step + ": " + e);
            }
            probe.step += 1;
            probe.stepping = false;
            if (probe.step === probe.steps.length || !ready) finish();
        }
    }

    // `main.qml` refuses to close (it hides to the tray), which blocks
    // Qt.quit(), so drop the window first.
    function finish() {
        probe.ticker.stop();
        probe.watchdog.stop();
        if (probe.main) probe.main.destroy();
        probe.main = null;
        probe.quitter.start();
    }
    property Timer quitter: Timer {
        interval: 200
        onTriggered: {
            if (probe.failures.length > 0)
                console.warn("in-place probe: " + probe.failures.join("\n  ") + "\nNOTES " + probe.notes.join("\n  "));
            else
                console.warn("PROMPT_BANNER_IN_PLACE_DONE " + probe.notes.join(" | "));
            Qt.quit();
        }
    }
}
"#;
