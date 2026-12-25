//! What the prompt banner's Review opens (`PromptReviewSheet.qml`): the one
//! request held at the click, program and destination in full, whatever the
//! list's filter or grouping shows, without changing either; and it says when
//! that request isn't waiting any more.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};

#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

const PROBE_URL: &str = "qrc:/prompt_banner_review_probe.qml";
const DONE_MARKER: &str = "PROMPT_BANNER_REVIEW_DONE";

#[test]
fn review_shows_the_held_request_whatever_the_list_shows() {
    let main = include_str!("../qml/main.qml");
    assert!(
        main.contains("onReviewRequested: rowId => promptReviewSheet.show(rowId)")
            && main.contains("PromptReviewSheet {")
            && main.contains("answers: promptSlotBanner;"),
        "main.qml doesn't open the sheet from the banner's Review"
    );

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
            ["probe:", PROBE_URL, "PromptReviewSheet", "PromptSlotBanner"]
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
    width: 500
    height: 640

    property var failures: []
    property var steps: []
    property int step: 0
    property int stalls: 0
    property int ticks: 0
    property var sent: []

    readonly property string hidden: "/opt/" + "d".repeat(300) + "/hostile\u202eagent"
    readonly property string hiddenShown: "/opt/" + "d".repeat(300) + "/hostile\\u{202e}agent"
    readonly property string host: "x".repeat(60) + "." + "y".repeat(60) + ".paypal-evil.com"
    readonly property string goneWords: "no longer waiting"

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
    QtObject {
        id: statusStub
        property bool supported: true
        property bool held: true
        property string rowId: ""
        property string text: "app has been waiting for your answer."
    }
    ConnectionsModel { id: connModel }

    PromptSlotBanner {
        id: banner
        width: probe.width
        status: statusStub
        model: connModel
        bridgeFeed: feedStub
        armDelayMs: 1
        onReviewRequested: rowId => sheet.show(rowId)
    }
    PromptReviewSheet {
        id: sheet
        model: connModel
        bridgeFeed: feedStub
    }
    TestCase { id: tc; name: "review"; when: false }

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
    function review() { return probe.find(banner, it => it.clicked !== undefined && it.text === "Review"); }
    function allow() {
        return probe.find(sheet.decision, it => it.clicked !== undefined && String(it.text).startsWith("Allow"));
    }
    // Every text the open sheet shows.
    function shown() {
        const texts = [];
        const walk = item => {
            if (!item.visible) return;
            if (item.text !== undefined && item.truncated !== true) texts.push(String(item.text).replace(/\u200e/g, ""));
            for (let i = 0; i < item.children.length; ++i) walk(item.children[i]);
        };
        walk(sheet.contentItem);
        return texts.join("\n");
    }
    function row(id, action) {
        return { id: id, process: "agent", processPath: probe.hidden, dstHost: probe.host, dstIp: "1.1.1.1",
                 dstPort: 443, protocol: "tcp", direction: "outgoing", action: action, bytesSent: 0,
                 bytesReceived: 0, startedAtMs: 1 };
    }
    function insert(id, action) {
        connModel.applyServerMessageJson(JSON.stringify({ action: "insertConnectionRows", rows: [probe.row(id, action)] }));
    }
    function remove(id) {
        connModel.applyServerMessageJson(JSON.stringify({ action: "removeConnectionRows", ids: [id] }));
    }
    function add(run, ready) { probe.steps.push({ run: run, ready: ready }); }

    // Opens the sheet on `id` from the banner's Review, under a filter that
    // hides the row.
    function open(id, grouped) {
        probe.add(() => {
            feedStub.ok = true;
            connModel.setGroupedMode(grouped);
            connModel.setFilterQuery("verdict:deny");
            probe.insert(id, null);
            statusStub.rowId = id;
        });
        probe.add(() => {
            probe.check(connModel.visibleRowIndex(id) < 0, id + " is listed despite the filter");
            tc.mouseClick(probe.review());
        }, () => probe.ticks > 3);
        probe.add(() => {
            const at = id + (grouped ? " grouped: " : " flat: ");
            const text = probe.shown();
            probe.check(sheet.opened && sheet.rowId === id, at + "sheet on '" + sheet.rowId + "'");
            probe.check(text.indexOf(probe.hiddenShown + " wants to connect to " + probe.host + ":443") >= 0,
                        at + "not in full:\n" + text);
            probe.check(text.indexOf(probe.goneWords) < 0, at + "said to be gone");
            probe.check(connModel.filterText === "verdict:deny", at + "filter is " + connModel.filterText);
            probe.check(connModel.grouped === grouped, at + "grouping changed");
        }, () => sheet.opened);
    }
    function gone(what) {
        probe.add(() => {
            probe.check(!sheet.decision.visible, what + ": answers still offered");
            probe.check(probe.shown().indexOf(probe.goneWords) >= 0, what + ": not said to be gone");
        }, () => probe.ticks > 5);
    }
    function close() {
        probe.add(() => sheet.close());
        probe.add(() => probe.check(sheet.rowId === "", "a closed sheet keeps " + sheet.rowId),
                  () => !sheet.visible);
    }

    Component.onCompleted: {
        // A later holder never takes the open request's place.
        probe.open("1:1", false);
        probe.add(() => {
            probe.insert("1:2", null);
            statusStub.rowId = "1:2";
        });
        probe.add(() => {
            probe.check(sheet.rowId === "1:1", "the sheet followed the banner to " + sheet.rowId);
            tc.mouseClick(probe.allow());
        }, () => sheet.decision.armed && sheet.decision.settled && probe.ticks > 5);
        probe.add(() => probe.check(probe.sent.join() === "1:1 allow", "sent " + probe.sent.join()),
                  () => !sheet.visible);

        // Opened again, it waits before it takes a press.
        probe.add(() => sheet.show("1:1"));
        probe.add(() => sheet.close(), () => sheet.decision.armed);
        probe.add(() => sheet.show("1:1"), () => !sheet.visible);
        probe.add(() => probe.check(!sheet.decision.armed, "reopened already armed"));
        probe.close();

        // Grouped, its groups as they open.
        probe.open("1:3", true);
        probe.add(() => probe.remove("1:3"));
        probe.gone("withdrawn, grouped");
        probe.close();

        probe.open("1:4", false);
        probe.add(() => probe.remove("1:4"));
        probe.gone("withdrawn, flat");
        probe.close();

        // One prompt leaves as another arrives: the count stays.
        for (const grouped of [false, true]) {
            const first = grouped ? "1:7" : "1:5", next = grouped ? "1:8" : "1:6";
            probe.open(first, grouped);
            probe.add(() => {
                probe.remove(first);
                probe.insert(next, null);
            });
            probe.gone("swapped, " + (grouped ? "grouped" : "flat"));
            probe.close();
        }

        probe.open("1:9", true);
        probe.add(() => connModel.applyServerMessageJson(JSON.stringify({ action: "updateConnectionRows",
            rows: [{ id: "1:9", process: "agent", processPath: probe.hidden, dstHost: probe.host,
                     dstIp: "1.1.1.1", dstPort: 443, protocol: "tcp", direction: "outgoing",
                     action: "allow", bytesSent: 0, bytesReceived: 0, startedAtMs: 1 }] })));
        probe.gone("answered elsewhere");
        probe.close();

        probe.open("1:10", false);
        probe.add(() => feedStub.ok = false);
        probe.gone("service lost");
        probe.close();

        // Messages reach a grouped list in batches: one that decides it as
        // another starts waiting leaves the count, and a hidden row is in no
        // row signal. One message with both stands in for the batch here.
        probe.add(() => { feedStub.ok = true; probe.insert("1:11", "allow"); });
        probe.open("1:12", true);
        probe.add(() => connModel.applyServerMessageJson(JSON.stringify({ action: "updateConnectionRows",
                    rows: [probe.row("1:12", "allow"), probe.row("1:11", null)] })));
        probe.gone("decided in a batch");
        probe.close();

        // Gone before it opens.
        probe.add(() => { feedStub.ok = true; statusStub.rowId = "1:99"; });
        probe.add(() => tc.mouseClick(probe.review()), () => probe.ticks > 3);
        // Said once it has had time to arrive.
        probe.add(() => {}, () => probe.ticks > 60);
        probe.gone("never there");
        probe.add(() => probe.check(probe.shown().indexOf("wants to connect") < 0,
                                    "a request with no names"));
        probe.close();

        // The keyboard moves into the sheet, and one more Space answers nothing.
        probe.add(() => {
            probe.sent = [];
            probe.insert("1:11", null);
            statusStub.rowId = "1:11";
        });
        probe.add(() => {
            probe.review().forceActiveFocus(Qt.TabFocusReason);
            tc.keyClick(Qt.Key_Space);
        }, () => probe.ticks > 3);
        probe.add(() => tc.keyClick(Qt.Key_Space), () => sheet.opened && probe.ticks > 5);
        probe.add(() => probe.check(probe.sent.length === 0 && sheet.opened,
                                    "a second Space: sent " + probe.sent.join() + ", open " + sheet.opened),
                  () => probe.ticks > 50);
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
                probe.step = probe.steps.length;
            }
            probe.step += 1;
            if (probe.step < probe.steps.length && probe.failures.length < 20) return;
            running = false;
            for (const failure of probe.failures) console.error("probe:", failure);
            console.warn("PROMPT_BANNER_REVIEW_DONE");
            Qt.quit();
        }
    }
}
"##;
