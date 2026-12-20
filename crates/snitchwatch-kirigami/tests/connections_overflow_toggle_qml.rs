//! Exercise real header arrows and context-menu toggles after scrolling through
//! 25 programs, with no filter, a text filter, and active default attention filtering.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};

#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

const PROBE_URL: &str = "qrc:/connections_overflow_toggle_probe.qml";
const DONE_MARKER: &str = "OVERFLOW_TOGGLE_PROBE_DONE";

#[test]
fn overflow_group_toggles_remain_effective_with_and_without_filters() {
    init_headless_qt_env();
    // Keep the model limited to this probe's fixtures.
    std::env::remove_var("SNITCHWATCH_DEMO");

    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let root_ok = Arc::new(AtomicBool::new(false));

    let qml = r#"
import QtQuick
import QtQuick.Window
import QtTest
import com.snitchwatch.shell

Window {
    id: probe
    visible: true
    width: 800
    height: 480
    property var failures: []
    property var scenarios: ["default-attention", "unfiltered", "text-filter"]
    property int scenario: 0
    property int program: 0
    property int phase: 0
    property int rowIndex: 0
    property int stride: 1
    property int waits: 0
    property string menuGeometry: ""
    property bool beforeExpanded: false
    property int beforeCount: 0
    property real maximumScroll: 0
    property int scenarioFailures: 0
    readonly property string recommendedRule: "snitchwatch-default-chronyd"
    Component.onCompleted: MapBandState.collapsed = true

    ConnectionsModel { id: model }
    QtObject {
        id: feedStub
        property bool ok: true
        function submitVerdict(rowId, choice, scope, duration, bindableProcessPath) {}
    }
    ConnectionsPage {
        id: page
        anchors.fill: parent
        bridgeFeed: feedStub
        model: model
    }
    TestCase { id: tc; name: "overflow"; when: false }
    function expect(ok, what) {
        if (!ok) failures.push(scenarios[scenario] + " program " + program + ": " + what);
    }
    function send(message) { model.applyServerMessageJson(JSON.stringify(message)); }
    function programName(i) { return scenarios[scenario] + "-app-" + (i < 10 ? "0" : "") + i; }
    function row(i) {
        return { id: programName(i), process: programName(i), processPath: null,
                 dstHost: "match.example.com", dstIp: "", dstPort: 443,
                 protocol: "tcp", direction: "outgoing", action: "allow",
                 bytesSent: 0, bytesReceived: 0, startedAtMs: 1 };
    }
    function arrow(item) {
        if (item.visible && (String(item.source) === "arrow-down"
                             || String(item.source) === "arrow-right")) return item;
        const kids = item.children || [];
        for (const child of kids) {
            const found = arrow(child);
            if (found) return found;
        }
        return null;
    }
    function menuItem() {
        const menu = page.connectionActions.menu;
        for (let i = 0; i < menu.count; ++i) {
            const item = menu.itemAt(i);
            if (item && item.objectName === "groupConnectionsAction") return item;
        }
        return null;
    }
    function header() { return page.connectionList.itemAtIndex(rowIndex); }
    function remember() {
        beforeExpanded = header().expanded;
        beforeCount = model.count;
    }
    function checkToggle(route) {
        const item = header();
        expect(item && item.groupKey === programName(program), route + " lost the target header");
        expect(item && item.expanded !== beforeExpanded, route + " did not change expanded");
        expect(beforeExpanded ? model.count < beforeCount : model.count > beforeCount,
               route + " did not change visible descendants (" + beforeCount + " -> " + model.count + ")");
    }
    function finish() {
        runner.stop();
        for (const failure of failures) console.warn("OVERFLOW_FAILURE " + failure);
        console.warn("OVERFLOW_TOGGLE_PROBE_DONE failures=" + failures.length);
        Qt.quit();
    }

    Timer {
        id: runner
        interval: 25
        running: true
        repeat: true
        onTriggered: {
            try {
                const list = page.connectionList;
                // A closing popup overlay can still intercept the next click.
                if ((phase === 2 || phase === 8) && page.connectionActions.menu.visible) {
                    if (++waits < 80) return;
                    throw new Error("context menu did not finish closing");
                }
                if (phase === 2 || phase === 8) waits = 0;
                if (phase === 0) {
                    scenarioFailures = failures.length;
                    if (scenario === 0) expect(model.filterNeedsAttention, "attention should default on");
                    page.connectionActions.close();
                    model.setFilterQuery("");
                    model.setNeedsAttention(scenarios[scenario] === "default-attention");
                    probe.send({ action: "clearConnectionRows" });
                    const rows = [];
                    for (let i = 0; i < 25; ++i) rows.push(probe.row(i));
                    // A known recommended rule and baseline make attention truly
                    // active. The other 25 programs remain unhandled matches.
                    if (scenarios[scenario] === "default-attention") rows.push(Object.assign(probe.row(25), {
                        id: "handled", process: "chronyd", processPath: "/usr/sbin/chronyd",
                        matchedRule: recommendedRule
                    }));
                    probe.send({ action: "insertConnectionRows", rows: rows });
                    probe.send({ action: "setRules", rules: scenarios[scenario] === "default-attention" ? [
                        { name: recommendedRule, enabled: true, action: "allow", toggleable: true }
                    ] : [] });
                    model.setFilterQuery(scenarios[scenario] === "text-filter" ? "match.example" : "");
                    // Flush pending inserts through an existing synchronous setter.
                    model.setPendingOnly(false);
                    program = 0;
                    rowIndex = 0;
                    maximumScroll = 0;
                } else if (phase === 1) {
                    if (scenarios[scenario] === "default-attention") expect(model.backgroundCount === 1,
                                               "attention fixture did not hide its handled row");
                    expect(model.matchingCount === 25, "expected 25 matching programs");
                    expect(list.contentHeight > list.height && list.height > 0,
                           "fixture does not overflow a usable viewport");
                } else if (phase === 2) {
                    list.positionViewAtIndex(rowIndex, ListView.Beginning);
                    list.forceLayout();
                } else if (phase === 3) {
                    const item = header();
                    if (!item || item.groupKey !== programName(program) || !arrow(item)) {
                        if (++waits < 80) return;
                        throw new Error("header/arrow did not materialize at " + rowIndex);
                    }
                    waits = 0;
                    maximumScroll = Math.max(maximumScroll, list.contentY - list.originY);
                    stride = item.expanded ? 4 : 1;
                    remember();
                    const icon = arrow(item);
                    tc.mouseClick(icon, icon.width / 2, icon.height / 2);
                } else if (phase === 4) {
                    checkToggle("arrow first click");
                    remember();
                    const icon = arrow(header());
                    tc.mouseClick(icon, icon.width / 2, icon.height / 2);
                } else if (phase === 5 || phase === 8) {
                    if (phase === 5) checkToggle("arrow second click");
                    remember();
                    menuGeometry = "";
                    tc.mouseClick(header(), 2, 2, Qt.RightButton);
                } else if (phase === 6 || phase === 9) {
                    const item = menuItem();
                    if (!page.connectionActions.menu.opened || !item || !item.visible || item.width <= 0) {
                        if (++waits < 80) return;
                        throw new Error("right-click menu did not become ready");
                    }
                    const point = item.mapToItem(null, 0, 0);
                    const geometry = [point.x, point.y, item.width, item.height].join(",");
                    if (menuGeometry !== geometry) {
                        menuGeometry = geometry;
                        if (++waits < 80) return;
                        throw new Error("context menu geometry did not settle");
                    }
                    waits = 0;
                    expect(page.connectionActions.valid(), "right-click target invalid");
                    tc.mouseClick(item, item.width / 2, item.height / 2);
                } else if (phase === 7) {
                    checkToggle("context menu first click");
                } else if (phase === 10) {
                    checkToggle("context menu second click");
                    page.connectionActions.close();
                    program++;
                    rowIndex += stride;
                    if (program < 25) { phase = 2; return; }
                    expect(maximumScroll > list.height, "did not scroll beyond the first viewport");
                    console.warn("OVERFLOW_SCENARIO " + scenarios[scenario] + " groups=25 failures="
                                 + (failures.length - scenarioFailures));
                    scenario++;
                    if (scenario === scenarios.length) { finish(); return; }
                    phase = 0;
                    return;
                }
                phase++;
            } catch (error) {
                expect(false, "phase " + phase + " threw: " + error);
                finish();
            }
        }
    }
    Timer {
        interval: 120000
        running: true
        onTriggered: { probe.expect(false, "probe timed out"); probe.finish(); }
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
        if let Some(app) = app.as_mut() {
            app.exec();
        }
    });
    drop(guard);
    for line in captured
        .lines()
        .filter(|line| line.contains("OVERFLOW_SCENARIO"))
    {
        eprintln!("{line}");
    }

    assert!(
        root_ok.load(Ordering::SeqCst),
        "probe root was null:\n{captured}"
    );
    let bad: Vec<&str> = captured
        .lines()
        .filter(|l| l.contains(PROBE_URL) || l.contains("OVERFLOW_FAILURE"))
        .filter(|l| !l.contains(DONE_MARKER))
        .collect();
    assert!(
        bad.is_empty(),
        "overflow toggle probe failed:\n{}",
        bad.join("\n")
    );
    assert!(
        captured.contains(DONE_MARKER),
        "probe never finished; stderr:\n{captured}"
    );
}
