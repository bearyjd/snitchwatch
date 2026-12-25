//! The decision sheet's answers don't move under the pointer, in Review and in
//! the Connections inspector (beside the list, and pushed as a page):
//!   * a long reverse-DNS answer arriving after the sheet armed moves none of
//!     them;
//!   * after anything else moves them, a press does nothing for `armDelayMs`,
//!     scrolling apart, and the keyboard stays where it was;
//!   * Allow names the scope the bridge would really write.
//!
//! Run headless with `QT_QPA_PLATFORM=offscreen QT_QUICK_CONTROLS_STYLE=Basic`.
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

#[path = "../src/accessibility_test.rs"]
mod accessibility;
mod common;
#[path = "../src/key_repeat_test.rs"]
mod key_repeat;
#[path = "support/probe_runner.rs"]
mod probe_runner;

const PROBE_URL: &str = "qrc:/decision_answers_stay_put_probe.qml";
const DONE_MARKER: &str = "DECISION_ANSWERS_STAY_PUT_DONE";

#[test]
fn the_answers_stay_where_they_were_read() {
    probe_runner::run(QML, PROBE_URL, DONE_MARKER);
}

const QML: &str = r##"
import QtQuick
import QtTest
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ApplicationWindow {
    id: probe
    visible: true
    width: 1200
    height: 1400

    property var failures: []
    property var steps: []
    property int step: 0
    property int stalls: 0
    property int ticks: 0
    property var sent: []
    property var at: ({})
    property var page: null

    readonly property string longName: "very-long-reverse-name-segment.".repeat(8) + "example.net"
    readonly property var answers: ["Allow", "Deny", "Decide later"]

    QtObject {
        id: feedStub
        property bool ok: true
        function submitVerdict(rowId, choice, scope, duration, bindable) {
            probe.sent.push(rowId + " " + choice);
            return true;
        }
        function appBoundRulesFor(rowId) { return true; }
        function decideLaterFor(rowId) { return true; }
        function decideLater(rowId) { probe.sent.push(rowId + " later"); return true; }
    }
    ConnectionsModel { id: connModel }
    pageStack.initialPage: ConnectionsPage {
        model: connModel
        bridgeFeed: feedStub
    }
    PromptReviewSheet {
        id: review
        model: connModel
        bridgeFeed: feedStub
    }
    TestCase { id: tc; name: "stayput"; when: false }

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
    function button(sheet, text) {
        return probe.find(sheet, it => it.clicked !== undefined && it.visible && String(it.text).startsWith(text));
    }
    function row(id, host) {
        return { id: id, process: "agent", processPath: "/usr/bin/agent", dstHost: host,
                 dstIp: "203.0.113.7", dstPort: 443, protocol: "tcp", direction: "outgoing", action: null,
                 bytesSent: 0, bytesReceived: 0, startedAtMs: 1, matchedRule: null };
    }
    function send(action, rows) {
        connModel.applyServerMessageJson(JSON.stringify({ action: action, rows: rows }));
    }
    function add(run, ready) { probe.steps.push({ run: run, ready: ready }); }
    function armed(sheet) { return sheet !== null && sheet.visible && sheet.armed && sheet.settled !== false; }
    function centre(item) {
        const p = item.mapToItem(null, item.width / 2, item.height / 2);
        return Qt.point(Math.round(p.x), Math.round(p.y));
    }
    function points(sheet) {
        const found = {};
        for (const text of probe.answers) found[text] = probe.centre(probe.button(sheet, text));
        return found;
    }
    // A window point: `mouseClick` takes the item's own coordinates.
    function click(point) {
        const p = probe.contentItem.mapFromItem(null, point.x, point.y);
        tc.mouseClick(probe.contentItem, p.x, p.y);
    }
    function flick(item) {
        for (let it = item.parent; it; it = it.parent)
            if (it.flickableDirection !== undefined) return it;
        return null;
    }

    // Each container: how to open row `id`, and its sheet once open.
    readonly property var beside: ({
        name: "beside the list", width: 1200, height: 1400,
        open: id => {}, sheet: () => probe.page.decisionSheet,
        close: () => probe.page.dismissInspector(),
        grow: () => probe.page.inspectMatchedRule = "a rule"
    })
    readonly property var pushed: ({
        name: "pushed page", width: 400, height: 1400,
        open: id => {
            const list = probe.page.connectionList;
            for (let i = 0; i < list.count; i++) {
                const d = list.itemAtIndex(i);
                if (d && d.rowId === id) tc.mouseClick(d, 2, 2);
            }
        },
        sheet: () => probe.page.decisionSheet,
        close: () => probe.page.dismissInspector(),
        grow: () => probe.page.inspectMatchedRule = "a rule"
    })
    readonly property var reviewed: ({
        name: "Review", width: 400, height: 1000,
        open: id => review.show(id), sheet: () => review.opened ? review.decision : null,
        close: () => review.close(),
        // A longer destination wraps the request above the answers.
        grow: id => probe.send("updateConnectionRows", [probe.row(id, "longer.".repeat(30) + "example.com")])
    })

    function opened(where, id, host) {
        probe.add(() => {
            probe.width = where.width;
            probe.height = where.height;
            connModel.applyServerMessageJson(JSON.stringify({ action: "insertConnectionRows", rows: [] }));
        }, () => !review.visible);
        probe.add(() => probe.send("insertConnectionRows", [probe.row(id, host)]), () => probe.ticks > 10);
        probe.add(() => where.open(id), () => probe.ticks > 10);
    }
    function done(where, id) {
        probe.add(() => {
            where.close();
            probe.send("updateConnectionRows",
                       [Object.assign(probe.row(id, "gone.example.com"), { action: "allow" })]);
        });
        probe.add(() => {}, () => !review.visible && probe.pageStack.depth === 1 && probe.ticks > 10);
    }

    // A narrow window and a longer Allow label: the buttons go one under
    // another.
    readonly property var stack: ({
        stacked: true,
        steps: [sheet => probe.width = 320, sheet => sheet.durationSelector.currentIndex = 2]
    })
    // Read down to the answers, the keyboard left on the request above.
    readonly property var readDown: ({
        scrolled: true,
        steps: [sheet => probe.height = 340,
                sheet => {
                    const view = probe.flick(probe.button(sheet, "Allow"));
                    const last = view.originY + view.contentHeight + view.bottomMargin - view.height;
                    view.contentY = Math.min(last, view.contentY
                        + probe.button(sheet, "Allow").mapToItem(view, 0, 0).y - 10);
                }]
    })

    // A name that arrives late, long enough to wrap, moves no answer.
    function lateName(where, id, aim, says, how) {
        probe.opened(where, id, "www.example.com");
        // One sheet serves every case: no name left over from the last.
        probe.add(() => {
            const insight = where.sheet().insightLookup;
            insight.loading = false;
            insight.hostname = "";
            insight.org = "";
            insight.registrar = "";
        }, () => probe.armed(where.sheet()));
        for (const step of how ? how.steps : [])
            probe.add(() => step(where.sheet()), () => probe.armed(where.sheet()) && probe.ticks > 40);
        probe.add(() => {
            const sheet = where.sheet();
            probe.at = probe.points(sheet);
            probe.at.height = sheet.implicitHeight;
            probe.sent = [];
            if (how && how.stacked)
                probe.check(probe.at["Allow"].y < probe.at["Deny"].y && probe.at["Deny"].y < probe.at["Decide later"].y,
                            where.name + ": not stacked, proves nothing");
            if (how && how.scrolled) {
                const view = probe.flick(probe.button(sheet, "Allow"));
                probe.check(sheet.request.activeFocus
                            && sheet.request.mapToItem(view, 0, 0).y < 0,
                            where.name + ": the request has not the keyboard off screen, proves nothing");
                for (const text of probe.answers) {
                    const y = probe.button(sheet, text).mapToItem(view, 0, 0).y;
                    probe.check(y >= 0 && y < view.height, where.name + ": " + text + " is off screen");
                }
            }
            const insight = sheet.insightLookup;
            insight.loading = false;
            insight.hostname = probe.longName;
            insight.org = probe.longName;
            insight.registrar = probe.longName;
        }, () => probe.armed(where.sheet()) && probe.ticks > 40);
        probe.add(() => {
            const now = probe.points(where.sheet());
            probe.check(where.sheet().implicitHeight > probe.at.height, where.name + ": nothing grew, proves nothing");
            for (const text of probe.answers)
                probe.check(now[text] === probe.at[text], where.name + ": " + text + " moved from "
                            + probe.at[text] + " to " + now[text]);
            probe.click(probe.at[aim]);
            probe.check(probe.sent.join() === id + " " + says,
                        where.name + ": a click where " + aim + " was sent '" + probe.sent.join() + "'");
        }, () => probe.ticks > 40 && probe.armed(where.sheet()));
        probe.done(where, id);
    }

    // Something above the answers grows: no press sends for a moment.
    function movedAnswersWait(where, id) {
        probe.opened(where, id, "www.example.com");
        probe.add(() => {
            probe.at = probe.points(where.sheet());
            probe.sent = [];
            probe.button(where.sheet(), "Deny").forceActiveFocus(Qt.TabFocusReason);
            where.grow(id);
        }, () => probe.armed(where.sheet()) && probe.ticks > 10);
        probe.add(() => {
            const sheet = where.sheet();
            const allow = probe.centre(probe.button(sheet, "Allow"));
            probe.check(probe.button(sheet, "Deny").activeFocus, where.name + ": moved, Deny lost the keyboard");
            tc.keyClick(Qt.Key_Space);
            probe.check(allow.y > probe.at["Allow"].y, where.name + ": nothing moved, proves nothing");
            probe.click(probe.at["Deny"]);
            // The old point may now be a menu's box, and an open menu takes the next click.
            sheet.scopeSelector.popup.close();
            sheet.durationSelector.popup.close();
            for (const text of probe.answers)
                probe.click(probe.centre(probe.button(sheet, text)));
            probe.check(probe.sent.length === 0, where.name + ": moved, a press sent " + probe.sent.join());
        }, () => probe.ticks > 3);
        probe.add(() => {
            // Off the spot just clicked, or this reads as a double-click.
            const spot = probe.centre(probe.button(where.sheet(), "Allow"));
            probe.click(Qt.point(spot.x + 25, spot.y));
            probe.check(probe.sent.join() === id + " allow",
                        where.name + ": once still, Allow sent '" + probe.sent.join() + "'");
        }, () => probe.armed(where.sheet()) && probe.ticks > 3);
        probe.done(where, id);
    }

    // Scrolling moves the answers too, by the reader's own hand: no wait.
    function scrollingKeepsThem(where, id) {
        probe.opened(where, id, "www.example.com");
        probe.add(() => {
            probe.height = 380;
        }, () => probe.armed(where.sheet()));
        probe.add(() => {
            const view = probe.flick(probe.button(where.sheet(), "Allow"));
            probe.at = { y: view.contentY };
            view.contentY = view.contentHeight + view.bottomMargin - view.height + view.originY;
            probe.check(view.contentY !== probe.at.y, where.name + ": nothing scrolled, proves nothing");
        }, () => probe.armed(where.sheet()) && probe.ticks > 40);
        probe.add(() => {
            probe.check(where.sheet().settled === true, where.name + ": scrolled, the answers wait");
        }, () => probe.ticks > 3);
        probe.done(where, id);
    }

    // The bridge writes an exact-host rule where it can't widen the host.
    function scopeNamed(where, id, host, says) {
        probe.opened(where, id, host);
        probe.add(() => {
            where.sheet().scopeSelector.currentIndex = 1;
            where.sheet().durationSelector.currentIndex = 3;
        }, () => probe.armed(where.sheet()));
        probe.add(() => {
            const text = probe.button(where.sheet(), "Allow").text;
            probe.check(text === "Allow (Forever, " + says + ")",
                        where.name + ", '" + host + "': Allow says '" + text + "'");
        }, () => probe.ticks > 3);
        probe.done(where, id);
    }

    Component.onCompleted: {
        probe.add(() => {
            probe.page = probe.pageStack.get(0);
            connModel.setGroupedMode(false);
        });
        probe.lateName(probe.beside, "1:a", "Deny", "deny");
        probe.lateName(probe.pushed, "1:b", "Decide later", "later");
        probe.lateName(probe.reviewed, "1:c", "Decide later", "later");
        probe.lateName(probe.pushed, "1:i", "Deny", "deny", probe.stack);
        probe.lateName(probe.pushed, "1:j", "Decide later", "later", probe.stack);
        probe.lateName(probe.reviewed, "1:k", "Deny", "deny", probe.stack);
        probe.lateName(probe.reviewed, "1:l", "Decide later", "later", probe.stack);
        probe.lateName(probe.reviewed, "1:m", "Deny", "deny", probe.readDown);
        probe.movedAnswersWait(probe.beside, "1:d");
        probe.movedAnswersWait(probe.pushed, "1:e");
        probe.movedAnswersWait(probe.reviewed, "1:f");
        probe.scrollingKeepsThem(probe.pushed, "1:g");
        probe.scrollingKeepsThem(probe.reviewed, "1:h");
        let n = 0;
        for (const [host, says] of [["www.github.com", "this domain"], ["github.com", "this host"],
                                    ["shop.co.uk", "this host"], ["localhost", "this host"],
                                    ["", "this host"]])
            probe.scopeNamed(probe.reviewed, "1:s" + n++, host, says);
        probe.scopeNamed(probe.beside, "1:t", "github.com", "this host");
        probe.requestActivate();
        ticker.running = true;
    }

    Timer {
        id: ticker
        interval: 20
        repeat: true
        // A click runs the event loop, where the next tick could run a step again.
        property bool inStep: false
        onTriggered: {
            if (ticker.inStep) return;
            const next = probe.steps[probe.step];
            probe.ticks += 1;
            if (next && next.ready && !next.ready()) {
                if (++probe.stalls < 250) return;
                probe.check(false, "never ready at step " + probe.step);
            }
            probe.stalls = 0;
            probe.ticks = 0;
            ticker.inStep = true;
            try {
                if (next) next.run();
            } catch (e) {
                probe.check(false, "step " + probe.step + ": " + e);
            }
            ticker.inStep = false;
            probe.step += 1;
            if (probe.step < probe.steps.length && probe.failures.length < 40) return;
            running = false;
            for (const failure of probe.failures)
                console.error("qrc:/decision_answers_stay_put_probe.qml:", failure);
            console.warn("DECISION_ANSWERS_STAY_PUT_DONE");
            Qt.quit();
        }
    }
}
"##;
