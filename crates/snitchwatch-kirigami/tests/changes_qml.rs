//! Exercise the comparison page's Qt event ordering with scripted history
//! replies, and its real main-window route with an unavailable bridge.
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

const PROBE: &str = r#"
import QtQuick
import QtQuick.Window
import com.snitchwatch.shell

Window {
    id: probe
    visible: true
    width: 550
    height: 680
    property var comparisonPage
    property string draft: ""
    property bool waitingForSuspend: false
    readonly property double now: Date.now()
    readonly property double day: 86400000

    function check(condition, message) {
        if (!condition)
            throw new Error(message);
    }
    function find(item, name) {
        if (!item) return null;
        if (item.objectName === name) return item;
        for (const child of item.children || []) {
            const found = find(child, name);
            if (found) return found;
        }
        return null;
    }
    function safely(run) {
        try {
            run();
        } catch (error) {
            console.warn("CHANGES_FAILED: " + error);
            Qt.quit();
        }
    }
    function event(id, ts, host, hash = null) {
        return { id: id, ts_ms: ts, process_path: "/usr/bin/demo",
                 dst_host: host, dst_ip: "192.0.2.10", dst_port: 443,
                 protocol: "tcp", action: "allow", rule_name: "<b>literal</b>",
                 answered_by: "rule", rule_hash: hash,
                 repeat_count: 1, truncated: false, possible_duplicate: false };
    }

    QtObject {
        id: mockHistory
        property bool available: true
        property bool busy: false
        property bool canOlder: false
        property string statusJson: '{"enabled":false,"generation":"0123456789abcdef"}'
        property string pageJson: ""
        property string notice: ""
        property int starts: 0
        property int refreshes: 0
        property int olderRequests: 0

        function start() { starts++; }
        function poll() {}
        function suspend() {
            if (probe.waitingForSuspend)
                Qt.callLater(() => {
                    console.warn("CHANGES_COMPLETE");
                    Qt.quit();
                });
        }
        function refresh() {
            probe.check(!busy, "overlapping refresh");
            refreshes++;
            pageJson = "";
            busy = true;
        }
        function older() {
            probe.check(!busy, "overlapping older request");
            olderRequests++;
            pageJson = "";
            busy = true;
            return true;
        }
        function deliver(first) {
            const split = probe.now - probe.day;
            pageJson = JSON.stringify({
                generation: "0123456789abcdef", at_head: first,
                window_lo_ms: first ? split : probe.now - 3 * probe.day,
                window_hi_ms: first ? probe.now : split,
                end: first ? "More" : "OldestRecorded",
                next_cursor: first ? { generation: "0123456789abcdef", tsMs: split, id: 3 } : null,
                coverage: first ? [{ kind: "Recorded", start_ms: split, end_ms: probe.now }] : [],
                gaps: first ? [{ start_ms: probe.now - 2300, end_ms: probe.now - 2100 }] : [],
                events: first ? [
                    probe.event(3, probe.now - 900, "new.example.org", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
                    probe.event(2, probe.now - 1000, "new.example.org", "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
                ]
                              : [probe.event(1, split - 1000, "old.example.org")]
            });
            canOlder = first;
            busy = false;
        }
    }

    Component {
        id: component
        ChangesPage {
            anchors.fill: parent
            history: mockHistory
            bridgeConnected: true
            onDraftRequested: prefillJson => probe.draft = prefillJson
        }
    }
    Timer {
        interval: 8000
        running: true
        onTriggered: {
            console.warn("CHANGES_FAILED: probe stalled");
            Qt.quit();
        }
    }
    Component.onCompleted: safely(() => {
        const entry = Qt.createComponent("qrc:/qt/qml/com/snitchwatch/shell/qml/main.qml");
        check(entry.status === Component.Ready, entry.errorString());
        const main = entry.createObject(null, {visible: false});
        const action = main.globalDrawer.actions.find(item => item.text === "What's Changed");
        check(action && action.visible && action.enabled, "drawer action unavailable");
        action.trigger();
        const page = main.pageStack.currentItem;
        check(page.objectName === "changesPage" && !page.canCompare, "missing unavailable page");
        find(page, "changesOpenHistory").clicked();
        check(main.pageStack.currentItem.title === "Connection History", "History link failed");
        main.destroy();

        comparisonPage = component.createObject(probe.contentItem);
        check(mockHistory.starts === 1 && !comparisonPage.canCompare, "history opt-in not respected");
        comparisonPage.begin();
        check(mockHistory.refreshes === 0, "requested history with recording disabled");
        mockHistory.statusJson = '{"enabled":true,"recording":true,"generation":"0123456789abcdef"}';
        find(comparisonPage, "changesCompare").clicked();
        comparisonPage.begin();
        check(mockHistory.refreshes === 1 && comparisonPage.scanning, "compare was not single-flight");
        mockHistory.deliver(true);
        Qt.callLater(() => safely(() => {
            check(mockHistory.olderRequests === 1, "older page was not requested exactly once");
            mockHistory.deliver(false);
            Qt.callLater(() => safely(() => {
                const page = comparisonPage;
                check(!page.scanning && page.report, "comparison failed: " + page.message);
                check(page.report.recentCount === 2 && page.report.baselineCount === 1, "bad totals");
                const digest = page.report.digest;
                check(digest.allowed === 2 && digest.gapRegions === 1 && digest.gapMs === 200,
                      "digest did not isolate the selected period and its gap");
                const counts = find(page, "activityDigestCounts");
                const coverage = find(page, "activityDigestCoverage");
                const rule = find(page, "activityDigestRule");
                check(counts && counts.visible && counts.text.includes("2 allowed"), "digest count missing");
                check(coverage && coverage.text.includes("Reported gap regions: 1"), "digest coverage missing");
                check(rule && rule.textFormat === Text.PlainText && rule.text.includes("<b>literal</b>"),
                      "observed rule versions were missing or rendered as markup");
                const sampleButton = find(page, "changesSamples");
                const reviewed = find(page, "changesReviewed");
                check(sampleButton && reviewed, "finding controls were not created");
                reviewed.clicked();
                check(reviewed.checked, "review choice did not update");
                sampleButton.clicked();
                const draftButton = find(page, "changesDraft");
                check(draftButton && draftButton.visible, "draft unavailable");
                draftButton.clicked();
                check(draft.includes("new.example.org"), "draft did not use the selected destination");
                find(page, "changesCompare").clicked();
                check(!page.report && Object.keys(page.reviewed).length === 0, "refresh retained results");
                page.bridgeConnected = false;
                mockHistory.deliver(false);
                Qt.callLater(() => safely(() => {
                    check(!page.scanning && !page.report && mockHistory.olderRequests === 1,
                          "a reply from the disconnected session revived results");
                    waitingForSuspend = true;
                    page.destroy();
                }));
            }));
        }));
    })
}
"#;

#[test]
fn changes_navigation_comparison_invalidation_and_draft_are_wired() {
    init_headless_qt_env();
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let loaded = Arc::new(AtomicBool::new(false));
    let guard = engine.as_mut().map(|engine| {
        let loaded = Arc::clone(&loaded);
        engine.on_object_created(move |_, root, _| {
            loaded.store(!root.is_null(), Ordering::SeqCst);
        })
    });
    let captured = capture_stderr(|| {
        engine.as_mut().unwrap().load_data(
            &QByteArray::from(PROBE),
            &QUrl::from("qrc:/changes_probe.qml"),
        );
        if loaded.load(Ordering::SeqCst) {
            app.as_mut().unwrap().exec();
        }
    });
    drop(guard);
    assert!(loaded.load(Ordering::SeqCst), "{captured}");
    assert!(captured.contains("CHANGES_COMPLETE"), "{captured}");
    assert!(!captured.contains("CHANGES_FAILED"), "{captured}");
    assert!(!captured.contains("TypeError"), "{captured}");
    assert!(!captured.contains("Unable to assign"), "{captured}");
}
