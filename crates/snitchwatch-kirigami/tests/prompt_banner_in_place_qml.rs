//! `PromptSlotBanner.qml` where it really sits: the real `main.qml`, over a
//! real page, at the minimum window width and at three font sizes.
//!
//!   * The program and destination and every answer are inside the window, at
//!     both heights, under the daemon-health banner or not, for short and very
//!     long names. With them off the window, nothing answers.
//!   * No answer moves from one prompt to the next, and the area of an
//!     answered last prompt keeps pointer input for one double-click.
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
    property int reviews: 0
    property int enabledChanges: 0
    // Not a property: counted from inside the banner's bindings.
    readonly property var counts: ({ reads: 0 })
    property bool later: true
    property bool freeOnAnswer: false
    // Whether an answer can be queued at all.
    property bool queue: true

    // What the daemon-health banner says of a problem (daemon_health_model.rs).
    readonly property string healthProblem: "Daemon or firewall issue reported — see Daemon Health for details"
    readonly property var names: ({
        "ordinary": { path: "/usr/bin/app", host: "example.com" },
        "long": { path: "/opt/vendor-with-a-long-name/releases/2026.12.24/lib/helpers/background-sync-agent",
                  host: "telemetry-ingest.eu-central-1.internal.analytics.vendor-with-a-long-name.example.com" },
        "unknown": { path: null, host: "example.com" }
    })
    property string firstProse: ""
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
        function appBoundRulesFor(rowId) { probe.counts.reads += 1; return true; }
        function submitVerdict(rowId, choice, scope, duration, bindable) {
            if (!probe.queue) return false;
            probe.sent = probe.sent.concat([rowId + ":" + choice]);
            // The last prompt: the slot is free at once.
            if (probe.freeOnAnswer) probe.statusStub.held = false;
            return true;
        }
        function decideLaterFor(rowId) { return probe.later; }
        function decideLater(rowId) { if (!probe.queue) return false; probe.sent = probe.sent.concat([rowId + ":later"]); return true; }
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

    function nextHolder(names) {
        const id = "1:" + (++probe.holders);
        probe.main.connectionsModelRef.applyServerMessageJson(JSON.stringify(
            { action: "insertConnectionRows", rows: [probe.row(id, names)] }));
        probe.statusStub.rowId = id;
    }
    function row(id, names) {
        const n = probe.names[names || "ordinary"];
        return { id: id, process: "app", processPath: n.path, dstHost: n.host,
                 dstIp: "1.1.1.1", dstPort: 443, protocol: "tcp", direction: "outgoing",
                 action: null, bytesSent: 0, bytesReceived: 0, startedAtMs: 1 };
    }
    function armed() {
        return probe.banner.armed && probe.button("Allow (Until firewall restarts)") !== null && probe.button("Allow (Until firewall restarts)").enabled;
    }
    // What a press is aimed by: the banner's items and the focus.
    function signature(item) {
        let out = (item === probe.banner ? probe.rect(item).y + ";" : "") + item.visible + "," + item.enabled + "," + Math.round(item.x) + "," + Math.round(item.y) + ","
            + Math.round(item.width) + "," + Math.round(item.height) + ";";
        for (let i = 0; i < item.children.length; ++i) out += probe.signature(item.children[i]);
        return out;
    }
    function add(run, ready) { probe.steps.push({ run: run, ready: ready }); }
    function named(name) { return probe.find(probe.banner, it => it.objectName === name); }
    function inBanner(item) {
        for (let it = item; it; it = it.parent) if (it === probe.banner) return true;
        return false;
    }
    // The offscreen focus-in is queued until a synthetic key flushes it.
    function activate() { probe.main.requestActivate(); probe.tc.keyClick(Qt.Key_Shift); }
    // The daemon-health banner: the sibling whose action is "Details".
    function health() {
        const siblings = probe.banner.parent.children;
        for (let i = 0; i < siblings.length; ++i) {
            const s = siblings[i];
            if (s.actions !== undefined && s.actions.length === 1 && s.actions[0].text === "Details") return s;
        }
        return null;
    }
    // That banner alone above the prompt, or nothing: a held prompt means a
    // connected bridge, so the bridge banner is never there with it.
    function setAbove(text) {
        const siblings = probe.banner.parent.children;
        for (let i = 0; i < siblings.length; ++i)
            if (siblings[i] !== probe.banner && siblings[i].z === 999) siblings[i].visible = false;
        const health = probe.health();
        probe.check(health !== null, "no daemon-health banner");
        if (health && text !== "") {
            health.text = text;
            health.visible = true;
        }
    }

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

    // What Review opened over the page, shut again.
    // A control the banner covers can lie under Review, which then opens a
    // sheet over everything: close it, or the next clicks prove nothing.
    function dismissReview() {
        const window = probe.banner.Window.contentItem;
        const opened = Array.from(window.children).some(c => Array.from(c.children).some(
            k => k.visible && String(k).indexOf("PromptReviewSheet") >= 0));
        if (opened) probe.closeReview();
    }
    function closeReview() {
        const open = () => {
            const it = probe.find(probe.banner.Window.contentItem, it => it.objectName === "reviewDecision");
            // Its column: this window's own feed is down, so it shows no answers.
            return it !== null && it.parent.visible && it.rowId === probe.banner.rowId;
        };
        probe.tc.wait(600);
        probe.check(open(), "Review opened nothing");
        probe.tc.keyClick(Qt.Key_Escape);
        probe.tc.wait(600);
        probe.check(!open(), "Escape leaves what Review opened");
    }

    // The holder text's viewport: what of it is on screen.
    function viewport() { return probe.banner.label.parent.parent; }

    // The line that stands for names too long to show (the identity test
    // covers what may be cut).
    function tooLong() {
        const note = probe.named("holderNote");
        return note !== null && note.visible && note.text.startsWith("Too long");
    }

    // One layout case: the holder's names, under the health banner or not.
    function layout(height, above, names) {
        const at = probe.pointSize + " pt, 500x" + height + (above ? ", under the health banner" : "")
            + ", " + names + " names: ";
        probe.add(() => {
            probe.main.height = height;
            probe.setAbove(above ? probe.healthProblem : "");
            probe.nextHolder(names);
        });
        probe.add(() => {
            probe.activate();
            const inside = r => r.x >= -0.5 && r.y >= -0.5 && r.x + r.w <= probe.main.width + 0.5
                && r.y + r.h <= probe.main.height + 0.5;
            probe.check(probe.main.width === 500, at + "width " + probe.main.width);
            const n = probe.names[names];
            const ends = { "holderProgram": n.path, "holderDestination": n.host + ":443" };
            // One line of room has none for the note, so no name is cut there.
            const off = probe.tooLong();
            probe.check(off === (probe.pointSize === 24 && height === 400 && above),
                        at + "too long: " + off);
            for (const what in ends) {
                if (off) break;
                const l = probe.named(what);
                if (!l) { probe.check(false, at + "no " + what); continue; }
                const r = probe.rect(l);
                probe.check(l.visible && inside(r) && r.h >= l.implicitHeight - 0.5,
                            at + what + " not on screen whole: " + JSON.stringify(r));
                const drawn = l.text.replace(/\n|\u200e/g, "").replace(/^→ /, "");
                // A cut program keeps its first folder before the "…".
                const at_ = drawn.indexOf("…");
                const cut = at_ >= 0;
                probe.check(cut ? ends[what].startsWith(drawn.slice(0, at_)) && ends[what].endsWith(drawn.slice(at_ + 1))
                            : drawn === ends[what],
                            at + what + " says '" + l.text + "'");
                probe.check(!cut || names === "long", at + what + " is cut");
                probe.check(!l.truncated && l.contentWidth <= l.width + 0.5, at + what + " overflows");
                probe.check(l.textFormat === Text.PlainText, at + what + " format");
                probe.check(l.font.pointSize === probe.pointSize, at + what + " font " + l.font.pointSize);
                for (const name of probe.answers) {
                    const b = probe.button(name);
                    probe.check(b !== null && probe.rect(b).y >= r.y + r.h - 0.5,
                                at + what + " does not come before " + name);
                }
            }
            for (const name of probe.answers.concat(["Review"])) {
                const b = probe.button(name);
                if (!b) { probe.check(false, at + name + " is not in the banner"); continue; }
                probe.check(b.font.pointSize === probe.pointSize, at + name + " font " + b.font.pointSize);
                probe.check(inside(probe.rect(b)), at + name + " outside: " + JSON.stringify(probe.rect(b)));
                probe.check(b.enabled === (name === "Review" || !off), at + name + " enabled: " + b.enabled);
            }
            // The waiting-time prose comes last and scrolls, in what is left.
            const label = probe.banner.label;
            const view = probe.viewport();
            const top = probe.rect(view);
            const line = label.contentHeight / Math.max(1, label.lineCount);
            probe.notes.push(at + "banner top " + Math.round(probe.rect(probe.banner).y) + ", height "
                             + Math.round(probe.banner.height) + ", prose viewport " + Math.round(view.height));
            if (view.height < line) return;
            probe.check(top.y + top.h <= probe.main.height + 0.5, at + "prose viewport runs off the window");
            if (!view.interactive) return;
            const bar = probe.find(view, it => it.orientation === Qt.Vertical && it.policy !== undefined);
            probe.check(bar !== null && probe.rect(label).x + label.width <= probe.rect(bar).x + 0.5,
                        at + "the scroll bar covers the text");
            const end = () => { const t = probe.rect(label); return t.y + t.h; };
            const bottom = top.y + top.h + 0.5;
            const middle = { x: top.x + top.w / 2, y: top.y + top.h / 2 };
            for (let i = 0; i < 60 && end() > bottom; ++i) { probe.wheel(middle); probe.tc.wait(50); }
            probe.tc.wait(600);
            probe.check(end() <= bottom, at + "the wheel cannot reach the last line: " + end() + " of " + bottom);
            view.contentY = 0;
            // And by keyboard, after Review in the Tab order.
            probe.button("Review").forceActiveFocus(Qt.TabFocusReason);
            probe.tc.keyClick(Qt.Key_Tab);
            probe.check(probe.main.activeFocusItem === view, at + "Tab from Review reaches "
                        + probe.main.activeFocusItem);
            probe.check(String(view.Accessible.name) !== "", at + "the scrolling text has no name");
            for (let i = 0; i < 60 && end() > bottom; ++i) probe.tc.keyClick(Qt.Key_Down);
            probe.check(end() <= bottom, at + "Down cannot reach the last line");
            probe.tc.keyClick(Qt.Key_Home);
            probe.check(view.contentY === 0, at + "Home leaves " + view.contentY);
            probe.tc.keyClick(Qt.Key_End);
            probe.check(end() <= bottom, at + "End cannot reach the last line");
            view.contentY = 0;
        }, () => (probe.armed() || probe.tooLong()) && probe.ticks > 6);
    }

    // No answer (nor Review) moves between prompts, whatever Allow says and
    // whether "Decide later" is offered.
    function steady(width) {
        const seen = {};
        const rows = {};
        const all = probe.answers.concat(["Review"]);
        const states = [["until_restart", "ordinary"], ["forever", "ordinary"],
                        ["until_restart", "unknown"], ["for_5_minutes", "ordinary"]];
        for (const later of [true, false]) {
            for (const state of states) {
                const at = probe.pointSize + " pt, " + width + " wide, " + state.join(" ")
                    + (later ? "" : ", no Decide later") + ": ";
                probe.add(() => {
                    probe.main.width = width;
                    probe.main.height = 640;
                    probe.later = later;
                    Durations.defaultToken = state[0];
                    probe.nextHolder(state[1]);
                });
                probe.add(() => {
                    for (const name of all) {
                        const b = name.startsWith("Allow")
                            ? probe.find(probe.banner, it => String(it.text).startsWith("Allow")
                                         && it.clicked !== undefined && it.visible)
                            : probe.button(name);
                        if (name === "Decide later" && !later) {
                            probe.check(b === null, at + "Decide later is shown");
                            continue;
                        }
                        if (!b) { probe.check(false, at + name + " is not there"); continue; }
                        const r = probe.rect(b);
                        const now = [r.x, r.y, r.w, r.h].map(Math.round).join(",");
                        rows[Math.round(r.y)] = true;
                        if (seen[name] === undefined) seen[name] = now;
                        probe.check(seen[name] === now, at + name + " moved from " + seen[name] + " to " + now);
                    }
                }, () => probe.banner.armed && probe.ticks > 4);
            }
        }
        probe.add(() => {
            probe.notes.push(probe.pointSize + " pt, " + width + " wide: answers on "
                             + Object.keys(rows).length + " row(s)");
            probe.main.width = 500;
            probe.later = true;
            Durations.defaultToken = "until_restart";
            probe.nextHolder();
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
        probe.firstProse = probe.statusStub.text;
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
        for (const height of [400, 640])
            for (const above of [true, false])
                for (const names of ["ordinary", "long"])
                    probe.layout(height, above, names);
        probe.add(() => { probe.main.height = 640; probe.setAbove(""); });
        for (const width of [500, 900, 1400])
            probe.steady(width);
        // The health banner moving the answers turns them off once, and on
        // once the arming delay has passed; the waiting time moving on doesn't.
        let deny = null;
        // At 24 pt, 400 high under that banner has one line, which cuts no name.
        probe.add(() => {
            probe.main.height = probe.pointSize === 24 ? 480 : 400;
            probe.banner.armDelayMs = 1500;
            probe.nextHolder();
        });
        probe.add(() => {
            for (const name of ["Allow (Until firewall restarts)", "Deny"])
                probe.button(name).enabledChanged.connect(() => probe.enabledChanges += 1);
            // A press on Deny that the banner moves under.
            deny = probe.centre(probe.button("Deny"));
            probe.sent = [];
            probe.tc.mousePress(probe.main.contentItem, deny.x, deny.y);
            probe.health().text = probe.healthProblem;
            probe.health().visible = true;
        }, () => probe.armed() && probe.ticks > 3);
        probe.add(() => {
            probe.tc.mouseRelease(probe.main.contentItem, deny.x, deny.y);
            probe.check(probe.sent.length === 0, "released after the answers moved, sent " + JSON.stringify(probe.sent));
            probe.click(deny);
            probe.check(probe.sent.length === 0, "Deny's old spot, just after the move, sent "
                        + JSON.stringify(probe.sent));
        }, () => probe.ticks > 6);
        probe.add(() => {
            probe.check(probe.enabledChanges === 4, "the health banner arriving toggled two answers "
                        + probe.enabledChanges + " times, not 4");
            probe.enabledChanges = 0;
            deny = probe.centre(probe.button("Deny"));
            probe.health().visible = false;
        }, () => probe.armed() && probe.ticks > 6);
        probe.add(() => {
            probe.sent = [];
            probe.click(deny);
            probe.check(probe.sent.length === 0, "just after the health banner left, sent "
                        + JSON.stringify(probe.sent));
        }, () => probe.ticks > 6);
        probe.add(() => {
            probe.check(probe.enabledChanges === 4, "the health banner leaving toggled two answers "
                        + probe.enabledChanges + " times, not 4");
            probe.enabledChanges = 0;
            // Wider, the answers reflow where they are.
            probe.main.width = 900;
        }, () => probe.armed() && probe.ticks > 6);
        probe.add(() => {
            probe.sent = [];
            probe.click(probe.centre(probe.button("Deny")));
            probe.check(probe.sent.length === 0, "just after the answers reflowed, sent "
                        + JSON.stringify(probe.sent));
        }, () => probe.ticks > 3);
        probe.add(() => { probe.main.width = 500; }, () => probe.armed());
        probe.add(() => {
            probe.enabledChanges = 0;
            probe.statusStub.text = "app → example.com has been waiting for your answer for 59 s.";
        }, () => probe.armed() && probe.ticks > 6);
        probe.add(() => { probe.statusStub.text = probe.firstProse; }, () => probe.ticks > 10);
        probe.add(() => {
            probe.check(probe.enabledChanges === 0, "the prose changing toggled an answer "
                        + probe.enabledChanges + " times");
            probe.health().visible = true;
        }, () => probe.ticks > 10);
        // Pushed off the window: nothing answers, Review still works, and back
        // on it the arming delay runs again.
        probe.add(() => {
            probe.banner.reviewRequested.connect(() => probe.reviews += 1);
            probe.banner.armDelayMs = 1500;
            probe.nextHolder();
        });
        probe.add(() => {
            probe.health().text = probe.healthProblem + (" " + probe.healthProblem).repeat(40);
        }, () => probe.armed() && probe.ticks > 3);
        probe.add(() => {
            probe.activate();
            const l = probe.named("holderDestination");
            probe.check(l !== null && probe.rect(l).y + probe.rect(l).h > probe.main.height,
                        "the forced case does not push the destination off the window");
            probe.sent = [];
            for (const name of probe.answers) {
                const b = probe.button(name);
                probe.check(b !== null && !b.enabled, name + " is enabled with the destination off the window");
                if (!b) continue;
                probe.click(probe.centre(b));
                b.forceActiveFocus(Qt.TabFocusReason);
                probe.tc.keyClick(Qt.Key_Space);
                probe.tc.keyClick(Qt.Key_Select);
                b.clicked();
            }
            probe.check(probe.sent.length === 0, "off the window, sent " + JSON.stringify(probe.sent));
        }, () => probe.ticks > 40);
        probe.add(() => { probe.health().text = probe.healthProblem; }, () => probe.ticks > 3);
        probe.add(() => {
            const b = probe.button("Deny");
            probe.check(b !== null && !b.enabled, "Deny is enabled the moment the destination is back");
        });
        probe.add(() => {
            probe.check(probe.armed(), "never armed once back on the window");
            probe.health().text = probe.healthProblem + (" " + probe.healthProblem).repeat(40);
        }, () => probe.armed() && probe.ticks > 3);
        probe.add(() => {
            probe.activate();
            const review = probe.button("Review");
            probe.check(review !== null && review.enabled, "Review is disabled with the destination off the window");
            probe.reviews = 0;
            review.forceActiveFocus(Qt.TabFocusReason);
            probe.tc.keyClick(Qt.Key_Space);
            probe.check(probe.reviews === 1, "Review emitted " + probe.reviews + " times");
            probe.closeReview();
            probe.banner.armDelayMs = 150;
        }, () => probe.ticks > 6);
        // Back over a real page with rows to hit, with nothing above.
        probe.add(() => {
            probe.main.pageStack.clear();
            probe.main.pageStack.push(probe.main.globalDrawer.pages.connections.createObject(probe.main));
            probe.setAbove("");
            probe.main.height = 640;
            probe.nextHolder();
        });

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
                probe.dismissReview();
                probe.tap(mid(probe.rect(control)));
                probe.dismissReview();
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
        });
        // The last prompt answered: its area keeps pointer input for one
        // double-click, and no longer. The keyboard is never held up.
        const prompt = () => {
            probe.freeOnAnswer = false;
            probe.banner.armDelayMs = 150;
            probe.statusStub.held = true;
            probe.nextHolder();
        };
        const answerLast = () => {
            const p = probe.centre(probe.button("Deny"));
            probe.freeOnAnswer = true;
            probe.sent = [];
            probe.click(p);
            probe.check(probe.sent.length === 1 && !probe.banner.visible, "the last answer: " + probe.sent);
            return p;
        };
        const pointerKinds = ["left", "right", "double", "touch", "wheel", "hover"];
        probe.add(prompt);
        probe.add(() => {
            probe.activate();
            const p = answerLast();
            for (const kind of pointerKinds)
                probe.check(!got(kind, p), "just after the last answer, " + kind + " went through: "
                            + JSON.stringify(probe.heard));
            const field = probe.find(probe.main.pageStack, it => it.cursorPosition !== undefined && it.readOnly === false
                                     && it.visible && it.enabled);
            field.forceActiveFocus();
            field.text = "";
            probe.tc.keyClick(Qt.Key_A);
            probe.check(field.text === "a", "just after the last answer the keyboard typed '" + field.text + "'");
            field.text = "";
            // A new prompt inside the interval is not covered by the old area.
            probe.freeOnAnswer = false;
            probe.statusStub.held = true;
            probe.nextHolder();
        }, () => probe.armed() && probe.ticks > 3);
        probe.add(() => {
            probe.reviews = 0;
            probe.click(probe.centre(probe.button("Review")));
            probe.check(probe.reviews === 1, "Review of the next prompt is covered");
            probe.closeReview();
        });
        probe.add(prompt);
        probe.add(() => {
            const p = answerLast();
            probe.tc.wait(Qt.styleHints.mouseDoubleClickInterval + 200);
            for (const kind of pointerKinds)
                probe.check(got(kind, p), "a double-click interval later, " + kind + " is still swallowed");
        }, () => probe.armed() && probe.ticks > 3);
        probe.add(prompt);
        probe.add(() => {
            const p = probe.centre(probe.button("Deny"));
            probe.statusStub.held = false;
            for (const kind of pointerKinds)
                probe.check(got(kind, p), "hidden without an answer, " + kind + " was swallowed");
        }, () => probe.armed() && probe.ticks > 3);
        // Nor when the answer could not be sent.
        for (const name of ["Deny", "Decide later"]) {
            probe.add(prompt);
            probe.add(() => {
                const p = probe.centre(probe.button(name));
                probe.queue = false;
                probe.click(p);
                probe.queue = true;
                probe.statusStub.held = false;
                for (const kind of pointerKinds)
                    probe.check(got(kind, p), "after an unsent " + name + ", " + kind + " was swallowed");
            }, () => probe.armed() && probe.ticks > 3);
        }
        // Hidden, the model changing is not read.
        probe.add(() => {
            probe.counts.reads = 0;
            probe.main.connectionsModelRef.applyServerMessageJson(JSON.stringify(
                { action: "updateConnectionRows", rows: [probe.row(probe.statusStub.rowId, "long")] }));
            probe.check(probe.counts.reads === 0, "hidden, the banner read the model " + probe.counts.reads + " times");
        }, () => probe.ticks > 6);
        // The focus after an answer is on a named, outlined row; when the
        // banner goes it returns to where it was.
        let before = null;
        probe.add(prompt);
        probe.add(() => {
            probe.activate();
            before = probe.find(probe.main.pageStack, it => it.cursorPosition !== undefined && it.readOnly === false
                                && it.visible && it.enabled);
            before.forceActiveFocus();
            probe.button("Deny").forceActiveFocus(Qt.TabFocusReason);
            probe.tc.keyClick(Qt.Key_Space);
            const spot = probe.main.activeFocusItem;
            probe.check(probe.inBanner(spot) && String(spot.Accessible.name) !== "",
                        "after an answer the focus is on an unnamed " + spot);
            const ring = probe.named("answersFocus");
            probe.check(ring !== null && ring.visible, "the focused row shows nothing");
            probe.statusStub.held = false;
        }, () => probe.armed() && probe.ticks > 3);
        // Once a double-click interval has passed.
        probe.add(() => {
            probe.check(probe.main.activeFocusItem === before, "with the banner gone the focus is on "
                        + probe.main.activeFocusItem);
        }, () => probe.main.activeFocusItem === before);
        probe.add(() => {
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
        interval: 170000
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
