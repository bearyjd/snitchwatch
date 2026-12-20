//! The reverse pivot (destination to apps, C04) by keyboard and under live
//! updates, with REAL key events (QtTest `keyClick`): the Menu key opens a
//! domain header's / a row's menu, arrows reach "Show apps that connected to
//! ...", Enter fires it, the list then shows exactly the apps that connected
//! (exact match: no lookalike hosts), rows inserted, updated, removed and
//! reordered while the pivot is on or the menu is open never change which
//! destination is pivoted (it is the one captured when the menu opened), and
//! Clear pivot works from the keyboard. Each step waits on an observable, not
//! a fixed tick. Run headless with `QT_QPA_PLATFORM=offscreen`.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};

#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

const PROBE_URL: &str = "qrc:/connections_destination_pivot_probe.qml";
const DONE_MARKER: &str = "PIVOT_PROBE_DONE";

const QML: &str = r#"
import QtQuick
import QtQuick.Window
import QtTest
import com.snitchwatch.shell

Window {
    id: probe
    visible: true
    width: 1400
    height: 4000
    property var failures: []
    property int step: 0
    property int stalls: 0
    readonly property int maxStalls: 600
    property string lastSignature: ""
    readonly property var actions: page.connectionActions
    readonly property var menu: page.connectionActions.menu
    readonly property var list: page.connectionList

    QtObject {
        id: feedStub
        property bool ok: true
        function appBoundRulesFor(rowId) { return true; }
        function submitVerdict(rowId, choice, scope, duration, bindableProcessPath) { return true; }
    }
    ConnectionsHeader { id: header; width: parent.width; model: model; title: "Connections" }
    ConnectionsPage {
        id: page
        anchors { top: header.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }
        bridgeFeed: feedStub
        model: ConnectionsModel { id: model }
    }
    TestCase { id: tc; name: "pivot"; when: false }

    function expect(ok, what) { if (!ok) probe.failures.push("step " + probe.step + ": " + what); }
    function treeSignature() {
        const out = [String(probe.activeFocusItem)];
        const walk = (item, depth) => {
            if (!item || depth > 40) return;
            out.push(item.visible ? 1 : 0, Math.round(item.x), Math.round(item.y),
                     Math.round(item.width), Math.round(item.height));
            for (let i = 0; i < item.children.length; ++i) walk(item.children[i], depth + 1);
        };
        walk(probe.contentItem, 0);
        return out.join(",");
    }
    function conn(id, process, host, ip) {
        return { id: id, process: process, processPath: "/usr/bin/" + process, dstHost: host,
                 dstIp: ip, dstPort: 443, protocol: "tcp", direction: "outgoing",
                 action: "allow", bytesSent: 0, bytesReceived: 0, startedAtMs: 1 };
    }
    readonly property string rec: "snitchwatch-default-chronyd"
    function send(msg) { model.applyServerMessageJson(JSON.stringify(msg)); }
    // The apps (level-0 headers) the list shows, sorted.
    function apps() {
        const out = [];
        for (let i = 0; i < probe.list.count; ++i) {
            const item = probe.list.itemAtIndex(i);
            if (item && item.isGroupHeader && item.groupLevel === 0) out.push(String(item.groupKey).replace("/usr/bin/", ""));
        }
        return out.sort();
    }
    function dump() {
        const out = [];
        for (let i = 0; i < probe.list.count; ++i) {
            const item = probe.list.itemAtIndex(i);
            out.push(item ? (item.isGroupHeader ? "H" + item.groupLevel + ":" + item.groupKey : "R:" + item.rowId) : "null");
        }
        return out.join(" | ");
    }
    function appsAre(expected) { return JSON.stringify(probe.apps()) === JSON.stringify(expected.slice().sort()); }
    function headerIndex(level, key) {
        for (let i = 0; i < probe.list.count; ++i) {
            const item = probe.list.itemAtIndex(i);
            if (item && item.isGroupHeader && item.groupLevel === level && item.groupKey === key) return i;
        }
        return -1;
    }
    function find(root, pred) {
        if (!root) return null;
        if (pred(root)) return root;
        const kids = root.children || [];
        for (let i = 0; i < kids.length; ++i) {
            const f = probe.find(kids[i], pred);
            if (f) return f;
        }
        return null;
    }
    function named(name) { return probe.find(page, it => it.objectName === name); }
    function settled() { return probe.menu.opened || !probe.menu.visible; }
    function menuOpen() { return probe.settled() && probe.menu.opened; }
    function menuClosed() { return probe.settled() && !probe.menu.visible; }
    function current() { return probe.menu.itemAt(probe.menu.currentIndex); }
    function menuItem(name) {
        for (let i = 0; i < probe.menu.count; ++i) {
            const item = probe.menu.itemAt(i);
            if (item && item.objectName === name) return item;
        }
        return null;
    }
    // Up to the top (the menu does not wrap), then Down to `name`.
    function highlight(name) {
        for (let i = 0; i < probe.menu.count + 1; ++i) tc.keyClick(Qt.Key_Up);
        for (let i = 0; i < probe.menu.count * 2 + 2; ++i) {
            const item = probe.current();
            if (item && item.objectName === name) return true;
            tc.keyClick(Qt.Key_Down);
        }
        return false;
    }
    function openMenuAt(index) {
        probe.list.currentIndex = index;
        probe.list.forceActiveFocus();
        tc.keyClick(Qt.Key_Menu);
    }
    function pivotByKeyboard() {
        probe.expect(probe.highlight("pivotDestinationAction"), "arrows never reach the pivot action");
        tc.keyClick(Qt.Key_Return);
    }
    function onList() {
        const f = probe.activeFocusItem;
        return f === probe.list || (f !== null && f === probe.list.currentItem);
    }

    // Each step: `wait` returns "" once its observable holds (and the tree has
    // been still for a tick), else what it waits for; `run` then acts.
    readonly property var steps: [
        // 0: four apps on four destinations, grouped.
        { wait: () => "", run: () => {
            model.setGroupedMode(true);
            // chronyd is "handled" (an enabled recommended rule allowed it, and
            // it was seen at the baseline): the default list collapses it into
            // "Background and system", but it did connect to cdn.example.com.
            probe.send({ action: "clearConnectionRows" });
            probe.send({ action: "insertConnectionRows", rows: [
                probe.conn("r1", "firefox", "cdn.example.com", "1.1.1.1"),
                probe.conn("r2", "curl", "cdn.example.com", "1.1.1.1"),
                probe.conn("r3", "slack", "other.example.org", "2.2.2.2"),
                probe.conn("r4", "nc", "notexample.com", "3.3.3.3"),
                Object.assign(probe.conn("h1", "chronyd", "cdn.example.com", "1.1.1.1"), { matchedRule: probe.rec })] });
            probe.send({ action: "setRules", rules: [
                { name: probe.rec, enabled: true, action: "allow", toggleable: true }] });
        } },
        // 1: an idle pivot bar takes no room; open firefox to reach its domain header.
        { wait: () => probe.appsAre(["firefox", "curl", "slack", "nc"]) ? "" : "four app headers", run: () => {
            const bar = probe.named("destinationPivotBar");
            probe.expect(bar !== null && !bar.visible && bar.height === 0, "an idle pivot bar must take no height");
            probe.expect(model.backgroundCount === 1, "chronyd should be collapsed: " + model.backgroundCount);
            const group = probe.named("backgroundGroup");
            probe.expect(group && group.visible, "the background group is missing before the pivot");
            model.toggleProcessGroup("/usr/bin/firefox");
        } },
        // 2: the Menu key on the example.com domain header.
        { wait: () => probe.headerIndex(1, "example.com") >= 0 ? "" : "firefox's example.com domain header", run: () => {
            probe.openMenuAt(probe.headerIndex(1, "example.com"));
        } },
        // 3: the menu offers the pivot for that domain; arrows reach it, Enter fires it.
        { wait: () => probe.menuOpen() ? "" : "menu open", run: () => {
            const t = probe.actions.target;
            probe.expect(t && t.header && t.destKind === "domain" && t.destKey === "example.com",
                         "captured the wrong destination: " + JSON.stringify(t));
            const item = probe.menuItem("pivotDestinationAction");
            probe.expect(item && item.visible && item.enabled && item.text.indexOf("example.com") >= 0,
                         "no usable pivot item: " + (item ? item.text : "missing"));
            probe.pivotByKeyboard();
        } },
        // 4: only the apps that connected to example.com (not notexample.com, not
        // example.org); then rows update while the pivot is open.
        { wait: () => probe.menuClosed() && model.destinationPivotKind === "domain" ? "" : "the pivot to apply", run: () => {
            probe.expect(model.destinationPivotKey === "example.com", "key: " + model.destinationPivotKey);
            probe.expect(model.grouped, "the pivot must show the apps, grouped");
            probe.expect(probe.appsAre(["firefox", "curl", "chronyd"]), "apps (the handled one included): " + JSON.stringify(probe.apps()));
            const group = probe.named("backgroundGroup"), showing = probe.named("showingRow");
            probe.expect(group && !group.visible && showing && !showing.visible,
                         "the background controls misdescribe a pivoted list");
            probe.expect(model.filterSummary.indexOf("example.com") >= 0, "summary: " + model.filterSummary);
            const bar = probe.named("destinationPivotBar");
            probe.expect(bar && bar.visible, "the pivot bar is not shown");
            const text = probe.named("destinationPivotText");
            probe.expect(text && text.text.indexOf("the domain example.com") >= 0, "bar text: " + (text ? text.text : "missing"));
            probe.send({ action: "insertConnectionRows", rows: [
                probe.conn("r5", "wget", "cdn.example.com", "1.1.1.1"),
                probe.conn("r6", "dig", "elsewhere.net", "5.5.5.5")] });
            probe.send({ action: "updateConnectionRows", rows: [probe.conn("r2", "curl", "elsewhere.net", "4.4.4.4")] });
        } },
        // 5: wget appeared, dig never did, curl left; clear through the model.
        { wait: () => model.totalCount === 7 && probe.appsAre(["firefox", "wget", "chronyd"]) ? "" : "wget in, curl out", run: () => {
            probe.expect(model.destinationPivotKey === "example.com", "the pivot must survive row updates");
            probe.expect(model.setDestinationPivot("", ""), "clearing must succeed");
            probe.expect(model.destinationPivotKind === "", "kind after clear: " + model.destinationPivotKind);
            // A domain-level header of IP-only rows is keyed by the raw IP: the
            // bar must not call an address "the domain".
            const text = probe.named("destinationPivotText");
            for (const ip of ["192.0.2.7", "2001:db8::7"]) {
                probe.expect(model.setDestinationPivot("domain", ip), "pivot on " + ip + " refused");
                probe.expect(text.text.indexOf("Apps that connected to " + ip + ".") === 0,
                             "IP pivot text: " + text.text);
                probe.expect(text.text.indexOf("the domain") < 0, "an address was called a domain: " + text.text);
            }
            probe.expect(model.setDestinationPivot("", ""), "clearing the IP pivot must succeed");
        } },
        // 6: everything is back, chronyd collapsed again; open the menu on example.com.
        { wait: () => probe.appsAre(["firefox", "curl", "slack", "nc", "wget", "dig"]) && probe.headerIndex(1, "example.com") >= 0
              ? "" : "all six apps back, have " + JSON.stringify(probe.apps()) + " domain idx " + probe.headerIndex(1, "example.com")
                + " count " + probe.list.count + " " + probe.dump() + " listH " + probe.list.height + " winH " + probe.height + " kind " + model.destinationPivotKind, run: () => {
            const group = probe.named("backgroundGroup");
            probe.expect(model.backgroundCount === 1 && group && group.visible, "the background group did not come back");
            probe.openMenuAt(probe.headerIndex(1, "example.com"));
        } },
        // 7: with the menu open, the list changes under it: the row the menu
        // was opened on disappears and another app takes the top.
        { wait: () => probe.menuOpen() ? "" : "menu open", run: () => {
            probe.expect(probe.actions.target.destKey === "example.com", "captured: " + probe.actions.target.destKey);
            probe.send({ action: "removeConnectionRows", ids: ["r1"] });
            probe.send({ action: "insertConnectionRows", rows: [probe.conn("r7", "aaa", "zzz.org", "6.6.6.6")] });
            probe.send({ action: "moveConnetionRows", ids: ["r7", "r3"] });
        } },
        // 8: dispatch from the captured target, not from whatever is there now.
        { wait: () => model.totalCount === 7 && probe.appsAre(["curl", "slack", "nc", "wget", "dig", "aaa"])
              ? "" : "the list to change under the menu", run: () => {
            probe.expect(probe.menu.opened, "the menu closed itself while rows updated");
            probe.pivotByKeyboard();
        } },
        // 9: the pivot is the destination captured when the menu opened; clear it from the keyboard.
        { wait: () => probe.menuClosed() && model.destinationPivotKind === "domain" ? "" : "the pivot to apply", run: () => {
            probe.expect(model.destinationPivotKey === "example.com", "stale target: " + model.destinationPivotKey);
            probe.expect(probe.appsAre(["wget", "chronyd"]), "apps: " + JSON.stringify(probe.apps()));
            const button = probe.named("clearPivotButton");
            probe.expect(button && button.visible && button.activeFocusOnTab, "Clear pivot is not a visible Tab stop");
            button.forceActiveFocus();
            tc.keyClick(Qt.Key_Return);
        } },
        // 10: cleared, focus back on the list; switch to the flat view.
        { wait: () => model.destinationPivotKind === "" ? "" : "the pivot to clear", run: () => {
            probe.expect(probe.onList(), "focus was lost after Clear pivot: " + probe.activeFocusItem);
            const bar = probe.named("destinationPivotBar");
            probe.expect(bar && !bar.visible && bar.height === 0, "the pivot bar stayed after clearing");
            model.setGroupedMode(false);
        } },
        // 11: a plain row's menu pivots on its host.
        { wait: () => !model.grouped && probe.list.count === 6 && model.visibleRowIndex("r5") >= 0 ? "" : "the flat list", run: () => {
            probe.openMenuAt(model.visibleRowIndex("r5"));
        } },
        { wait: () => probe.menuOpen() ? "" : "menu open", run: () => {
            const t = probe.actions.target;
            probe.expect(t && !t.header && t.destKind === "host" && t.destKey === "cdn.example.com",
                         "captured the wrong destination: " + JSON.stringify(t));
            const item = probe.menuItem("pivotDestinationAction");
            probe.expect(item && item.visible && item.text.indexOf("cdn.example.com") >= 0, "no pivot item for a row");
            probe.pivotByKeyboard();
        } },
        // 13: host pivot: exactly that host, shown grouped.
        { wait: () => probe.menuClosed() && model.destinationPivotKind === "host" ? "" : "the host pivot", run: () => {
            probe.expect(model.destinationPivotKey === "cdn.example.com", "key: " + model.destinationPivotKey);
            probe.expect(model.grouped, "a flat row's pivot must show the apps, grouped");
            probe.expect(probe.appsAre(["wget", "chronyd"]), "apps: " + JSON.stringify(probe.apps()));
            probe.expect(model.setDestinationPivot("", ""), "clear");
            // No toggle here: the needs-attention default is a filter, so wget's
            // group is already open. The old toggle was a silent no-op under a
            // filter; now it would collapse the group this step needs open.
        } },
        // 13b: the group header's Actions button, by a real click, offers the same pivot.
        { wait: () => model.destinationPivotKind === "" && probe.headerIndex(1, "example.com") >= 0 ? "" : "wget's example.com header", run: () => {
            const row = probe.list.itemAtIndex(probe.headerIndex(1, "example.com"));
            const button = probe.find(row, it => it.objectName === "groupActionsButton");
            probe.expect(button && button.visible, "no Actions button on the domain header");
            tc.mouseClick(button, 2, 2);
        } },
        { wait: () => probe.menuOpen() ? "" : "menu open from the Actions button", run: () => {
            probe.expect(probe.actions.target && probe.actions.target.destKey === "example.com",
                         "Actions button captured: " + JSON.stringify(probe.actions.target));
            probe.pivotByKeyboard();
        } },
        { wait: () => probe.menuClosed() && model.destinationPivotKind === "domain" ? "" : "the pivot from the Actions button", run: () => {
            probe.expect(probe.appsAre(["wget", "chronyd"]), "apps: " + JSON.stringify(probe.apps()));
            probe.expect(model.setDestinationPivot("", ""), "clear");
        } },
        // 14: an app header has no destination to pivot on.
        { wait: () => model.destinationPivotKind === "" && probe.headerIndex(0, "/usr/bin/wget") >= 0 ? "" : "the app headers", run: () => {
            probe.openMenuAt(probe.headerIndex(0, "/usr/bin/wget"));
        } },
        { wait: () => probe.menuOpen() ? "" : "menu open", run: () => {
            const item = probe.menuItem("pivotDestinationAction");
            probe.expect(item && !item.visible, "an app header offered a destination pivot");
            tc.keyClick(Qt.Key_Escape);
        } },
        // 16: bad input changes nothing.
        { wait: () => probe.menuClosed() ? "" : "menu closed", run: () => {
            probe.expect(model.setDestinationPivot("bogus", "x") === false, "unknown kind accepted");
            probe.expect(model.setDestinationPivot("host", "") === false, "empty key accepted");
            probe.expect(model.destinationPivotKind === "", "a refused pivot changed the scope");
        } }
    ]

    Timer {
        interval: 100
        running: true
        repeat: true
        onTriggered: {
            let done = false;
            try {
                if (probe.step >= probe.steps.length) {
                    done = true;
                } else {
                    let waiting = probe.steps[probe.step].wait();
                    if (waiting === "") {
                        const signature = probe.treeSignature();
                        if (signature !== probe.lastSignature) waiting = "the page to hold still";
                        probe.lastSignature = signature;
                    }
                    if (waiting !== "") {
                        if (++probe.stalls < probe.maxStalls) return;
                        throw new Error("never ready for " + waiting);
                    }
                    probe.stalls = 0;
                    probe.steps[probe.step].run();
                    probe.step++;
                }
            } catch (e) {
                probe.failures.push("step " + probe.step + " threw: " + e);
                done = true;
            }
            if (done) {
                stop();
                try {
                    if (probe.failures.length > 0) throw new Error("pivot probe: " + probe.failures.join("; "));
                    console.warn("PIVOT_PROBE_DONE");
                } finally {
                    Qt.quit();
                }
            }
        }
    }
}
"#;

#[test]
fn a_destination_pivots_to_its_apps_by_keyboard_under_live_updates() {
    init_headless_qt_env();
    std::env::remove_var("SNITCHWATCH_DEMO");

    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let root_ok = Arc::new(AtomicBool::new(false));
    let guard = engine.as_mut().map(|engine| {
        let root_ok = root_ok.clone();
        engine.on_object_created(move |_engine, obj, _url| {
            // SAFETY: pointer only tested for null, never dereferenced.
            root_ok.store(!obj.is_null(), Ordering::SeqCst);
        })
    });

    let captured = capture_stderr(|| {
        if let Some(engine) = engine.as_mut() {
            engine.load_data(&QByteArray::from(QML), &QUrl::from(PROBE_URL));
        }
        if let Some(app) = app.as_mut() {
            app.exec();
        }
    });
    drop(guard);

    assert!(
        root_ok.load(Ordering::SeqCst),
        "probe root was null:\n{captured}"
    );
    let bad: Vec<&str> = captured
        .lines()
        .filter(|line| line.contains(PROBE_URL) || line.contains("TypeError"))
        .filter(|line| !line.contains(DONE_MARKER))
        .collect();
    assert!(bad.is_empty(), "pivot probe failed:\n{}", bad.join("\n"));
    assert!(
        captured.contains(DONE_MARKER),
        "probe never finished; stderr:\n{captured}"
    );
}
