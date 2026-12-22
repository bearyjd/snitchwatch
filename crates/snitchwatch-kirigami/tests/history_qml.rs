//! Exercise the History drawer and page without a recording bridge.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

#[test]
fn drawer_opens_history_with_explicit_consent_and_page_local_filters() {
    init_headless_qt_env();
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let loaded = Arc::new(AtomicBool::new(false));
    let qml = r#"
import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ApplicationWindow {
    id: root
    width: 900; height: 720; visible: true

    pageStack.initialPage: Kirigami.Page { title: "Connections" }
    HistoryController { id: historyController }
    StackNav { id: nav; stack: root.pageStack }
    globalDrawer: GlobalDrawer {
        id: drawer
        window: root
        nav: nav
        pages: ({history: historyPage})
    }
    Component {
        id: historyPage
        HistoryPage { controller: historyController }
    }
    function find(item, name) {
        if (item.objectName === name) return item;
        for (const child of item.children) {
            const result = find(child, name);
            if (result) return result;
        }
        return null;
    }

    Timer {
        interval: 400
        running: true
        onTriggered: {
            try {
                const entry = drawer.actions.find(item => item.text === "Connection History");
                if (!entry) throw new Error("History action missing");
                entry.trigger();
                const page = root.pageStack.currentItem;
                if (page.title !== "Connection History" || !root.find(page, "historyUnavailable").visible)
                    throw new Error("Old bridge state must be unavailable");
                const enable = root.find(page, "historyEnable");
                if (enable.visible || page.status || historyController.busy)
                    throw new Error("History must wait for explicitly supplied bridge state");

                historyController.available = true;
                historyController.statusJson = JSON.stringify({enabled:false, recording:false,
                    retentionDays:7, budgetMib:64, databasePath:"/test/history.db", health:"off"});
                if (!enable.visible || !enable.enabled)
                    throw new Error("Enable action is missing for a supported, disabled bridge");
                enable.clicked();
                if (historyController.busy)
                    throw new Error("Opening consent must not issue a request");

                historyController.pageJson = JSON.stringify({events:[],
                    coverage:[], gaps:[], window_lo_ms:1, window_hi_ms:30});
                const recent = {action:"deny", process_path:"/usr/bin/browser",
                    dst_host:"example.test", ts_ms:25};
                const old = {action:"allow", process_path:"/usr/bin/backup",
                    dst_host:"backup.test", ts_ms:5};
                root.find(page, "historyAppFilter").text = "BROWSER";
                root.find(page, "historyDestinationFilter").text = "example";
                root.find(page, "historyVerdictFilter").currentIndex = 2;
                page.timeFloor = 10;
                if (!page.matches(recent) || page.matches(old)
                    || page.matches(Object.assign({}, recent, {ts_ms:1}))
                    || page.matches(Object.assign({}, recent, {action:"allow"})))
                    throw new Error("Application, destination, time and verdict filters must combine");
                if (page.searchLimit !== 8 || page.records.events.length !== 0)
                    throw new Error("The page must retain a bounded search without fabricating rows");
                const standing = page.coverageNotes({stock_default_unobservable: "Yes", no_gui_prompts: "Yes"});
                if (!standing.includes("default action") || !standing.includes("prompt arrived without a GUI")
                    || !standing.includes("earlier sessions"))
                    throw new Error("Current coverage must retain known gaps and older-session uncertainty");
                const expected = {
                    "bridge-down": "bridge was not running",
                    "daemon-disconnected": "disconnected from the bridge",
                    "upstream-loss": "daemon reported dropped events",
                    "queue-overflow": "too fast to be recorded",
                    "admission-drop": "not admitted",
                    "write-failed": "could not be written",
                    "disabled": "turned off",
                    "evicted": "removed to stay within",
                    "clock-jump": "clock",
                    "uncertain": "not certain"
                };
                for (const cause of Object.keys(expected)) {
                    const label = page.labelGapCause(cause);
                    if (typeof label !== "string" || label.length === 0 || label.includes(cause)
                        || !label.includes(expected[cause]))
                        throw new Error("Gap cause " + cause + " has no plain label: " + label);
                    // The row shows no number, so no label may point at one.
                    if (/at least|this many/i.test(label))
                        throw new Error("Gap cause " + cause + " names a count the row does not show: " + label);
                }
                for (const odd of ["future-cause", "", null, undefined, 7]) {
                    const label = page.labelGapCause(odd);
                    if (typeof label !== "string" || label.length === 0)
                        throw new Error("Unknown gap cause must still have a label: " + odd);
                    if (typeof odd === "string" && odd && !label.includes(odd))
                        throw new Error("Unknown gap cause must be named, not hidden: " + label);
                }
                historyController.pageJson = JSON.stringify({events:[], coverage:[],
                    gaps:[{cause:"queue-overflow", start_ms:2, end_ms:9}], window_lo_ms:1, window_hi_ms:30});
                const row = root.find(page, "historyGapRow");
                if (!row || row.text.includes("queue-overflow") || !row.text.includes("too fast to be recorded"))
                    throw new Error("A gap row must show the plain label, not the wire value");
                // H02 GUI half: Clear and the raise-only retention picker.
                const controlNote = root.find(page, "historyControlUnavailable");
                if (!controlNote || !controlNote.visible || !controlNote.text.includes("unavailable"))
                    throw new Error("A bridge without history controls must say so");
                for (const name of ["historyClear", "historyRetention", "historyRetentionApply", "historyRetentionReduce"]) {
                    if (root.find(page, name).visible)
                        throw new Error(name + " must stay hidden without historyControlV1");
                }
                historyController.controlAvailable = true;
                if (root.find(page, "historyRetention").visible)
                    throw new Error("Retention must wait for recorded consent: there are no settings to adjust");
                if (controlNote.visible)
                    throw new Error("The unavailable note must go once controls are advertised");
                const clear = root.find(page, "historyClear");
                if (!clear.visible || !clear.enabled)
                    throw new Error("Clear history is missing for a bridge with controls");
                const retention = root.find(page, "historyRetention");
                const apply = root.find(page, "historyRetentionApply");
                const reduce = root.find(page, "historyRetentionReduce");
                const choices = () => Array.from(retention.model, c => c.value).join(",");
                const setStatus = days => historyController.statusJson = JSON.stringify({enabled:true,
                    recording:true, retentionDays:days, budgetMib:64, databasePath:"/test/history.db", health:"ready",
                    consent:{textId:"t", acceptedMs:1}});
                setStatus(7);
                if (choices() !== "7,30,90" || apply.enabled || !reduce.visible)
                    throw new Error("At 7 days the picker offers 7,30,90: " + choices());
                setStatus(30);
                if (choices() !== "30,90" || retention.currentValue !== 30 || apply.enabled)
                    throw new Error("At 30 days the picker must not offer less: " + choices());
                if (!reduce.text.includes("Shorter retention") || !reduce.text.includes("not available"))
                    throw new Error("Reduction must be shown as unavailable, with a reason: " + reduce.text);
                const rangeDelete = root.find(page, "historyRangeDelete");
                if (!rangeDelete || rangeDelete.visible)
                    throw new Error("Basic history controls must not expose scoped range deletion");
                retention.currentIndex = 1;
                if (!apply.enabled || retention.currentValue !== 90)
                    throw new Error("Choosing a longer retention must allow Apply");
                setStatus(90);
                if (choices() !== "90" || apply.enabled)
                    throw new Error("At the maximum nothing can be raised: " + choices());
                apply.clicked();
                if (historyController.busy)
                    throw new Error("Apply with nothing to raise must not issue a request");

                const overlay = root.overlay;
                historyController.clearJson = JSON.stringify({count:7, fromMs:1000, toMs:2000,
                    approxBytes:2048, leftover:false});
                const clearText = root.find(overlay, "historyClearText");
                if (!clearText || !clearText.visible || !clearText.text.includes("7 events"))
                    throw new Error("The Clear dialog must show the exact count: " + (clearText ? clearText.text : "absent"));
                if (clearText.text.includes("earlier removal"))
                    throw new Error("No leftover note without a leftover");
                historyController.clearJson = JSON.stringify({count:1, fromMs:null, toMs:null,
                    approxBytes:10, leftover:true});
                if (!/removes 1 event\b/.test(clearText.text))
                    throw new Error("A count of one is singular: " + clearText.text);
                if (!clearText.text.includes("earlier removal"))
                    throw new Error("A leftover must be disclosed: " + clearText.text);
                // A dialog left open without a live preview token must not clear.
                root.find(overlay, "historyClearConfirm").clicked();
                if (historyController.busy || historyController.clearJson !== ""
                    || !historyController.notice.includes("Nothing was cleared"))
                    throw new Error("Confirm without a live preview must send nothing and say so: "
                        + historyController.notice);
                historyController.clearJson = JSON.stringify({count:2, fromMs:1, toMs:2, approxBytes:1, leftover:false});
                root.find(overlay, "historyClearCancel").clicked();
                if (historyController.clearJson !== "")
                    throw new Error("Cancel must drop the preview");
                historyController.controlAvailable = false;
                if (root.find(page, "historyClear").visible)
                    throw new Error("Losing the capability must hide Clear again");
                console.warn("HISTORY_COMPLETE");
            } catch (error) {
                console.warn("HISTORY_FAILED: " + error);
            } finally { Qt.quit(); }
        }
    }
}
"#;

    let guard = engine.as_mut().map(|engine| {
        let loaded = loaded.clone();
        engine.on_object_created(move |_, object, _| {
            loaded.store(!object.is_null(), Ordering::SeqCst);
        })
    });
    let captured = capture_stderr(|| {
        if let Some(engine) = engine.as_mut() {
            engine.load_data(
                &QByteArray::from(qml),
                &QUrl::from("qrc:/history_probe.qml"),
            );
        }
        if loaded.load(Ordering::SeqCst) {
            if let Some(app) = app.as_mut() {
                app.exec();
            }
        }
    });
    drop(guard);

    assert!(loaded.load(Ordering::SeqCst), "{captured}");
    assert!(captured.contains("HISTORY_COMPLETE"), "{captured}");
    assert!(!captured.contains("TypeError"), "{captured}");
    assert!(!captured.contains("ReferenceError"), "{captured}");
    assert!(!captured.contains("Binding loop detected"), "{captured}");
}
