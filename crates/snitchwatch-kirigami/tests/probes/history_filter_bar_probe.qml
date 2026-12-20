import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

// H03-3c: see tests/history_filter_bar_qml.rs.
Kirigami.ApplicationWindow {
    id: root
    width: 900; height: 1100; visible: true

    HistoryController { id: ctl }
    ScreenshotRunner { id: demo; window: root; historyController: ctl }
    pageStack.initialPage: HistoryPage { id: page; controller: ctl }

    function find(item, name) {
        if (!item) return null;
        if (item.objectName === name) return item;
        for (const child of item.children) {
            const result = find(child, name);
            if (result) return result;
        }
        return null;
    }
    function findAll(item, name, out) {
        if (item.objectName === name) out.push(item);
        for (const child of item.children) findAll(child, name, out);
        return out;
    }
    function need(name) {
        const item = root.find(page, name);
        if (!item) throw new Error("no control '" + name + "'");
        return item;
    }
    function shown(name) { const item = root.find(page, name); return Boolean(item && item.visible); }
    function ok(cond, what) { if (!cond) throw new Error(what); }
    function texts(name) { return root.findAll(page, name, []).filter(i => i.visible).map(i => i.text); }

    readonly property var event0: ({ action: "deny", process_path: "/usr/bin/browser",
        dst_host: "example.test", ts_ms: 25 })
    readonly property var event1: ({ action: "allow", process_path: "/usr/bin/backup",
        dst_ip: "10.0.0.7", ts_ms: 20 })
    function chip(kind, value, problem, blocks) {
        return { kind: kind, value: value, problem: problem || null, blocks: Boolean(blocks) };
    }
    function search(state, text, chips, older, gaps) {
        ctl.searchJson = JSON.stringify({ state: state, text: text, chips: chips,
            canSearchOlder: Boolean(older), examined: 0, fromMs: null, toMs: null, gapsNote: gaps || null });
    }
    function formatLocal(ms) { return Qt.formatDateTime(new Date(ms), "yyyy-MM-dd HH:mm"); }

    property var calls: []
    property int olderCalls: 0

    Timer {
        interval: 400
        running: true
        onTriggered: {
            try {
                root.run();
                console.warn("FILTER_BAR_COMPLETE");
            } catch (error) {
                console.warn("FILTER_BAR_FAILED: " + error);
            } finally { Qt.quit(); }
        }
    }

    function run() {
        ctl.available = true;
        ctl.statusJson = JSON.stringify({ enabled: true, recording: true, retentionDays: 7,
            budgetMib: 64, databasePath: "/test/history.db", health: "ok" });
        ctl.pageJson = JSON.stringify({ events: [root.event0, root.event1], coverage: [],
            gaps: [], window_lo_ms: 1, window_hi_ms: 30 });

        // Fallback: a bridge without historyFilterV1 keeps today's page.
        root.ok(!ctl.filterAvailable, "the controller starts without the capability");
        for (const name of ["historyAppFilter", "historyDestinationFilter", "historyVerdictFilter", "historyTimeFilter"])
            root.ok(root.shown(name), name + " must stay on a bridge without historyFilterV1");
        root.ok(!root.shown("historySearchField") && !root.shown("historyRange"),
                "the server-side bar must not show without the capability");
        const note = root.need("historyFilterFallback");
        root.ok(note.visible && note.text.includes("newer bridge") && note.text.includes("page already loaded"),
                "the fallback must say why and what still works: " + note.text);
        root.need("historyAppFilter").text = "BACKUP";
        root.ok(page.matches(root.event1) && !page.matches(root.event0),
                "the fallback still filters the loaded page client-side");
        // (The text stays: a stale page-local filter must not hide rows once the bridge filters.)

        // Server mode: the capability appears.
        const bar = root.need("historySearchBar");
        bar.searchRequested.connect((text, range, from, to) => root.calls.push([text, range, from, to]));
        bar.olderRequested.connect(() => root.olderCalls++);
        ctl.filterAvailable = true;
        for (const name of ["historyAppFilter", "historyDestinationFilter", "historyVerdictFilter", "historyTimeFilter", "historyFilterFallback"])
            root.ok(!root.shown(name), name + " must be gone with historyFilterV1");
        root.ok(root.shown("historySearchField") && root.shown("historyRange"), "the bar and range must show");
        root.ok(page.matches(root.event0) && page.matches(root.event1) && page.matches({}),
                "the bridge filtered: the page must show every row it is given");
        root.ok(root.calls.length > 0 && root.calls[root.calls.length - 1][0] === ""
                && root.calls[root.calls.length - 1][1] === "all",
                "the bar must sync an empty search when the capability appears: " + JSON.stringify(root.calls));

        // The wording: "contains" and ASCII-only folding (OD2).
        const help = root.need("historySearchHelp").text;
        root.ok(help.includes("contains") && help.includes("case-insensitive for A-Z") && help.includes("notexample.org"),
                "the help must say contains, A-Z and that host: is not domain matching: " + help);

        // Typing goes to the controller as typed.
        const field = root.need("historySearchField");
        root.calls = [];
        field.text = "app:firefox host:example.org";
        const last = () => root.calls[root.calls.length - 1];
        root.ok(root.calls.length === 1 && last()[0] === "app:firefox host:example.org" && last()[1] === "all",
                "an edit must reach setSearch once: " + JSON.stringify(root.calls));
        root.ok(root.shown("historyClearFilter"), "Clear filter shows once there is text");

        // Chips, as the controller publishes them.
        root.search("idle", "", [root.chip("app", "firefox"), root.chip("host", "example.org"),
            root.chip("port", "443"), root.chip("verdict", "deny"),
            root.chip("country", "DE", "country: is not available in history.", false),
            root.chip("port", "abc", "abc is not a port number.", true),
            root.chip("text", "oops", "Not a filter term.", true)]);
        const chips = root.texts("historyChip");
        root.ok(JSON.stringify(chips.slice(0, 4)) === JSON.stringify(
                ["app contains firefox", "host contains example.org", "port: 443", "verdict: deny"]),
                "chips read as the filter does: " + JSON.stringify(chips));
        root.ok(chips.length === 7 && chips[4].includes("country") && chips[5].includes("abc") && chips[6].includes("oops"),
                "every typed term is a chip, problems included: " + JSON.stringify(chips));
        const problems = root.texts("historyChipProblem");
        root.ok(problems.length === 3 && problems[0].includes("not available in history")
                && problems[1].includes("not a port") && problems[2].includes("Not a filter term"),
                "each problem is shown inline with its reason: " + JSON.stringify(problems));
        root.ok(root.findAll(page, "historyChip", []).every(c => c.focusPolicy === Qt.NoFocus),
                "chips are read-only text, not controls");

        const rule = "W".repeat(256);
        root.search("idle", "", [root.chip("rule", rule)]);
        const longChip = root.need("historyChip");
        root.ok(longChip.width <= longChip.parent.width && longChip.implicitWidth > longChip.width
                && longChip.Accessible.name === "rule: " + rule,
                "a long chip fits the flow and keeps its complete accessible name");

        // Status line and zero-match continuation (OD4).
        root.ok(!root.shown("historySearchStatus") || root.need("historySearchStatus").text === "",
                "no status while nothing was said");
        root.search("shown", "Showing matches between 2026-12-19 09:00 and 2026-12-19 11:00 \u00b7 1200 checked", []);
        root.ok(root.need("historySearchStatus").text.includes("Showing matches between") && root.need("historySearchStatus").text.includes("1200 checked"),
                "the status line is the controller's text");
        root.ok(!root.shown("historySearchOlder"), "no Search older while matches are shown");
        ctl.pageJson = JSON.stringify({ events: [], coverage: [], gaps: [], window_lo_ms: 1, window_hi_ms: 30 });
        root.search("noMatches", "No matches between 2026-12-19 09:00 and 2026-12-19 11:00 (8192 events checked). Search older?", [], true);
        root.ok(root.need("historySearchStatus").text.includes("Search older?"), "zero-match text");
        root.ok(!root.shown("historyNoMatches"), "the page's own empty line must not repeat the status");
        const older = root.need("historySearchOlder");
        root.ok(older.visible && older.enabled, "Search older is offered after a zero-match page");
        older.clicked();
        root.ok(root.olderCalls === 1, "Search older asks the controller for the older page once");
        root.search("noMatches", "No matches between 2026-12-18 09:00 and 2026-12-19 11:00 (100 events checked).", [], false);
        root.ok(!root.shown("historySearchOlder"), "no Search older at the start of the range or history");
        root.search("blocked", "Fix the highlighted terms to search.", [root.chip("port", "abc", "abc is not a port number.", true)]);
        root.ok(root.need("historySearchStatus").text.includes("Fix the highlighted terms") && !root.shown("historySearchOlder"),
                "a blocked search says so and offers nothing");
        root.search("shown", "Showing matches between A and B \u00b7 5 checked", [], false,
                    "During this span, recording had gaps.");
        root.ok(root.need("historySearchGaps").text === "During this span, recording had gaps.",
                "the gap note is shown as the controller words it");
        root.search("busy", "Busy, try again", []);
        root.ok(root.need("historySearchStatus").text === "Busy, try again" && !root.shown("historySearchGaps"),
                "failure states are shown, and the gap note goes with the page");
        ctl.searchJson = "";
        root.ok(!root.shown("historySearchStatus") && root.texts("historyChip").length === 0, "nothing published, nothing shown");
        root.ok(root.shown("historyNoMatches"), "an empty page with no status keeps the page's own line");

        // Add filter row.
        root.ok(!root.shown("historyAddKind"), "the Add filter row starts closed");
        const toggle = root.need("historyAddToggle");
        toggle.clicked();
        root.ok(root.shown("historyAddKind") && root.shown("historyAddValue"), "Add filter opens the row");
        const kinds = Array.from(root.need("historyAddKind").model);
        root.ok(JSON.stringify(kinds) === JSON.stringify(["app", "host", "port", "verdict", "answered", "proto", "rule"]),
                "the kinds are the History terms, and country: is not one: " + JSON.stringify(kinds));
        field.text = "";
        const add = (kind, value) => {
            root.need("historyAddKind").currentIndex = kinds.indexOf(kind);
            root.need("historyAddValue").text = value;
            root.need("historyAddTerm").clicked();
        };
        add("app", "firefox");
        root.ok(field.text === "app:firefox" && root.need("historyAddValue").text === "" && !root.shown("historyAddError"),
                "a plain value is added as kind:value: " + field.text);
        add("host", "my host");
        root.ok(field.text === 'app:firefox host:"my host"', "a value with a space is quoted: " + field.text);
        add("port", "  443  ");
        root.ok(field.text === 'app:firefox host:"my host" port:443', "a value is trimmed: " + field.text);
        const before = field.text;
        add("rule", 'a"b');
        root.ok(field.text === before && root.need("historyAddError").visible
                && root.need("historyAddError").text.includes("quote"),
                "a value with a quote cannot be written in the grammar and is refused: " + field.text);
        add("proto", "   ");
        root.ok(field.text === before && root.need("historyAddError").text.includes("Enter a value"),
                "an empty value is refused");
        root.need("historyAddValue").text = "x";
        root.ok(!root.shown("historyAddError"), "editing the value clears the refusal");
        root.need("historyAddValue").text = "";
        field.text = "x".repeat(1020);
        add("app", "y".repeat(10));
        root.ok(field.text === "x".repeat(1020) && root.need("historyAddError").text.includes("too long"),
                "an addition that would not fit is refused, not cut: " + field.text.length);
        // Clear filter.
        root.calls = [];
        root.need("historyClearFilter").clicked();
        root.ok(field.text === "" && last()[0] === "" && !root.shown("historyClearFilter"),
                "Clear filter empties the search and tells the controller");
        toggle.clicked();
        root.ok(!root.shown("historyAddKind"), "the toggle closes the row");

        root.checkRange(field);
    }

    function checkRange(field) {
        const combo = root.need("historyRange");
        const last = () => root.calls[root.calls.length - 1];
        const values = Array.from(combo.model, c => c.value);
        root.ok(JSON.stringify(values) === JSON.stringify(["all", "hour", "day", "week", "custom"]),
                "the presets are all, hour, day, week and custom: " + JSON.stringify(values));
        root.ok(combo.currentValue === "all" && !root.shown("historyRangeFrom") && !root.shown("historyRangeTo"),
                "the default is all history, with no custom fields");
        for (const [index, name] of [[1, "hour"], [2, "day"], [3, "week"], [0, "all"]]) {
            root.calls = [];
            combo.currentIndex = index;
            combo.activated(index);
            root.ok(root.calls.length === 1 && last()[1] === name && last()[2] === 0 && last()[3] === 0,
                    "choosing " + name + " reaches the controller: " + JSON.stringify(root.calls));
        }
        // Custom: prefilled with a valid last hour, the end not included.
        root.calls = [];
        combo.currentIndex = 4;
        combo.activated(4);
        const from = root.need("historyRangeFrom");
        const to = root.need("historyRangeTo");
        root.ok(from.visible && to.visible && !root.shown("historyRangeProblem"), "custom shows both fields, valid");
        root.ok(from.Accessible.name.includes("included") && to.Accessible.name.includes("not included"),
                "the names say which end is included: " + from.Accessible.name + " / " + to.Accessible.name);
        root.ok(last()[1] === "custom" && last()[3] > last()[2] && last()[2] > 0,
                "the prefilled span is a real one: " + JSON.stringify(last()));
        const now = Date.now();
        const minute = 60000;
        const set = (f, t) => { from.text = f; to.text = t; };
        const problem = () => root.shown("historyRangeProblem") ? root.need("historyRangeProblem").text : "";
        const blocked = () => last()[1] === "custom" && last()[2] === 0 && last()[3] === 0;
        // Valid, exactly as typed (local time).
        set(root.formatLocal(now - 120 * minute), root.formatLocal(now - 60 * minute));
        const parse = text => { const m = /^(\d+)-(\d+)-(\d+) (\d+):(\d+)$/.exec(text);
            return new Date(+m[1], +m[2] - 1, +m[3], +m[4], +m[5]).getTime(); };
        root.ok(problem() === "" && last()[2] === parse(from.text) && last()[3] === parse(to.text),
                "a valid span is sent as typed: " + JSON.stringify(last()) + " " + problem());
        set("tomorrow", root.formatLocal(now));
        root.ok(blocked() && problem().includes("yyyy-MM-dd HH:mm"), "a bad start: " + problem() + JSON.stringify(last()));
        set(root.formatLocal(now - 60 * minute), "");
        root.ok(blocked() && problem().includes("yyyy-MM-dd HH:mm"), "a missing end: " + problem());
        set(root.formatLocal(now - 60 * minute), root.formatLocal(now - 120 * minute));
        root.ok(blocked() && problem().includes("before"), "an end before the start: " + problem());
        set(root.formatLocal(now - 60 * minute), root.formatLocal(now - 60 * minute));
        root.ok(blocked() && problem().includes("before"), "an empty span (the end is not included): " + problem());
        set("2026-02-31 10:00", root.formatLocal(now));
        root.ok(blocked() && problem().includes("yyyy-MM-dd HH:mm"), "a date that does not exist: " + problem());
        set(root.formatLocal(now), root.formatLocal(now + 3 * 86400000));
        root.ok(blocked() && problem().includes("day"), "an end days ahead would be silently moved: " + problem());
        set("1969-12-31 10:00", root.formatLocal(now));
        root.ok(blocked() && problem().includes("1970"), "a start before the epoch: " + problem());
        set(root.formatLocal(now - 120 * minute), root.formatLocal(now - 60 * minute));
        root.ok(problem() === "" && last()[2] > 0 && last()[3] > last()[2], "fixing it clears the problem and searches again");
        // The text and the range travel together.
        field.text = "rule:x";
        root.ok(last()[0] === "rule:x" && last()[1] === "custom" && last()[3] > last()[2], "text edit keeps the range");
        combo.currentIndex = 0;
        combo.activated(0);
        root.ok(last()[0] === "rule:x" && last()[1] === "all" && !root.shown("historyRangeFrom"),
                "leaving custom hides the fields and keeps the text");

        demo.seedHistory(false);
        const hour = JSON.parse(ctl.searchJson);
        root.ok(combo.currentValue === "hour" && hour.state === "noMatches" && hour.canSearchOlder
                && hour.toMs - hour.fromMs < 3600000 && hour.chips.length === 5 && hour.chips.every(c => !c.blocks),
                "the Last hour demo can continue within its sendable filter and selected range");
        demo.seedHistory(true);
        const custom = JSON.parse(ctl.searchJson);
        root.ok(combo.currentValue === "custom" && custom.state === "noMatches" && !custom.canSearchOlder
                && custom.fromMs === last()[2] && custom.toMs === last()[3]
                && custom.chips.length === 5 && custom.chips.every(c => !c.blocks),
                "the custom demo exhausts the selected range with a sendable filter");
    }
}
