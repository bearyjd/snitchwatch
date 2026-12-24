// Live flushes must leave the Connections list where the user has it, on the
// real ConnectionsPage and delegate.
import QtQuick
import QtQuick.Window
import QtTest
import com.snitchwatch.shell

Window {
    id: probe
    visible: true
    width: 1000
    height: 600
    property var failures: []
    property int step: 0
    property int resets: 0
    property var verdicts: []
    property var kept
    Component.onCompleted: MapBandState.collapsed = true

    QtObject {
        id: feedStub
        property bool ok: true
        function appBoundRulesFor() { return true; }
        function submitVerdict(rowId, choice) { probe.verdicts.push(choice + " " + rowId); return true; }
    }
    ConnectionsModel { id: model }
    ConnectionsPage { id: page; anchors.fill: parent; model: model; bridgeFeed: feedStub }
    property var leaving: []
    Connections {
        target: model
        function onModelReset() { probe.resets++; }
        // Roles 35 and 36: repeatCount and lastSeenMs.
        function onRowsAboutToBeRemoved(parent, first, last) {
            for (let row = first; row <= last; ++row) {
                const index = model.index(row, 0);
                if (model.data(index, 0) === "event-1")
                    probe.leaving = [model.data(index, 0) + " " + model.data(index, 35) + " " + model.data(index, 36)];
            }
        }
    }
    TestCase { id: tc; name: "inPlace"; when: false }

    readonly property var list: page.connectionList

    function row(id, program, host, action) {
        return { id: id, process: program, processPath: "/usr/bin/" + program, dstHost: host,
                 dstIp: "10.0.0.1", dstPort: 443, protocol: "tcp", direction: "outgoing",
                 action: action === undefined ? "allow" : action, bytesSent: 0, bytesReceived: 0,
                 startedAtMs: 1000 };
    }
    function buffer(action, key, value) {
        const message = { action: action };
        message[key] = value;
        model.bufferServerMessageJsonForTests(JSON.stringify(message));
    }
    function insert(rows) { probe.buffer("insertConnectionRows", "rows", rows); }
    function update(rows) { probe.buffer("updateConnectionRows", "rows", rows); }
    function remove(ids) { probe.buffer("removeConnectionRows", "ids", ids); }
    function move(ids) { probe.buffer("moveConnetionRows", "ids", ids); }
    // The live feed's flush, then the frame the view lays it out in.
    function flush() { model.flushResearchUpdates(); probe.list.forceLayout(); }
    function expect(ok, what) { if (!ok) probe.failures.push(what); }
    function open(program, hosts) {
        model.toggleProcessGroup("/usr/bin/" + program);
        model.toggleDomainGroup("/usr/bin/" + program, "example.com");
        for (const host of hosts) model.toggleHostGroup("/usr/bin/" + program, "example.com", host);
    }
    // The list index of entry `id`, or -1.
    function at_(id) {
        const count = model.rowCount(model.index(-1, 0));
        for (let i = 0; i < count; ++i) if (model.data(model.index(i, 0), 0) === id) return i;
        return -1;
    }
    function item(id) {
        probe.list.forceLayout();
        const at = probe.at_(id);
        return at < 0 ? null : probe.list.itemAtIndex(at);
    }
    // Scroll so that entry `id` starts 5 px above the top edge.
    function scrollTo(id) {
        const at = probe.at_(id);
        probe.expect(at >= 0, "no entry " + id);
        probe.list.positionViewAtIndex(at, ListView.Beginning);
        probe.list.forceLayout();
        probe.list.contentY += 5;
        probe.list.forceLayout();
    }
    function place() {
        probe.list.forceLayout();
        const top = probe.list.itemAt(5, probe.list.contentY + 1);
        return { y: probe.list.contentY, id: top ? top.rowId : "none",
                 offset: top ? top.y - probe.list.contentY : 0 };
    }
    function samePlace(before, what) {
        const now = probe.place();
        probe.expect(now.id === before.id && Math.abs(now.offset - before.offset) < 1,
                     what + ": top " + before.id + "@" + before.offset + " became " + now.id + "@" + now.offset);
    }

    readonly property var steps: [
        function () {
            probe.requestActivate();
            const rows = [];
            for (let i = 0; i < 20; ++i) rows.push(probe.row("a" + i, "aaa", "a.example.com"));
            for (let i = 0; i < 20; ++i) rows.push(probe.row("b" + i, "bbb", i < 10 ? "b.example.com" : "c.example.com"));
            rows.push(probe.row("p", "bbb", "c.example.com", null));
            for (let i = 0; i < 20; ++i) rows.push(probe.row("z" + i, "zzz", "z.example.com"));
            model.applyServerMessageJson(JSON.stringify({ action: "insertConnectionRows", rows: rows }));
            model.flushResearchUpdates();
            probe.open("aaa", ["a.example.com"]);
            probe.open("bbb", ["b.example.com", "c.example.com"]);
            probe.open("zzz", ["z.example.com"]);
        },
        function () {
            probe.scrollTo("b3");
            const before = probe.place();
            probe.kept = probe.item("b4");
            probe.resets = 0;
            probe.insert([probe.row("a20", "aaa", "a.example.com")]);
            probe.flush();
            probe.expect(probe.resets === 0, "a row above reset the model");
            probe.expect(Math.abs(probe.list.contentY - before.y) < 1,
                         "a row above moved contentY " + before.y + " -> " + probe.list.contentY);
            probe.samePlace(before, "a row above");
            probe.expect(probe.item("b4") === probe.kept, "a row above re-created a visible delegate");
        },
        function () {
            // The new row lands exactly at the index of the top entry.
            probe.scrollTo("host:/usr/bin/bbb|example.com|c.example.com");
            const before = probe.place();
            probe.insert([probe.row("b20", "bbb", "b.example.com")]);
            probe.flush();
            probe.samePlace(before, "an insert at the top index");
        },
        function () {
            // New activity moves a lower group to the top of the list.
            probe.scrollTo("b3");
            const before = probe.place();
            probe.move(["z0"]);
            probe.flush();
            probe.expect(probe.at_("process:/usr/bin/zzz") === 0, "zzz did not move to the top");
            probe.samePlace(before, "a group moving to the top");
        },
        function () {
            // ... and the group the user is reading.
            const before = probe.place();
            probe.move(["b3"]);
            probe.flush();
            probe.expect(probe.at_("process:/usr/bin/bbb") === 0, "bbb did not move to the top");
            probe.samePlace(before, "the read group moving to the top");
        },
        function () {
            probe.scrollTo("p");
            probe.list.contentY -= 40;
            probe.list.forceLayout();
            probe.kept = probe.item("p");
            const before = probe.place();
            probe.expect(probe.kept && probe.kept.pending, "p is not drawn pending");
            probe.update([probe.row("p", "bbb", "c.example.com", "deny")]);
            probe.flush();
            const now = probe.item("p");
            probe.expect(now === probe.kept, "the denied row's delegate was re-created");
            probe.expect(now && !now.pending && now.verdict === "denied", "the denied row did not repaint");
            probe.expect(now && !now.denyButton.visible, "the denied row still offers Deny");
            probe.samePlace(before, "a verdict");
        },
        function () {
            // Selection: kept with its row, also off screen.
            probe.scrollTo("b5");
            probe.list.currentIndex = probe.at_("b6");
            probe.list.positionViewAtEnd();
            probe.list.forceLayout();
            const before = probe.place();
            probe.insert([probe.row("a21", "aaa", "a.example.com")]);
            probe.flush();
            probe.expect(probe.list.currentIndex === probe.at_("b6"), "selection left its row");
            probe.expect(Math.abs(probe.list.contentY - before.y) < 1, "an off-screen selection moved the view");
        },
        function () {
            // A removed row takes its selection with it: no neighbour inherits it.
            probe.scrollTo("b5");
            probe.list.currentIndex = probe.at_("b6");
            const before = probe.place();
            probe.remove(["b6"]);
            probe.flush();
            probe.expect(probe.list.currentIndex === -1, "a neighbour became current: " + probe.list.currentIndex);
            probe.samePlace(before, "removing the selected row");
        },
        function () {
            // At the very top, new activity shows.
            probe.list.positionViewAtBeginning();
            probe.list.forceLayout();
            probe.move(["a0"]);
            probe.flush();
            const top = probe.place();
            probe.expect(top.id === "process:/usr/bin/aaa" && Math.abs(top.offset) < 1,
                         "at the top the moved group is not shown: " + top.id + "@" + top.offset);
        },
        function () {
            // A button sends its own row's id after rows have shifted.
            probe.insert([probe.row("q", "bbb", "b.example.com", null)]);
            probe.flush();
            probe.scrollTo("b9");
            probe.insert([probe.row("a22", "aaa", "a.example.com")]);
            probe.flush();
        },
        function () {
            const q = probe.item("q");
            probe.expect(q !== null, "q is not drawn");
            if (!q) return;
            // Keyboard focus stays on its button.
            q.denyButton.forceActiveFocus(Qt.TabFocusReason);
            probe.expect(q.denyButton.activeFocus, "q's Deny did not take focus");
            probe.insert([probe.row("a23", "aaa", "a.example.com")]);
            probe.flush();
            probe.expect(probe.item("q") === q && q.denyButton.activeFocus, "a row above dropped the focus");
            probe.verdicts = [];
            tc.mouseClick(q.denyButton);
            probe.expect(probe.verdicts.join() === "deny q", "Deny on q sent: " + probe.verdicts.join());
        },
        function () {
            // A press held while its row is replaced must not answer another.
            probe.insert([probe.row("held", "bbb", "b.example.com", null)]);
            probe.flush();
            probe.scrollTo("b9");
            const old = probe.item("held");
            probe.expect(old !== null, "held is not drawn");
            if (!old) return;
            probe.verdicts = [];
            const at = old.denyButton.mapToItem(probe.contentItem, old.denyButton.width / 2, old.denyButton.height / 2);
            tc.mousePress(probe.contentItem, at.x, at.y);
            probe.expect(old.denyButton.down, "the press did not reach the button");
            probe.remove(["held"]);
            probe.insert([probe.row("other", "bbb", "b.example.com", null)]);
            probe.flush();
            tc.mouseRelease(probe.contentItem, at.x, at.y);
            probe.expect(probe.verdicts.length === 0, "a held press answered: " + probe.verdicts.join());
            probe.remove(["other"]);
            probe.flush();
        },
        function () {
            // One pending row is answered and another arrives in the same
            // flush: the header's buttons work again.
            probe.insert([probe.row("first", "zzz", "z.example.com", null)]);
            probe.flush();
            probe.scrollTo("process:/usr/bin/zzz");
        },
        function () {
            const header = probe.item("process:/usr/bin/zzz");
            probe.expect(header && header.denyAllButton.visible, "no Deny all on zzz");
            if (!header) return;
            probe.verdicts = [];
            tc.mouseClick(header.denyAllButton);
            probe.expect(probe.verdicts.join() === "deny first", "Deny all sent: " + probe.verdicts.join());
            probe.expect(!header.denyAllButton.enabled, "Deny all stayed enabled after the click");
            probe.update([probe.row("first", "zzz", "z.example.com", "deny")]);
            probe.insert([probe.row("second", "zzz", "z.example.com", null)]);
            probe.flush();
            const now = probe.item("process:/usr/bin/zzz");
            probe.expect(now && now.denyAllButton.enabled, "Deny all stayed disabled for a new request");
        },
        function () {
            // A withdrawn pending row keeps the panel's notice; the list's
            // neighbour must not replace it.
            probe.scrollTo("process:/usr/bin/zzz");
            probe.list.currentIndex = probe.at_("second");
            probe.list.forceLayout();
            probe.expect(probe.list.currentItem !== null && probe.list.currentItem.rowId === "second",
                         "second is not current");
            if (!probe.list.currentItem) return;
            page.openInspector(probe.list.currentItem);
            probe.remove(["second"]);
            probe.flush();
        },
        function () {
            probe.expect(page.inspecting && page.inspectId === "second" && page.inspectNoLongerPending,
                         "the withdrawn notice was replaced: " + page.inspecting + " " + page.inspectId);
        },
        function () {
            // Rows leaving below must not leave a gap under the last one.
            probe.list.positionViewAtEnd();
            probe.list.forceLayout();
            probe.remove(["z15", "z16", "z17", "z18", "z19"]);
            probe.flush();
        },
        // Time for the view to settle.
        function () {}, function () {}, function () {}, function () {}, function () {}, function () {},
        function () {}, function () {}, function () {}, function () {}, function () {}, function () {},
        function () {
            const last = probe.list.itemAtIndex(model.rowCount(model.index(-1, 0)) - 1);
            probe.expect(last && last.y + last.height >= probe.list.contentY + probe.list.height - 1,
                         "blank space under the last row: "
                         + (last ? probe.list.contentY + probe.list.height - last.y - last.height : "no item"));
        },
        function () {
            // One request withdrawn as another arrives: no count changes.
            probe.insert([probe.row("w1", "zzz", "z.example.com", null)]);
            probe.flush();
            probe.scrollTo("process:/usr/bin/zzz");
        },
        function () {
            const header = probe.item("process:/usr/bin/zzz");
            probe.verdicts = [];
            tc.mouseClick(header.denyAllButton);
            probe.expect(probe.verdicts.join() === "deny w1" && !header.denyAllButton.enabled,
                         "Deny all on w1: " + probe.verdicts.join());
            probe.remove(["w1"]);
            probe.insert([probe.row("w2", "zzz", "z.example.com", null)]);
            probe.flush();
            const now = probe.item("process:/usr/bin/zzz");
            probe.expect(now && now.denyAllButton.enabled, "Deny all stayed disabled after a swap");
        },
        function () {
            // A pending row learns its program's path: what Deny does changes.
            const unknown = probe.row("np", "bbb", "b.example.com", null);
            unknown.process = "/usr/bin/bbb";
            unknown.processPath = null;
            probe.insert([unknown]);
            probe.flush();
            probe.scrollTo("np");
            const item = probe.item("np");
            probe.expect(item !== null, "np is not drawn");
            if (!item) return;
            const before = item.denyText;
            probe.update([Object.assign(unknown, { processPath: "/usr/bin/bbb" })]);
            probe.flush();
            probe.expect(probe.item("np") === item && item.denyText !== before,
                         "Deny's text did not follow the row: " + item.denyText);
        },
        function () {
            // Too scattered for ranged signals (hundreds of ranges at once).
            // The withdrawn notice would answer the next selection.
            page.dismissInspector();
            const rows = [];
            for (let i = 0; i < 1200; ++i) rows.push(probe.row("big" + i, "big", "big.example.com"));
            model.applyServerMessageJson(JSON.stringify({ action: "insertConnectionRows", rows: rows }));
            probe.open("big", ["big.example.com"]);
        },
        function () {
            probe.scrollTo("big600");
            probe.list.currentIndex = probe.at_("big602");
            probe.list.forceLayout();
            page.openInspector(probe.item("big602"));
            const before = probe.place();
            const gone = [];
            for (let i = 1; i < 1200; i += 2) gone.push("big" + i);
            probe.remove(gone);
            probe.flush();
            probe.expect(page.inspecting && page.inspectId === "big602",
                         "a scattered removal closed the inspector: " + page.inspecting);
            probe.expect(probe.list.currentIndex === probe.at_("big602"),
                         "a scattered removal lost the selection: " + probe.list.currentIndex);
            probe.samePlace(before, "a scattered removal");
        },
        function () {
            // ... and at the very top, with the selection off screen.
            probe.list.positionViewAtBeginning();
            probe.list.forceLayout();
            const gone = [];
            for (let i = 2; i < 1200; i += 4) gone.push("big" + i);
            probe.list.currentIndex = probe.at_("big800");
            probe.list.positionViewAtBeginning();
            probe.list.forceLayout();
            probe.remove(gone);
            probe.flush();
            probe.expect(probe.list.currentIndex === probe.at_("big800"),
                         "at the top the selection was lost: " + probe.list.currentIndex);
            probe.expect(probe.list.atYBeginning, "a scattered removal left the top");
        },
        function () {
            // A header's rule button depends on rows below it, also when its
            // counts stay the same.
            const id = "domain:/usr/bin/bbb|example.com";
            probe.scrollTo(id);
            const header = probe.item(id);
            const before = header.levelRuleState + "/" + header.levelRuleReason;
            probe.update([probe.row("b0", "bbb", "x".repeat(64) + ".example.com")]);
            probe.flush();
            const now = probe.item(id);
            probe.expect(now === header && now.levelRuleState + "/" + now.levelRuleReason !== before,
                         "the rule button did not follow the hosts: " + before);
        },
        function () {
            // A selected header's map highlight follows its rows.
            probe.list.positionViewAtBeginning();
            model.applyServerMessageJson(JSON.stringify({ action: "insertConnectionRows",
                rows: [probe.row("m1", "map", "m.example.com")] }));
            model.flushResearchUpdates();
            probe.list.forceLayout();
            probe.list.currentIndex = probe.at_("process:/usr/bin/map");
            probe.expect(page.mapBand.mapView.highlightedRows.length === 1,
                         "one row highlighted: " + page.mapBand.mapView.highlightedRows);
            probe.insert([Object.assign(probe.row("m2", "map", "m2.example.com"), { dstIp: "10.0.0.2" })]);
            probe.flush();
            probe.expect(page.mapBand.mapView.highlightedRows.length === 2,
                         "the highlight kept the old rows: " + page.mapBand.mapView.highlightedRows);
        },
        function () {
            // Header ids stay distinct whatever their keys contain.
            const piped = probe.row("q1", "a", "b|example.com");
            const other = probe.row("q2", "a|b", "x.example.com");
            probe.insert([piped, other]);
            probe.flush();
            model.toggleProcessGroup("/usr/bin/a");
            model.toggleProcessGroup("/usr/bin/a|b");
            probe.list.forceLayout();
            const count = model.rowCount(model.index(-1, 0));
            for (let i = 0; i < count; ++i) {
                const id = model.data(model.index(i, 0), 0);
                probe.expect(model.entryIndex(id) === i, "entry " + i + " id " + id + " finds " + model.entryIndex(id));
            }
        },
        function () {
            // A removed representative keeps its repeat facts while it leaves.
            const rows = [1, 2, 3].map(n => Object.assign(probe.row("event-" + n, "rep", "r.example.com"),
                                                          { startedAtMs: 1000 + n }));
            probe.insert(rows);
            probe.flush();
            probe.open("rep", ["r.example.com"]);
            probe.list.forceLayout();
            probe.expect(probe.at_("event-1") >= 0 && probe.at_("event-2") < 0, "the repeats were not collapsed");
            probe.leaving = [];
            probe.remove(["event-1"]);
            probe.flush();
            probe.expect(probe.leaving.join() === "event-1 3 1003", "while leaving: " + probe.leaving.join()
                         + " at " + probe.at_("event-1") + " " + probe.at_("event-2"));
        },
        function () {
            // A filter change too scattered for ranges keeps the place too.
            const rows = [];
            for (let i = 0; i < 1200; ++i)
                rows.push(Object.assign(probe.row("f" + i, "flt", "f.example.com"),
                                        { dstIp: i % 2 ? "10.9.9.9" : "10.8.8.8", dstPort: 1000 + i }));
            model.applyServerMessageJson(JSON.stringify({ action: "insertConnectionRows", rows: rows }));
            model.flushResearchUpdates();
            probe.open("flt", ["f.example.com"]);
        },
        function () {
            probe.scrollTo("f600");
            const before = probe.place();
            probe.resets = 0;
            model.setFilterQuery("10.8.8.8");
            probe.list.forceLayout();
            probe.expect(probe.resets === 1, "the scattered filter did not reset: " + probe.resets);
            probe.samePlace(before, "a scattered filter change");
            model.setFilterQuery("");
            probe.list.forceLayout();
            probe.samePlace(before, "clearing it");
        }
    ]

    // What the view draws now: a step waits until this holds still.
    function drawn() {
        const items = probe.list.contentItem.children;
        let out = probe.list.count + " " + probe.list.contentY + " " + probe.list.contentHeight;
        for (let i = 0; i < items.length; ++i)
            if (items[i].visible) out += " " + items[i].rowId + "@" + items[i].y + "x" + items[i].height;
        return out;
    }
    property string lastDrawn: "-"
    property int ticks: 0

    Timer {
        interval: 10
        running: true
        repeat: true
        onTriggered: {
            const now = probe.drawn();
            const still = probe.active && now === probe.lastDrawn;
            probe.lastDrawn = now;
            if (!still && ++probe.ticks < 6000) {
                if (!probe.active) probe.requestActivate();
                return;
            }
            if (!still) probe.failures.push("the view never settled before step " + probe.step);
            probe.ticks = 0;
            probe.lastDrawn = "-";
            try {
                if (still) probe.steps[probe.step]();
            } catch (e) {
                probe.failures.push("step " + probe.step + " threw: " + e);
            }
            if (still && ++probe.step < probe.steps.length) return;
            stop();
            for (const what of probe.failures) console.warn("IN_PLACE_FAILURE " + what);
            console.warn("IN_PLACE_DONE");
            Qt.quit();
        }
    }
}
