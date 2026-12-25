//! Answering from the banner and the sheet its Review opens: the keyboard
//! reads the request before it can reach an answer off screen; a second click
//! or press never lands somewhere new; one answer per waiting request, checked
//! right before it is sent.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};

#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

const PROBE_URL: &str = "qrc:/prompt_banner_review_input_probe.qml";
const DONE_MARKER: &str = "PROMPT_BANNER_REVIEW_INPUT_DONE";

#[test]
fn the_banner_and_its_sheet_take_one_readable_answer() {
    init_headless_qt_env();
    let mut app = QGuiApplication::new();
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
            [
                "probe:",
                PROBE_URL,
                "PromptReviewSheet",
                "PromptSlotBanner",
                "PendingDecisionSheet",
                "AnsweredRows",
            ]
            .iter()
            .any(|m| line.contains(m))
        })
        .collect();
    assert!(
        errors.is_empty() && captured.contains(DONE_MARKER),
        "{}\n{}",
        errors.join("\n"),
        if errors.is_empty() { &captured } else { "" }
    );
}

const QML: &str = r##"
import QtQuick
import QtQuick.Controls as Controls
import QtTest
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Controls.ApplicationWindow {
    id: probe
    visible: true
    width: 1600
    height: 400

    property var failures: []
    property var steps: []
    property int step: 0
    property int stalls: 0
    property int ticks: 0
    property var sent: []
    property int page: 0
    property int layouts: 0
    property var at: ({})
    property double answered: 0

    readonly property string longPath: "/opt/x/" + "segment/".repeat(250) + "agent"
    readonly property string longHost: "x".repeat(60) + "." + "y".repeat(60) + ".paypal-evil.com"

    QtObject {
        id: feedStub
        property bool ok: true
        property bool accept: true
        function submitVerdict(rowId, choice, scope, duration, bindable) {
            probe.sent.push(rowId + " " + choice);
            return feedStub.accept;
        }
        function appBoundRulesFor(rowId) { return true; }
        function decideLaterFor(rowId) { return true; }
        function decideLater(rowId) { probe.sent.push(rowId + " later"); return feedStub.accept; }
    }
    QtObject {
        id: statusStub
        property bool supported: true
        property bool held: false
        property string rowId: ""
        property string text: "app has been waiting for your answer."
    }
    ConnectionsModel { id: connModel }
    // Holds one row at a time, so no other row's repaint says it went.
    ConnectionsModel { id: loneModel }
    // A model that stops holding a row as pending with no signal.
    QtObject {
        id: quietModel
        // A field of a plain object: changing it re-evaluates no binding.
        readonly property var box: ({ waiting: true })
        property int pendingCount: 1
        function isPendingRow(id) { return quietModel.box.waiting; }
        function rowDetailsJson(id) { return connModel.rowDetailsJson(id); }
        function inlineDurationFor(id, choice, appBound, token) { return "always"; }
        function inlineDenyFor(id, appBound) { return "until_restart"; }
    }

    // What a click meant for something above would reach.
    MouseArea {
        anchors.fill: parent
        onPressed: probe.page += 1
    }
    PromptSlotBanner {
        id: banner
        width: probe.width
        status: statusStub
        model: connModel
        bridgeFeed: feedStub
        armDelayMs: 1
        onReviewRequested: rowId => sheet.show(rowId)
        onNamesChanged: probe.layouts += 1
    }
    PromptReviewSheet {
        id: sheet
        model: connModel
        bridgeFeed: feedStub
        answers: banner
    }
    TextEdit { id: sink; visible: false; textFormat: TextEdit.PlainText }
    TestCase { id: tc; name: "input"; when: false }

    function check(ok, what) { if (!ok) probe.failures.push(what); }
    function find(item, match) {
        if (!item) return null;
        if (match(item)) return item;
        for (let i = 0; i < item.children.length; ++i) {
            const found = probe.find(item.children[i], match);
            if (found) return found;
        }
        return null;
    }
    function button(root, text) {
        return probe.find(root, it => it.clicked !== undefined && it.visible && String(it.text).startsWith(text));
    }
    function shown() {
        const texts = [];
        const walk = item => {
            if (!item.visible) return;
            if (item.text !== undefined && item.truncated !== true) texts.push(String(item.text));
            for (let i = 0; i < item.children.length; ++i) walk(item.children[i]);
        };
        walk(sheet.contentItem);
        return texts.join("\n");
    }
    function row(id, action, path, host) {
        return { id: id, process: "agent", processPath: path || "/usr/bin/agent", dstHost: host || "example.com",
                 dstIp: "1.1.1.1", dstPort: 443, protocol: "tcp", direction: "outgoing", action: action,
                 bytesSent: 0, bytesReceived: 0, startedAtMs: 1 };
    }
    function insert(id, action, path, host) {
        connModel.applyServerMessageJson(JSON.stringify({ action: "insertConnectionRows",
                                                          rows: [probe.row(id, action, path, host)] }));
    }
    function update(rows) {
        connModel.applyServerMessageJson(JSON.stringify({ action: "updateConnectionRows", rows: rows }));
    }
    function add(run, ready) { probe.steps.push({ run: run, ready: ready }); }
    function armed() {
        return sheet.opened && sheet.decision.armed && sheet.decision.settled && probe.ticks > 3;
    }
    function closeSheet() {
        probe.add(() => sheet.close());
        probe.add(() => {}, () => !sheet.visible);
    }
    function hold(id) { statusStub.held = true; statusStub.rowId = id; }

    // The sheet's scrolling area.
    function flick() {
        for (let it = sheet.decision.parent; it; it = it.parent)
            if (it.contentY !== undefined) return it;
        return null;
    }
    // Whether all of `item` is in the sheet's viewport and the window.
    function inView(item) {
        const view = probe.flick();
        const r = item.mapToItem(view, 0, 0), w = item.mapToItem(null, 0, 0);
        return r.y >= -0.5 && r.y + item.height <= view.height + 0.5
            && w.y >= -0.5 && w.y + item.height <= probe.height + 0.5;
    }
    function scrolls(key) {
        const before = probe.flick().contentY;
        tc.keyClick(key);
        return probe.flick().contentY - before;
    }
    // Tabs until the focus is on the button, checking each stop in the sheet
    // is on screen.
    function tabTo(text) {
        for (let i = 0; i < 8; ++i) {
            probe.add(() => {
                if (probe.at.found) return;
                tc.keyClick(Qt.Key_Tab);
            });
            probe.add(() => {
                const item = probe.activeFocusItem;
                if (probe.at.found || !item) return;
                let inside = false;
                for (let it = item; it; it = it.parent)
                    if (it === probe.flick().contentItem) inside = true;
                if (inside)
                    probe.check(probe.inView(item), "focused off screen: " + item + " '" + item.text + "'");
                probe.at.found = item === probe.button(sheet.decision, text);
            }, () => probe.ticks > 3);
        }
        probe.add(() => {
            probe.check(probe.at.found === true, "Tab never reaches " + text);
            probe.at.found = false;
        });
    }

    function keyboard() {
        probe.add(() => {
            probe.insert("1:k", null, probe.longPath, probe.longHost);
            sheet.show("1:k");
        });
        probe.add(() => {
            const request = sheet.decision.request;
            const all = probe.longPath + " wants to connect to " + probe.longHost + ":443";
            probe.check(probe.activeFocusItem === request, "the keyboard starts on " + probe.activeFocusItem);
            probe.check(request.Accessible.name === all, "the request is named " + request.Accessible.name);
            const view = probe.flick();
            probe.check(view.contentHeight > view.height * 2, "nothing to scroll: proves nothing");
            const top = request.mapToItem(view, 0, 0).y;
            probe.check(top >= -0.5 && top < view.height, "the request starts at " + top);
            probe.check(probe.scrolls(Qt.Key_Down) > 0, "Down scrolls nothing");
            probe.check(probe.scrolls(Qt.Key_PageDown) > view.height / 2, "PageDown scrolls too little");
            probe.check(probe.scrolls(Qt.Key_Up) < 0, "Up scrolls nothing");
            probe.check(probe.scrolls(Qt.Key_PageUp) < 0, "PageUp scrolls nothing");
            tc.keyClick(Qt.Key_End);
            const later = probe.button(sheet.decision, "Allow");
            probe.check(probe.inView(later), "End leaves the answers out of view at " + view.contentY);
            tc.keyClick(Qt.Key_Home);
            const home = request.mapToItem(view, 0, 0).y;
            probe.check(home >= -0.5 && home < view.height, "Home leaves the request at " + home);
        }, probe.armed);
        probe.tabTo("Allow");
        // A shorter window, and the focused answer is still on screen.
        probe.add(() => probe.height = 330);
        probe.add(() => {
            probe.check(probe.inView(probe.activeFocusItem), "resized, the focused answer is off screen");
            probe.height = 400;
        }, () => probe.ticks > 10);
        // Scrolled back to read, no answer keeps the keyboard out of view.
        probe.add(() => tc.keyClick(Qt.Key_Home), () => probe.ticks > 10);
        probe.add(() => {
            probe.check(probe.activeFocusItem === sheet.decision.request,
                        "scrolled away, the focus stays on " + probe.activeFocusItem);
            probe.sent = [];
            tc.keyClick(Qt.Key_Space);
            probe.check(probe.sent.length === 0, "Space off the answers sent " + probe.sent.join());
        }, () => probe.ticks > 5);
        // The wheel too.
        probe.tabTo("Deny");
        probe.add(() => {
            for (let i = 0; i < 40; ++i)
                tc.mouseWheel(sheet.contentItem, sheet.contentItem.width / 2, sheet.contentItem.height / 2, 0, 120);
        });
        probe.add(() => {
            const focus = probe.activeFocusItem;
            probe.check(focus !== probe.button(sheet.decision, "Deny") || probe.inView(focus),
                        "wheeled off screen, Deny keeps the focus");
        }, () => probe.ticks > 40);
        probe.closeSheet();
    }

    // The second click of a double-click on Review leaves the sheet open.
    function doubleClick() {
        probe.add(() => {
            probe.insert("1:d", null);
            probe.hold("1:d");
        });
        probe.add(() => tc.mouseDoubleClickSequence(probe.button(banner, "Review")), () => probe.ticks > 5);
        probe.add(() => {
            const review = probe.button(banner, "Review");
            const p = review.mapToItem(null, review.width / 2, review.height / 2);
            const s = sheet.contentItem.mapToItem(null, 0, 0);
            probe.check(p.x < s.x || p.x > s.x + sheet.contentItem.width || p.y < s.y,
                        "Review lies under the sheet: proves nothing");
            probe.check(sheet.opened, "a double-click on Review closed the sheet");
        }, () => probe.ticks > 30);
        // Later, a click outside still closes it.
        probe.add(() => tc.mouseClick(probe.contentItem, 5, probe.height - 5));
        probe.add(() => probe.check(!sheet.visible, "a click outside no longer closes it"), () => probe.ticks > 30);
    }

    // A second click where an answer of the sheet was reaches no page.
    function cover() {
        probe.add(() => {
            statusStub.held = false;
            probe.insert("1:c", null);
            sheet.show("1:c");
        });
        probe.add(() => {
            const allow = probe.button(sheet.decision, "Allow");
            probe.at = allow.mapToItem(null, allow.width / 2, allow.height / 2);
            probe.sent = [];
            probe.answered = Date.now();
            tc.mouseClick(probe.contentItem, probe.at.x, probe.at.y);
            probe.check(probe.sent.join() === "1:c allow", "sent " + probe.sent.join());
        }, probe.armed);
        probe.add(() => {
            probe.check(Date.now() - probe.answered < Qt.styleHints.mouseDoubleClickInterval,
                        "too late to say anything");
            probe.page = 0;
            tc.mouseClick(probe.contentItem, probe.at.x, probe.at.y);
            probe.check(probe.page === 0, "a second click reached the page");
        }, () => !sheet.visible);
        probe.add(() => {
            tc.mouseClick(probe.contentItem, probe.at.x, probe.at.y);
            probe.check(probe.page === 1, "positive control: the page was never hit, " + probe.page);
        }, () => probe.ticks > 40);
        probe.add(() => {
            probe.hold("1:c2");
            probe.insert("1:c2", null);
            sheet.show("1:c2");
        }, () => probe.ticks > 40);
        probe.add(() => sheet.close(), () => banner.armed && probe.armed());
        probe.add(() => {
            probe.check(!banner.armed, "the banner stays armed under the closed sheet");
            statusStub.held = false;
        }, () => !sheet.visible);
        // A send that fails closes it too: no second click reaches the page.
        for (const [id, text] of [["1:c3", "Allow"], ["1:c4", "Decide later"]]) {
            probe.add(() => {
                feedStub.accept = false;
                probe.insert(id, null);
                sheet.show(id);
            }, () => probe.ticks > 40);
            probe.add(() => {
                const answer = probe.button(sheet.decision, text);
                probe.at = answer.mapToItem(null, answer.width / 2, answer.height / 2);
                probe.sent = [];
                probe.answered = Date.now();
                tc.mouseClick(probe.contentItem, probe.at.x, probe.at.y);
                probe.check(probe.sent.length === 1, "failed " + text + ": sent " + probe.sent.join());
            }, probe.armed);
            probe.add(() => {
                feedStub.accept = true;
                probe.check(Date.now() - probe.answered < Qt.styleHints.mouseDoubleClickInterval,
                            "failed " + text + ": too late to say anything");
                probe.page = 0;
                tc.mouseClick(probe.contentItem, probe.at.x, probe.at.y);
                probe.check(probe.page === 0, "failed " + text + ": a second click reached the page");
            }, () => !sheet.visible);
        }
        probe.add(() => {}, () => probe.ticks > 40);
    }

    // The sheet's answers wait again whenever they appear.
    function arming() {
        probe.add(() => sheet.show("1:late"));
        probe.add(() => {
            probe.insert("1:late", null);
            probe.check(sheet.decision.visible && !sheet.decision.armed,
                        "a late row: visible " + sheet.decision.visible + ", armed " + sheet.decision.armed);
        }, () => probe.ticks > 30);
        probe.add(() => feedStub.ok = false, probe.armed);
        probe.add(() => {
            feedStub.ok = true;
            probe.check(sheet.decision.visible && !sheet.decision.armed,
                        "the service back: armed " + sheet.decision.armed);
        }, () => probe.ticks > 30);
        probe.closeSheet();
    }

    function sheetSends(id, text) {
        probe.add(() => { probe.sent = []; sheet.show(id); });
        probe.add(() => {
            tc.mouseClick(probe.button(sheet.decision, text));
            probe.check(probe.sent.length === 1, id + " " + text + ": sent " + probe.sent.join());
        }, probe.armed);
        probe.add(() => {}, () => !sheet.visible);
    }
    function answeredAlready(id) {
        probe.add(() => sheet.show(id));
        probe.add(() => {
            probe.check(!sheet.decision.visible, id + ": answers offered again");
            probe.check(probe.shown().indexOf("has been sent") >= 0, id + ": not said sent\n" + probe.shown());
        }, () => sheet.opened);
        probe.closeSheet();
    }
    function bannerOff(id, why) {
        probe.add(() => probe.hold(id));
        probe.add(() => {
            probe.check(!banner.actionable, id + " " + why + ": the banner still answers");
            probe.sent = [];
            tc.mouseClick(probe.button(banner, "Allow"));
            probe.check(probe.sent.length === 0, id + " " + why + ": sent " + probe.sent.join());
        }, () => probe.ticks > 10);
    }

    function latch() {
        // Answered from the sheet; the row not yet updated.
        probe.add(() => { statusStub.held = false; probe.insert("1:l1", null); });
        probe.sheetSends("1:l1", "Allow");
        probe.bannerOff("1:l1", "answered in the sheet");
        probe.answeredAlready("1:l1");
        // A send that failed latches nothing.
        probe.add(() => { probe.insert("1:l2", null); feedStub.accept = false; });
        probe.sheetSends("1:l2", "Deny");
        probe.sheetSends("1:l2", "Decide later");
        probe.add(() => { feedStub.accept = true; probe.hold("1:l2"); });
        probe.add(() => probe.check(banner.actionable, "failed sends latched 1:l2"), () => probe.ticks > 10);
        probe.add(() => {
            probe.insert("1:l6", null);
            probe.hold("1:l6");
            feedStub.accept = false;
        });
        probe.add(() => {
            tc.mouseClick(probe.button(banner, "Allow"));
            feedStub.accept = true;
        }, () => banner.actionable);
        probe.add(() => probe.check(banner.actionable, "a failed send from the banner latched it"),
                  () => probe.ticks > 40);
        // Answered from the banner.
        probe.add(() => { probe.insert("1:l3", null); probe.hold("1:l3"); });
        probe.add(() => {
            probe.sent = [];
            tc.mouseClick(probe.button(banner, "Allow"));
            probe.check(probe.sent.join() === "1:l3 allow", "banner sent " + probe.sent.join());
        }, () => banner.actionable);
        probe.answeredAlready("1:l3");
        // It stops waiting and waits again, with both surfaces away.
        probe.add(() => { statusStub.held = false; probe.update([probe.row("1:l3", "allow")]); });
        probe.add(() => probe.update([probe.row("1:l3", null)]), () => probe.ticks > 3);
        probe.add(() => probe.hold("1:l3"), () => probe.ticks > 3);
        probe.add(() => probe.check(banner.actionable, "waiting again, 1:l3 can't be answered"),
                  () => probe.ticks > 10);
        // Put off from the banner, its row hidden by the filter; then waiting
        // again.
        probe.add(() => {
            connModel.setGroupedMode(true);
            connModel.setFilterQuery("verdict:deny");
            probe.insert("1:h", null);
            probe.hold("1:h");
        });
        for (let turn = 0; turn < 2; ++turn) {
            probe.add(() => {
                probe.sent = [];
                tc.mouseClick(probe.button(banner, "Decide later"));
                probe.check(probe.sent.join() === "1:h later", "turn " + turn + " sent " + probe.sent.join());
                statusStub.held = false;
                probe.update([probe.row("1:h", "allow")]);
            }, () => banner.actionable && probe.ticks > 30);
            probe.add(() => probe.update([probe.row("1:h", null)]), () => probe.ticks > 10);
            probe.add(() => probe.hold("1:h"), () => probe.ticks > 10);
        }
        probe.add(() => {
            connModel.setGroupedMode(false);
            connModel.setFilterQuery("");
        }, () => probe.ticks > 10);
        // "Decide later" is an answer too.
        probe.add(() => { statusStub.held = false; probe.insert("1:l4", null); });
        probe.sheetSends("1:l4", "Decide later");
        probe.bannerOff("1:l4", "put off in the sheet");
    }

    // One message decides the held row as another starts waiting.
    function swapped(grouped, held, other) {
        probe.add(() => {
            statusStub.held = false;
            connModel.setGroupedMode(grouped);
            connModel.setFilterQuery("verdict:deny");
            probe.insert(other, "allow");
            probe.insert(held, null);
            probe.hold(held);
        });
        probe.add(() => probe.update([probe.row(held, "allow"), probe.row(other, null)]), () => banner.actionable);
        probe.bannerOff(held, "swapped, grouped " + grouped);
    }

    // The model is asked again right before each send.
    function recheck() {
        probe.add(() => {
            connModel.setGroupedMode(false);
            connModel.setFilterQuery("");
            probe.insert("1:q", null);
            quietModel.box.waiting = true;
            banner.model = quietModel;
            probe.hold("1:q");
        });
        for (const text of ["Allow", "Deny", "Decide later"]) {
            probe.add(() => quietModel.box.waiting = true);
            probe.add(() => {
                const answer = probe.button(banner, text);
                quietModel.box.waiting = false;
                probe.sent = [];
                tc.mouseClick(answer);
                probe.check(probe.sent.length === 0, "banner " + text + " sent " + probe.sent.join());
            }, () => banner.actionable && probe.ticks > 3);
            probe.add(() => { quietModel.box.waiting = true; statusStub.rowId = ""; });
            probe.add(() => probe.hold("1:q"));
        }
        probe.add(() => {
            banner.model = connModel;
            statusStub.held = false;
        });
        for (const text of ["Allow", "Deny", "Decide later"]) {
            probe.add(() => {
                quietModel.box.waiting = true;
                sheet.model = quietModel;
                sheet.show("1:q");
            });
            probe.add(() => {
                quietModel.box.waiting = false;
                probe.sent = [];
                tc.mouseClick(probe.button(sheet.decision, text));
                probe.check(probe.sent.length === 0, "sheet " + text + " sent " + probe.sent.join());
            }, probe.armed);
            probe.add(() => {
                probe.check(sheet.opened && probe.shown().indexOf("no longer waiting") >= 0,
                            "sheet " + text + ": not said to be gone");
            }, () => probe.ticks > 30);
            probe.closeSheet();
        }
        probe.add(() => sheet.model = connModel);
    }

    // Grouped, a waiting row can sit in the model's 150 ms buffer when its
    // sheet opens: not said to be gone until it has had time to arrive.
    function buffered() {
        probe.add(() => {
            statusStub.held = false;
            connModel.setGroupedMode(true);
            connModel.setFilterQuery("verdict:deny");
            connModel.bufferServerMessageJsonForTests(JSON.stringify(
                { action: "insertConnectionRows", rows: [probe.row("1:buf", null)] }));
            sheet.show("1:buf");
        });
        probe.add(() => {
            probe.check(probe.shown().indexOf("no longer waiting") < 0, "buffered, said to be gone");
            probe.check(probe.shown().indexOf("Loading") >= 0, "buffered, nothing says it is coming");
            // A filter change applies what is buffered.
            connModel.setFilterQuery("verdict:allow");
        }, () => sheet.opened);
        probe.add(() => {
            probe.check(sheet.decision.visible && probe.shown().indexOf("Loading") < 0,
                        "the row arrived:\n" + probe.shown());
            // Seen waiting, then gone: said at once.
            probe.update([probe.row("1:buf", "allow")]);
            connModel.setFilterQuery("verdict:deny");
        }, () => probe.ticks > 3);
        probe.add(() => probe.check(probe.shown().indexOf("no longer waiting") >= 0,
                                    "seen, then decided: not said to be gone"), () => probe.ticks > 3);
        probe.closeSheet();
        // Decided before it was applied: there, so never "Loading".
        probe.add(() => {
            connModel.bufferServerMessageJsonForTests(JSON.stringify(
                { action: "insertConnectionRows", rows: [probe.row("1:dec", "allow")] }));
            sheet.show("1:dec");
        });
        probe.add(() => connModel.setFilterQuery("verdict:allow"), () => sheet.opened);
        probe.add(() => probe.check(probe.shown().indexOf("Loading") < 0
                                    && probe.shown().indexOf("no longer waiting") >= 0,
                                    "decided before it arrived:\n" + probe.shown()), () => probe.ticks > 3);
        probe.closeSheet();
        probe.add(() => connModel.setFilterQuery("verdict:deny"));
        // One that never arrives is said to be gone in the end.
        probe.add(() => sheet.show("1:never"));
        probe.add(() => probe.check(probe.shown().indexOf("no longer waiting") >= 0
                                    && probe.shown().indexOf("Loading") < 0,
                                    "a request that never came:\n" + probe.shown()), () => probe.ticks > 100);
        probe.closeSheet();
        // And at once when the service is lost.
        probe.add(() => {
            sheet.show("1:never2");
            feedStub.ok = false;
        });
        probe.add(() => probe.check(probe.shown().indexOf("no longer waiting") >= 0,
                                    "service lost: still loading"), () => probe.ticks > 3);
        probe.closeSheet();
        probe.add(() => {
            feedStub.ok = true;
            connModel.setGroupedMode(false);
            connModel.setFilterQuery("");
        });
    }

    // What a press would send, or the request it names, changes before its
    // release: nothing is sent, and a fresh press sends.
    function midPress() {
        const host = () => probe.row("1:m", null, "/usr/bin/agent", "elsewhere.com");
        const changes = [
            ["the duration", () => Durations.defaultToken = "this_time", () => Durations.defaultToken = "forever"],
            ["the scope", () => sheet.decision.scopeSelector.currentIndex = 2,
             () => sheet.decision.scopeSelector.currentIndex = 0],
            ["the program", () => probe.update([probe.row("1:m", null, "/usr/bin/other")]),
             () => probe.update([probe.row("1:m", null)])],
            ["the host", () => probe.update([host()]), () => probe.update([probe.row("1:m", null)])]
        ];
        probe.add(() => {
            statusStub.held = false;
            probe.insert("1:m", null);
            sheet.show("1:m");
        });
        for (const [what, change, back] of changes) {
            for (const [text, how] of [["Allow", "Space"], ["Deny", "mouse"]]) {
                probe.add(() => {
                    const answer = probe.button(sheet.decision, text);
                    probe.sent = [];
                    if (how === "Space") {
                        answer.forceActiveFocus(Qt.TabFocusReason);
                        tc.keyPress(Qt.Key_Space);
                        change();
                        tc.keyRelease(Qt.Key_Space);
                    } else {
                        tc.mousePress(answer);
                        change();
                        tc.mouseRelease(answer);
                    }
                    probe.check(probe.sent.length === 0, what + " changed under " + how + " on " + text
                                + ": sent " + probe.sent.join());
                    if (probe.sent.length === 0)
                        back();
                }, probe.armed);
            }
        }
        // Positive control: an undisturbed press of each kind sends.
        probe.add(() => {
            probe.sent = [];
            const answer = probe.button(sheet.decision, "Allow");
            answer.forceActiveFocus(Qt.TabFocusReason);
            tc.keyClick(Qt.Key_Space);
            probe.check(probe.sent.join() === "1:m allow", "a fresh press sent '" + probe.sent.join() + "'");
        }, probe.armed);
        probe.add(() => {}, () => !sheet.visible);
    }

    // A row can go with nothing but the pending count to say so.
    function alone() {
        const message = action => loneModel.applyServerMessageJson(JSON.stringify(action));
        const put = id => message({ action: "insertConnectionRows", rows: [probe.row(id, null)] });
        const take = id => message({ action: "removeConnectionRows", ids: [id] });
        probe.add(() => {
            statusStub.held = false;
            loneModel.setGroupedMode(false);
            sheet.model = loneModel;
            banner.model = loneModel;
            put("1:z");
            sheet.show("1:z");
        });
        probe.add(() => take("1:z"), probe.armed);
        probe.add(() => probe.check(!sheet.decision.visible && probe.shown().indexOf("no longer waiting") >= 0,
                                    "the only row gone, its answers stay"), () => probe.ticks > 5);
        probe.closeSheet();
        probe.add(() => {
            put("1:y");
            probe.hold("1:y");
        });
        probe.add(() => {
            probe.sent = [];
            tc.mouseClick(probe.button(banner, "Allow"));
            probe.check(probe.sent.join() === "1:y allow", "sent " + probe.sent.join());
            statusStub.held = false;
            take("1:y");
        }, () => banner.actionable);
        probe.add(() => {
            put("1:y");
            probe.hold("1:y");
        }, () => probe.ticks > 3);
        probe.add(() => probe.check(banner.actionable, "gone and back, 1:y can't be answered"),
                  () => probe.ticks > 40);
        probe.add(() => {
            sheet.model = connModel;
            banner.model = connModel;
            statusStub.held = false;
        });
    }

    // Right-to-left letters turn nothing round in the sheet either, and the
    // marks that see to it are neither read out nor copied.
    function marks() {
        const path = "/opt/\u05d1/1234/agent", host = "\u05d0.443-bank.com";
        const all = path + " wants to connect to " + host + ":443";
        probe.add(() => {
            probe.insert("1:r", null, path, host);
            sheet.show("1:r");
        });
        probe.add(() => {
            const request = sheet.decision.request;
            probe.check(request.Accessible.name === all, "named " + request.Accessible.name);
            probe.check(request.text.replace(/\u200e/g, "") === all, "reads " + request.text);
            let last = null;
            for (let i = 0; i < request.text.length; ++i) {
                if (request.text[i] === "\u200e" || request.text[i] === " ") continue;
                const r = request.positionToRectangle(i);
                probe.check(!last || r.y > last.y || r.x >= last.x, "drawn out of order at " + i);
                last = r;
            }
            request.selectAll();
            tc.keyClick("c", Qt.ControlModifier);
            sink.paste();
            probe.check(sink.text === all, "copied " + JSON.stringify(sink.text));
        }, probe.armed);
        probe.closeSheet();
    }

    // The names are laid out again only when they change.
    function cost() {
        probe.add(() => { probe.insert("1:n", null, probe.longPath, probe.longHost); probe.hold("1:n"); });
        probe.add(() => probe.layouts = 0, () => banner.actionable && probe.ticks > 10);
        probe.add(() => {
            probe.insert("1:o", null);
            probe.update([probe.row("1:o", "allow")]);
            probe.update([Object.assign(probe.row("1:n", null, probe.longPath, probe.longHost), { bytesSent: 7 })]);
        });
        probe.add(() => {
            probe.check(probe.layouts === 0, "unrelated updates laid the names out " + probe.layouts + " times");
            probe.hold("1:o2");
            probe.insert("1:o2", null);
        }, () => probe.ticks > 5);
        probe.add(() => probe.check(probe.layouts > 0, "positive control: a new holder laid out nothing"),
                  () => probe.ticks > 5);
    }

    // Allow says what it would send, whole, in a narrow window with a large
    // font, where the Scope and Duration boxes can be out of sight.
    function allowSays() {
        const cases = [[0, 3, "Allow (Forever, this host)"], [1, 2, "Allow (Until firewall restarts, this domain)"],
                       [2, 1, "Allow (5 minutes, any host)"], [2, 0, "Allow"]];
        probe.add(() => {
            statusStub.held = false;
            probe.width = 400;
            probe.height = 500;
            probe.font.pointSize = 24;
            // A host "this domain" can widen.
            probe.insert("1:s", null, "/usr/bin/agent", "www.example.com");
            sheet.show("1:s");
        });
        for (const [scope, duration, says] of cases) {
            probe.add(() => {
                sheet.decision.scopeSelector.currentIndex = scope;
                sheet.decision.durationSelector.currentIndex = duration;
            }, probe.armed);
            probe.add(() => {
                const allow = probe.button(sheet.decision, "Allow");
                probe.check(allow.text === says, "Allow says '" + allow.text + "', not '" + says + "'");
                const words = probe.find(allow.contentItem, it => it.text === says && it.contentWidth !== undefined);
                probe.check(words && words.truncated !== true && words.contentWidth <= words.width + 0.5
                            && words.contentHeight <= words.height + 0.5 && words.height <= allow.height,
                            says + " is cut: " + (words ? words.contentWidth + " in " + words.width : "no words"));
                const x = allow.mapToItem(null, 0, 0).x;
                probe.check(x >= 0 && x + allow.width <= probe.width + 0.5, says + " at " + x + "+" + allow.width);
                probe.check(allow.height <= probe.flick().height, says + " is taller than the sheet's view");
            }, () => probe.ticks > 5);
        }
        probe.add(() => sheet.decision.scopeSelector.currentIndex = 1);
        probe.add(() => sheet.decision.durationSelector.currentIndex = 2);
        probe.add(() => probe.at = ({}));
        probe.tabTo("Allow");
        probe.closeSheet();
    }

    // A Scope box scrolled out of sight gives up the keyboard: no key changes
    // it unseen.
    function unseenScope() {
        const box = () => sheet.decision.scopeSelector;
        probe.add(() => {
            probe.width = 500;
            probe.height = 400;
            probe.font.pointSize = 10;
            probe.insert("1:u", null, probe.longPath, probe.longHost);
            sheet.show("1:u");
        });
        probe.add(() => tc.keyClick(Qt.Key_Tab), probe.armed);
        probe.add(() => {
            probe.check(probe.activeFocusItem === box() && probe.inView(box()),
                        "positive control: Tab reached " + probe.activeFocusItem);
            // As a wheel or a touchpad would.
            sheet.scroll(-Infinity);
        }, () => probe.ticks > 3);
        probe.add(() => {
            probe.check(!probe.inView(box()), "the box is still in sight at " + box().mapToItem(probe.flick(), 0, 0).y
                        + " of " + probe.flick().height);
            tc.keyClick(Qt.Key_End);
            probe.check(box().currentIndex === 0, "a key changed the unseen Scope box to " + box().currentIndex);
        }, () => probe.ticks > 3);
        probe.closeSheet();
    }

    Component.onCompleted: {
        sheet.decision.armDelayMs = 600;
        probe.keyboard();
        probe.doubleClick();
        probe.cover();
        probe.arming();
        probe.buffered();
        probe.midPress();
        probe.latch();
        probe.swapped(false, "1:s1", "1:s2");
        probe.swapped(true, "1:s3", "1:s4");
        probe.recheck();
        probe.alone();
        probe.marks();
        probe.cost();
        probe.allowSays();
        probe.unseenScope();
        probe.requestActivate();
        ticker.running = true;
    }

    Timer {
        id: ticker
        interval: 20
        repeat: true
        onTriggered: {
            const next = probe.steps[probe.step];
            probe.ticks += 1;
            if (next && next.ready && !next.ready()) {
                if (++probe.stalls < 250) return;
                probe.check(false, "never ready at step " + probe.step);
            }
            probe.stalls = 0;
            probe.ticks = 0;
            try {
                if (next) next.run();
            } catch (e) {
                probe.check(false, "step " + probe.step + ": " + e);
            }
            probe.step += 1;
            if (probe.step < probe.steps.length && probe.failures.length < 40) return;
            running = false;
            for (const failure of probe.failures) console.error("probe:", failure);
            console.warn("PROMPT_BANNER_REVIEW_INPUT_DONE");
            Qt.quit();
        }
    }
}
"##;
