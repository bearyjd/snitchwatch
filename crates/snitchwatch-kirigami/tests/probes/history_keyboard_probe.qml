import QtQuick
import QtQuick.Window
import QtQuick.Controls as Controls
import QtTest
import com.snitchwatch.shell

// Q01: the Connection History page by keyboard alone. One window; each step
// puts the page in a state, waits until it holds still (#237), then Tabs
// through it with real key events and asserts the exact ordered names.
Window {
    id: probe
    visible: true
    width: 1000
    height: 1400
    readonly property string doneMarker: "HISTORY_KEYBOARD_PROBE_DONE"
    // @a11y-guard
    // @list-keys

    Item { id: start; width: 1; height: 1; activeFocusOnTab: true }
    HistoryController { id: history }
    HistoryPage {
        id: page
        anchors { top: start.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }
        controller: history
    }

    readonly property var event0: { "action": "deny", "process_path": "/usr/bin/browser",
        "dst_host": "example.test", "ts_ms": 25 }
    readonly property var event1: { "action": "allow", "process_path": "/usr/bin/backup",
        "dst_ip": "10.0.0.7", "ts_ms": 20 }
    readonly property var event2: { "action": "pending-unanswered", "ts_ms": 10 }
    readonly property var base: ["Refresh"]
    readonly property var filters: ["Application on this page", "Destination on this page",
        "Verdict on this page", "Time on this page"]
    readonly property var rows: ["/usr/bin/browser, deny, example.test", "/usr/bin/backup, allow, 10.0.0.7",
        "Unknown application, pending-unanswered, Unknown destination"]
    readonly property var pager: ["Find older match", "Newer", "Older"]

    function status(enabled) {
        history.statusJson = JSON.stringify({ enabled: enabled, recording: enabled, retentionDays: 7,
            budgetMib: 64, databasePath: "/test/history.db", health: "ok" });
    }
    function records() {
        history.pageJson = JSON.stringify({ events: [probe.event0, probe.event1, probe.event2],
            coverage: [{ kind: "Recorded", start_ms: 1, end_ms: 30 }],
            gaps: [{ cause: "queue-overflow", start_ms: 2, end_ms: 9 }],
            window_lo_ms: 1, window_hi_ms: 30, standing: { stock_default_unobservable: "No", no_gui_prompts: "No" } });
        history.canOlder = true;
        history.canNewer = true;
    }
    function control(name) {
        return probe.find(probe.contentItem, it => it.Accessible && it.visible && it.width > 0
                          && String(it.Accessible.name) === name);
    }
    function shown(name) { return probe.control(name) ? "" : name; }
    function focusedName() { return probe.nameOf(probe.focused()); }
    // Tab around inside the open dialog (focus cannot leave a modal popup),
    // from the control `first`, back to it.
    function dialogStops(first) {
        const ctl = probe.control(first);
        probe.expect(ctl !== null, "no control '" + first + "' in the dialog");
        if (!ctl) return [];
        ctl.forceActiveFocus();
        const out = [probe.nameOf(ctl)];
        for (let i = 0; i < 12; ++i) {
            probe.key(Qt.Key_Tab);
            const f = probe.focused();
            if (!f || probe.nameOf(f) === out[0]) break;
            out.push(probe.nameOf(f));
        }
        return out;
    }
    // Whether the item with focus is inside a popup (a dialog), not behind it.
    function inPopup(item) {
        const overlay = page.Controls.Overlay.overlay;
        for (let it = item; it; it = it.parent) if (it.parent === overlay) return true;
        return false;
    }
    function same(what, got, want) {
        probe.expect(JSON.stringify(got) === JSON.stringify(want),
                     what + ": " + JSON.stringify(got) + ", expected " + JSON.stringify(want));
    }

    Component.onCompleted: {
        probe.step("activate", null, function () { probe.requestActivate(); });
        probe.step("old bridge: only Refresh", null, function () {
            probe.expect(!history.available && page.status === null, "starts without history");
            probe.sweep("unavailable");
            probe.checkItinerary("unavailable", start, probe.base);
            probe.expect(probe.control("Delete history…") === null, "Delete history… is offered without history");
        });
        probe.step("recording off", null, function () {
            history.available = true;
            probe.status(false);
        });
        probe.step("recording off: itinerary", function () { return probe.shown("Enable recording…"); }, function () {
            probe.sweep("recording off");
            probe.checkItinerary("recording off", start, ["Refresh", "Enable recording…", "Delete history…"]);
        });
        probe.step("with events", null, function () { probe.records(); });
        probe.step("events: itinerary", function () { return probe.shown(probe.rows[2]); }, function () {
            probe.sweep("events");
            probe.checkItinerary("events", start,
                probe.base.concat(["Enable recording…", "Delete history…"], probe.filters, probe.rows, probe.pager));
            probe.expect(probe.control("Disable recording (keep history)") === null, "Disable is offered while off");
        });
        probe.step("a held Space selects no event", null, function () {
            probe.expect(probe.tabTo(start, probe.rows[1], 16) === "", "no Tab to the second event");
            probe.stray(Qt.Key_Space);
            tc.keyPress(Qt.Key_Return);
            tc.keyRelease(Qt.Key_Return);
            probe.expect(page.selectedIndex === -1, "a held or Return key selected event " + page.selectedIndex);
        });
        probe.step("Space selects the focused event", null, function () {
            probe.key(Qt.Key_Space);
            probe.expect(page.selectedIndex === 1, "Space on the second event selected " + page.selectedIndex);
        });
        probe.step("with one event selected", function () { return page.selectedEvent ? "" : "the selection"; }, function () {
            probe.sweep("selected");
            probe.checkItinerary("selected", start,
                probe.base.concat(["Enable recording…", "Delete history…"], probe.filters, probe.rows, probe.pager));
        });
        probe.step("recording on", null, function () { probe.status(true); });
        probe.step("recording on: itinerary", function () { return probe.shown("Disable recording (keep history)"); }, function () {
            probe.sweep("recording on");
            probe.checkItinerary("recording on", start,
                probe.base.concat(["Disable recording (keep history)", "Delete history…"], probe.filters, probe.rows, probe.pager));
            probe.expect(probe.control("Enable recording…") === null, "Enable is offered while on");
            probe.status(false);
        });
        probe.step("open the consent dialog by keyboard", function () { return probe.shown("Enable recording…"); }, function () {
            probe.expect(probe.tabTo(start, "Enable recording…", 16) === "", "no Tab to Enable recording…");
            probe.key(Qt.Key_Space);
        });
        probe.step("consent dialog", function () { return probe.shown("Enable recording"); }, function () {
            // Entry by keyboard: focus moved into the dialog by itself, and
            // not onto the button that records.
            probe.expect(probe.inPopup(probe.focused()), "after opening the consent dialog focus is on " + probe.focusedName() + ", behind it");
            probe.expect(probe.focusedName() !== "Enable recording", "focus opened on the button that enables recording");
            probe.sweep("consent");
            probe.same("consent dialog", probe.dialogStops("Cancel"), ["Cancel", "Enable recording"]);
            probe.expect(probe.control("Connection history storage disclosure") !== null,
                         "the disclosure text is not named");
            probe.key(Qt.Key_Escape);
        });
        probe.step("Escape closes it; focus returns", function () { return probe.control("Enable recording") ? "the dialog to close" : ""; }, function () {
            probe.expect(probe.focusedName() === "Enable recording…", "focus after Escape is on " + probe.focusedName());
        });
        probe.step("Tab to Delete history… and press it", null, function () {
            probe.expect(probe.tabTo(start, "Delete history…", 16) === "", "no Tab to Delete history…");
            probe.key(Qt.Key_Space);
            // The bridge's preview reply, which opens the dialog.
            history.deleteJson = JSON.stringify({ count: 3, token: "t" });
        });
        probe.step("delete dialog", function () { return probe.shown("Delete history"); }, function () {
            probe.expect(probe.inPopup(probe.focused()), "after opening the delete dialog focus is on " + probe.focusedName() + ", behind it");
            probe.expect(probe.focusedName() !== "Delete history", "focus opened on the button that deletes");
            probe.sweep("delete");
            probe.same("delete dialog", probe.dialogStops("Cancel"), ["Cancel", "Delete history"]);
            probe.key(Qt.Key_Escape);
        });
        probe.step("Escape closes it; focus returns", function () { return probe.control("Delete history") ? "the dialog to close" : ""; }, function () {
            probe.expect(probe.focusedName() === "Delete history…", "focus after Escape is on " + probe.focusedName());
        });
        probe.step("names", null, function () {
            probe.sawNames(["Refresh", "Application on this page", "Destination on this page", "Verdict on this page",
                "Time on this page", probe.rows[0], "Find older match", "Cancel", "Enable recording", "Delete history"]);
            probe.noMissingNames();
        });
    }
}
