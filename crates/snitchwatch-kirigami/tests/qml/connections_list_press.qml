// A press on a row's or header's answers answers only what was drawn when it
// began, and a delegate shown again never keeps the focus on another answer:
// on the real ConnectionsPage and ConnectionsModel.
import QtQuick
import QtQuick.Window
import QtTest
import com.snitchwatch.shell

Window {
    id: probe
    visible: true
    width: 1400
    height: 1000

    property var sent: []
    property var notices: []
    property bool laterFails: false
    property var failures: []
    property var steps: []
    property int step: 0
    property int ticks: 0
    property bool stepping: false
    property var held
    property string shownId: ""
    property int programs: 0
    readonly property var list: page.connectionList
    Component.onCompleted: MapBandState.collapsed = true

    QtObject {
        id: feedStub
        property bool ok: true
        function appBoundRulesFor() { return true; }
        function submitVerdict(rowId, choice, scope, duration) {
            probe.sent = probe.sent.concat([choice + " " + rowId + " " + duration]);
            return true;
        }
        function decideLaterFor() { return true; }
        function decideLater(rowId) {
            probe.sent = probe.sent.concat(["later " + rowId]);
            return !probe.laterFails;
        }
    }
    ConnectionsModel { id: model }
    ConnectionsPage {
        id: page; anchors.fill: parent; model: model; bridgeFeed: feedStub
        function showPassiveNotice(text) { probe.notices = probe.notices.concat([text]); }
    }
    TestCase { id: tc; name: "press"; when: false }

    function row(id, action) {
        return { id: id, process: "app", processPath: "/usr/bin/app", dstHost: id + ".example.com",
                 dstIp: "10.0.0.1", dstPort: 443, protocol: "tcp", direction: "outgoing",
                 action: action || null, bytesSent: 0, bytesReceived: 0, startedAtMs: 1000 };
    }
    function message(action, extra) { return JSON.stringify(Object.assign({ action: action }, extra)); }
    function apply(action, extra) { model.applyServerMessageJson(probe.message(action, extra)); }
    function buffer(action, extra) { model.bufferServerMessageJsonForTests(probe.message(action, extra)); }
    function flush() { model.flushResearchUpdates(); probe.list.forceLayout(); }
    function expect(ok, what) { if (!ok) probe.failures.push(what); }
    function expectSent(ids, what) {
        probe.expect(JSON.stringify(probe.sent) === JSON.stringify(ids),
                     what + ": sent " + JSON.stringify(probe.sent) + ", expected " + JSON.stringify(ids));
    }
    function find(item, matches) {
        if (matches(item)) return item;
        for (const child of item.children) {
            const hit = probe.find(child, matches);
            if (hit) return hit;
        }
        return null;
    }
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
    function button(id, text) {
        const owner = probe.item(id);
        return owner && probe.find(owner, it => it.clicked !== undefined && it.visible
                                   && String(it.text).indexOf(text) === 0);
    }
    function header() { return probe.item("process:/usr/bin/app"); }
    function mouse(target, what) { tc[what](target, target.width / 2, target.height / 2); }
    function add(run, ready) { probe.steps.push({ run: run, ready: ready }); }

    // Row `id` again, for another destination.
    function elsewhere(id) {
        return Object.assign(probe.row(id), { dstHost: "elsewhere.example.org", dstIp: "10.9.9.9" });
    }

    // A group header over two pending connections.
    function group() {
        probe.add(() => {
            model.setGroupedMode(true);
            probe.flush();
            probe.apply("clearConnectionRows", {});
            probe.apply("insertConnectionRows", { rows: [probe.row("a1"), probe.row("a2")] });
            probe.flush();
        });
        probe.add(() => { probe.sent = []; probe.notices = []; },
                  () => { const h = probe.header(); return h && h.groupPending === 2 && h.denyAllButton.enabled; });
    }

    // Press "Deny all" / "Allow all", `change` what is under it, release.
    function heldHeader(what, choice, change, expected, keyboard) {
        probe.group();
        probe.add(() => {
            probe.held = probe.button("process:/usr/bin/app", choice);
            if (keyboard) { probe.held.forceActiveFocus(Qt.TabFocusReason); tc.keyPress(Qt.Key_Space); }
            else probe.mouse(probe.held, "mousePress");
        });
        probe.add(change);
        probe.add(() => {
            if (keyboard) tc.keyRelease(Qt.Key_Space);
            else probe.mouse(probe.held, "mouseRelease");
            probe.expectSent(expected, what);
            probe.expect(expected.length > 0 || probe.notices.length === 1,
                         what + ": notices " + JSON.stringify(probe.notices));
        });
    }

    function headerCases() {
        const both = ["deny a1 until_restart", "deny a2 until_restart"];
        const arrive = () => probe.apply("insertConnectionRows", { rows: [probe.row("a3")] });
        probe.heldHeader("nothing changes", "Deny all", () => {}, both);
        probe.heldHeader("nothing changes, Space", "Deny all", () => {}, both, true);
        probe.heldHeader("a row arrives under Deny all", "Deny all", () => { arrive(); probe.flush(); }, []);
        probe.heldHeader("a buffered row under Deny all", "Deny all",
                         () => probe.buffer("insertConnectionRows", { rows: [probe.row("a3")] }), []);
        probe.heldHeader("one row swapped for another", "Deny all", () => {
            probe.buffer("removeConnectionRows", { ids: ["a1"] });
            probe.buffer("insertConnectionRows", { rows: [probe.row("a3")] });
            probe.flush();
        }, []);
        probe.heldHeader("a buffered row under a held Space", "Deny all",
                         () => probe.buffer("insertConnectionRows", { rows: [probe.row("a3")] }), [], true);
        probe.heldHeader("the Allow duration changes", "Allow all",
                         () => Durations.defaultToken = "this_time", []);
        probe.add(() => Durations.defaultToken = "forever");
        probe.heldHeader("a row's host changes under Deny all", "Deny all", () => {
            probe.apply("updateConnectionRows", { rows: [probe.elsewhere("a1")] });
            probe.flush();
        }, []);

        // A row buffered before the press was never drawn.
        probe.group();
        probe.add(() => {
            probe.buffer("insertConnectionRows", { rows: [probe.row("a3")] });
            probe.mouse(probe.button("process:/usr/bin/app", "Deny all"), "mouseClick");
            probe.expectSent([], "a row buffered before the click");
        });
        probe.add(() => {
            probe.mouse(probe.button("process:/usr/bin/app", "Deny all"), "mouseClick");
            probe.expectSent(both.concat(["deny a3 until_restart"]), "the second click, over three drawn rows");
        }, () => { const h = probe.header(); return h && h.groupPending === 3 && h.denyAllButton.enabled; });
    }

    function menuItem(name) {
        const menu = page.connectionActions.menu;
        for (let i = 0; i < menu.count; ++i)
            if (menu.itemAt(i) && menu.itemAt(i).objectName === name) return menu.itemAt(i);
        return null;
    }

    // The header's Actions menu, "Deny …": pressed, changed, released.
    function heldMenu(what, before, change, expected) {
        probe.group();
        probe.add(() => probe.mouse(probe.button("process:/usr/bin/app", "Actions"), "mouseClick"));
        probe.add(() => {
            before();
            probe.held = probe.menuItem("denyPendingAction");
            probe.mouse(probe.held, "mousePress");
        }, () => page.connectionActions.menu.opened && probe.menuItem("denyPendingAction").height > 0);
        probe.add(change);
        probe.add(() => {
            probe.mouse(probe.held, "mouseRelease");
            probe.expectSent(expected, what);
            page.connectionActions.close();
        });
        probe.add(() => {}, () => !page.connectionActions.menu.visible);
    }

    function menuCases() {
        const both = ["deny a1 until_restart", "deny a2 until_restart"];
        const nothing = () => {};
        const buffered = () => probe.buffer("insertConnectionRows", { rows: [probe.row("a3")] });
        probe.heldMenu("menu, nothing changes", nothing, nothing, both);
        probe.heldMenu("menu, a row buffered before the press", buffered, nothing, []);
        probe.heldMenu("menu, a row arrives while pressed", nothing, () => { buffered(); probe.flush(); }, []);
    }

    // Open the header's Actions menu over a1 and a2.
    function openMenu(name) {
        probe.group();
        probe.add(() => probe.mouse(probe.button("process:/usr/bin/app", "Actions"), "mouseClick"));
        probe.add(() => {}, () => page.connectionActions.menu.opened && probe.menuItem(name).height > 0);
    }
    function closeMenu() {
        probe.add(() => { page.connectionActions.close(); page.levelRules.confirmDialog.close(); });
        probe.add(() => {}, () => !page.connectionActions.menu.visible && !page.levelRules.confirmDialog.visible);
    }

    // The menu is open; `change` what is pending, then pick the item.
    function openedMenu(what, choice, change, expected) {
        const name = choice + "PendingAction";
        probe.openMenu(name);
        probe.add(change);
        probe.add(() => {
            probe.mouse(probe.menuItem(name), "mouseClick");
            probe.expectSent(expected, what);
            probe.expect(expected.length > 0 || probe.notices.length === 1,
                         what + ": notices " + JSON.stringify(probe.notices));
        });
        probe.closeMenu();
    }

    // Space is already down when the focus arrives on the item.
    function repeatOnMenuItem(name) {
        probe.openMenu(name);
        probe.add(() => {
            const item = probe.menuItem(name);
            item.forceActiveFocus(Qt.TabFocusReason);
            probe.expect(item.activeFocus, name + " has no focus");
            tc.keyPress(Qt.Key_Space, Qt.GroupSwitchModifier);
            tc.keyRelease(Qt.Key_Space, Qt.GroupSwitchModifier);
            tc.keyRelease(Qt.Key_Space);
            probe.expectSent([], name + " under a held Space");
            // A triggered item closes its menu.
            probe.expect(page.connectionActions.menu.opened, name + " was triggered by a held Space");
        });
        probe.closeMenu();
    }

    // Domain (level 1) and host (level 2) headers: nothing changes, both send.
    function headerAt(level) {
        probe.list.forceLayout();
        for (let i = 0; i < probe.list.count; ++i) {
            const it = probe.list.itemAtIndex(i);
            if (it && it.isGroupHeader && it.groupLevel === level) return it;
        }
        return null;
    }
    function levelMenu(level, choice, expected) {
        const name = choice + "PendingAction";
        const what = "menu on a level " + level + " header, nothing changes, " + choice;
        let token = "";
        probe.group();
        probe.add(() => { if (!probe.headerAt(1)) model.toggleProcessGroup("/usr/bin/app"); });
        if (level === 2) probe.add(() => {
            if (!probe.headerAt(2)) model.toggleDomainGroup("/usr/bin/app", "example.com");
        }, () => !!probe.headerAt(1));
        probe.add(() => {
            token = Durations.defaultToken;
            Durations.defaultToken = "this_time";
            probe.mouse(probe.find(probe.headerAt(level), it => it.clicked !== undefined && it.visible
                                   && String(it.text).indexOf("Actions") === 0), "mouseClick");
        }, () => !!probe.headerAt(level));
        probe.add(() => {}, () => page.connectionActions.menu.opened && probe.menuItem(name).height > 0);
        probe.add(() => {
            probe.mouse(probe.menuItem(name), "mouseClick");
            probe.expectSent(expected, what);
            Durations.defaultToken = token;
        });
        probe.closeMenu();
    }

    function openedMenuCases() {
        probe.levelMenu(1, "allow", ["allow a1 this_time", "allow a2 this_time"]);
        probe.levelMenu(2, "allow", ["allow a1 this_time"]);
        const denied = ["deny a1 until_restart", "deny a2 until_restart"];
        const swap = () => {
            probe.buffer("removeConnectionRows", { ids: ["a1", "a2"] });
            probe.buffer("insertConnectionRows", { rows: [probe.row("b1")] });
            probe.flush();
        };
        probe.openedMenu("menu left open, nothing changes", "deny", () => {}, denied);
        let token = "";
        probe.add(() => { token = Durations.defaultToken; Durations.defaultToken = "this_time"; });
        probe.openedMenu("menu left open, nothing changes, Allow", "allow", () => {},
                         ["allow a1 this_time", "allow a2 this_time"]);
        probe.add(() => Durations.defaultToken = token);
        probe.openedMenu("menu left open, other requests took their place", "allow", swap, []);
        probe.openedMenu("menu left open, other requests took their place, Deny", "deny", swap, []);
        probe.openedMenu("menu left open, a buffered row", "allow",
                         () => probe.buffer("insertConnectionRows", { rows: [probe.row("a3")] }), []);
        probe.openedMenu("menu left open, a row's host changed", "deny", () => {
            probe.apply("updateConnectionRows", { rows: [probe.elsewhere("a1")] });
            probe.flush();
        }, []);
        for (const name of ["allowPendingAction", "denyPendingAction", "allowGroupRuleAction", "denyGroupRuleAction"])
            probe.repeatOnMenuItem(name);
    }

    // Menu items that are hidden but could still be picked with the keyboard.
    function hiddenButEnabled() {
        const menu = page.connectionActions.menu;
        const bad = [];
        for (let i = 0; i < menu.count; ++i) {
            const it = menu.itemAt(i);
            if (it && it.triggered !== undefined && !it.visible && it.enabled) bad.push(it.objectName || it.text);
        }
        return bad;
    }
    function expectHiddenDisabled(what) {
        const bad = probe.hiddenButEnabled();
        probe.expect(bad.length === 0, what + ": hidden but enabled " + bad.join(", "));
    }

    // The header's rule button: the same menu with only its rule items.
    function openRuleMenu() {
        probe.group();
        probe.add(() => probe.mouse(probe.header().ruleButton.button, "mouseClick"));
        probe.add(() => {}, () => page.connectionActions.menu.opened);
    }

    // The rule items the walk picked: it must not pass because nothing could
    // be. (These rows carry no session, so a pick makes no rule.)
    property var reached: ({})
    property string walkKey: ""
    property bool watching: false
    function watchRuleItems() {
        if (probe.watching) return;
        probe.watching = true;
        for (const name of ["allowGroupRuleAction", "denyGroupRuleAction"])
            probe.menuItem(name).triggered.connect(() => probe.reached[name.split("G")[0] + probe.walkKey] = true);
    }

    function ruleMenuCases() {
        for (const key of [[Qt.Key_Space, "Space"], [Qt.Key_Return, "Return"]]) {
            for (let downs = 1; downs <= 8; ++downs) {
                probe.openRuleMenu();
                probe.add(() => {
                    probe.watchRuleItems();
                    probe.walkKey = key[1];
                    for (let i = 0; i < downs; ++i) tc.keyClick(Qt.Key_Down);
                    tc.keyClick(key[0]);
                    probe.expectSent([], "rule menu, " + downs + " Down then " + key[1]);
                });
                probe.closeMenu();
            }
        }
        probe.add(() => {
            const got = Object.keys(probe.reached).sort().join();
            probe.expect(got === "allowReturn,allowSpace,denyReturn,denySpace", "rule items reached: " + got);
        });
        probe.openRuleMenu();
        probe.add(() => {
            probe.expectHiddenDisabled("rule menu");
            page.connectionActions.decide("allow");
            page.connectionActions.decide("deny");
            probe.expectSent([], "decide() on the rule menu");
        });
        probe.closeMenu();
        probe.openMenu("allowPendingAction");
        probe.add(() => {
            probe.expectHiddenDisabled("header menu");
            const preview = probe.menuItem("connectionScopePreview").text;
            probe.expect(preview.indexOf("requests shown when this menu opened") >= 0, "preview: " + preview);
        });
        probe.closeMenu();
    }

    // The connection `id` under its program, domain and host.
    function groupLeaf(id) {
        probe.group();
        probe.add(() => { if (!probe.headerAt(1)) model.toggleProcessGroup("/usr/bin/app"); });
        probe.add(() => { if (!probe.headerAt(2)) model.toggleDomainGroup("/usr/bin/app", "example.com"); },
                  () => !!probe.headerAt(1));
        probe.add(() => {
            if (!probe.item(id)) model.toggleHostGroup("/usr/bin/app", "example.com", id + ".example.com");
        }, () => !!probe.headerAt(2));
        probe.add(() => {}, () => !!probe.button(id, "Deny"));
    }

    // Press a connection's button, buffer `change`, release before the flush.
    function bufferedLeaf(what, grouped, id, text, change, expected, programmatic) {
        if (grouped) probe.groupLeaf(id); else probe.flat(3);
        probe.add(() => {
            const button = probe.button(id, text);
            if (!programmatic) probe.mouse(button, "mousePress");
            change(id);
            if (programmatic) button.clicked(); else probe.mouse(button, "mouseRelease");
            probe.expectSent(expected, what);
            probe.expect(expected.length > 0 || probe.notices.length === 1,
                         what + ": notices " + JSON.stringify(probe.notices));
        });
    }

    function update(id, fields) {
        probe.buffer("updateConnectionRows", { rows: [Object.assign(probe.row(id), fields)] });
    }

    function leafFlushCases() {
        const changes = {
            "another host": id => probe.buffer("updateConnectionRows", { rows: [probe.elsewhere(id)] }),
            "another port": id => probe.update(id, { dstPort: 8443 }),
            "another protocol": id => probe.update(id, { protocol: "udp" }),
            "already answered": id => probe.update(id, { action: "deny" }),
            "row removed": id => probe.buffer("removeConnectionRows", { ids: [id] }),
        };
        for (const how in changes)
            for (const text of ["Allow", "Deny", "Decide later"]) {
                probe.bufferedLeaf("grouped " + text + ", " + how, true, "a1", text, changes[how], []);
                probe.bufferedLeaf("flat " + text + ", " + how, false, "r1", text, changes[how], []);
            }
        probe.bufferedLeaf("a click with no press, another host", true, "a1", "Allow",
                           changes["another host"], [], true);
        probe.bufferedLeaf("grouped Allow, an unrelated row arrives", true, "a1", "Allow",
                           () => probe.buffer("insertConnectionRows", { rows: [probe.row("z9")] }),
                           ["allow a1 forever"]);

        // With nothing buffered, a click's flush leaves the list where it is.
        let y = 0, resets = 0;
        const count = () => resets++;
        probe.flat(60);
        probe.add(() => { probe.list.positionViewAtIndex(30, ListView.Beginning); probe.list.forceLayout(); },
                  () => probe.list.count === 60);
        probe.add(() => {
            y = probe.list.contentY;
            model.modelReset.connect(count);
            probe.mouse(probe.button("r31", "Allow"), "mouseClick");
            model.modelReset.disconnect(count);
            probe.expectSent(["allow r31 forever"], "a click in a scrolled flat list");
            probe.expect(resets === 0 && probe.list.contentY === y && y > 0,
                         "a click moved the flat list: resets " + resets + ", " + y + " to " + probe.list.contentY);
        });

        // The port and protocol drawn, on a header and in both menus.
        for (const fields of [{ dstPort: 8443 }, { protocol: "udp" }]) {
            const name = Object.keys(fields)[0];
            const change = () => { probe.update("a1", fields); probe.flush(); };
            probe.heldHeader("a row's " + name + " changes under Deny all", "Deny all", change, []);
            probe.openedMenu("menu left open, a row's " + name + " changed", "deny", change, []);
            probe.flat(3);
            probe.add(() => probe.mouse(probe.button("r1", "Actions"), "mouseClick"));
            probe.add(() => {}, () => page.connectionActions.menu.opened
                      && probe.menuItem("allowPendingAction").height > 0);
            probe.add(() => {
                probe.expectHiddenDisabled("connection menu");
                probe.update("r1", fields);
                probe.flush();
            });
            probe.add(() => {
                probe.mouse(probe.menuItem("allowPendingAction"), "mouseClick");
                probe.expectSent([], "connection menu left open, " + name + " changed");
            });
            probe.closeMenu();
        }
    }

    function flat(count) {
        probe.add(() => {
            page.dismissInspector();
            model.setGroupedMode(false);
            probe.flush();
            probe.apply("clearConnectionRows", {});
            const rows = [];
            for (let i = 0; i < count; ++i) rows.push(probe.row("r" + i));
            probe.apply("insertConnectionRows", { rows: rows });
            probe.list.currentIndex = -1;
            probe.list.forceActiveFocus();
            probe.list.positionViewAtBeginning();
        });
        probe.add(() => { probe.sent = []; probe.notices = []; }, () => {
            probe.list.forceLayout();
            probe.list.positionViewAtBeginning();
            return probe.list.count === count && !!probe.button("r1", "Deny");
        });
    }

    // The selected row shifts while an answer is held. The list must not take
    // the press away: what it answers has not changed. Flat rows arrive at the
    // end, so there a row above leaves. Grouped, the program above grows.
    // A button that has the keyboard's focus still loses it, and with it its
    // press: the list focuses the selected row as it shifts, and Qt cancels a
    // press on focus loss. Nothing is sent then.
    function shifted(what, grouped, selected, input, name, sends) {
        const above = probe.twoPrograms(grouped);
        let before = -1;
        probe.add(() => {
            probe.sent = [];
            probe.notices = [];
            tc.mouseClick(probe.item(selected), 120, probe.item(selected).height / 2);
        }, () => probe.button("a2", "Deny") && probe.button("a2", "Deny").enabled);
        probe.add(() => {
            before = probe.list.currentIndex;
            probe.expect(before === probe.at_(selected), what + ": " + selected + " not selected, " + before);
            probe.held = probe.button("a2", name || "Deny");
            if (input !== "mouse") probe.held.forceActiveFocus(Qt.TabFocusReason);
            if (input === "space") tc.keyPress(Qt.Key_Space);
            else probe.mouse(probe.held, "mousePress");
        });
        probe.add(() => {
            if (grouped) probe.buffer("insertConnectionRows", { rows: [above("a4")] });
            else probe.apply("removeConnectionRows", { ids: ["a1"] });
            probe.flush();
            probe.expect(grouped ? probe.list.currentIndex > before : probe.list.currentIndex < before,
                         what + ": the selected row did not shift, " + before + " then " + probe.list.currentIndex);
        });
        probe.add(() => {
            if (input === "space") tc.keyRelease(Qt.Key_Space);
            else probe.mouse(probe.held, "mouseRelease");
            probe.expectSent(input === "mouse" ? [sends || "deny a2 until_restart"] : [], what);
            page.closeDetailPage();
        });
    }

    function shiftedCases() {
        for (const input of ["mouse", "focused", "space"])
            for (const grouped of [false, true])
                for (const selected of ["a3", "a2"])
                    probe.shifted((grouped ? "grouped, " : "flat, ") + input + " on a2, " + selected + " selected",
                                  grouped, selected, input);
        for (const grouped of [false, true])
            for (const selected of ["a3", "a2"])
                probe.shifted((grouped ? "grouped, " : "flat, ") + "Decide later on a2, " + selected + " selected",
                              grouped, selected, "mouse", "Decide later", "later a2");
    }

    function flatRows(count, decided) {
        probe.add(() => {
            model.setGroupedMode(false);
            probe.flush();
            probe.apply("clearConnectionRows", {});
            const rows = [];
            for (let i = 1; i <= count; ++i) rows.push(probe.row("a" + i, i === 1 ? decided : null));
            probe.apply("insertConnectionRows", { rows: rows });
            probe.list.positionViewAtBeginning();
        });
        probe.add(() => { probe.sent = []; probe.notices = []; probe.laterFails = false; });
    }
    function click(id, text) {
        probe.add(() => probe.mouse(probe.button(id, text), "mouseClick"),
                  () => { const b = probe.button(id, text); return b && b.enabled; });
    }
    function awayAndBack() {
        probe.add(() => probe.list.positionViewAtEnd());
        probe.add(() => probe.list.positionViewAtBeginning());
    }

    // Two programs, expanded: `above` with a1, `below` with a2 and a3.
    function twoPrograms(grouped) {
        // Programs of its own: what is expanded outlives a Clear.
        const above = "/usr/bin/above" + ++probe.programs, below = "/usr/bin/below" + probe.programs;
        const at = (path, id) => Object.assign(probe.row(id), { processPath: path });
        probe.add(() => {
            model.setGroupedMode(grouped);
            probe.flush();
            probe.apply("clearConnectionRows", {});
            probe.apply("insertConnectionRows", { rows: grouped ? [at(above, "a1"), at(below, "a2"), at(below, "a3")]
                        : [probe.row("a1"), probe.row("a2"), probe.row("a3")] });
            probe.flush();
        });
        if (grouped) for (const [program, ids] of [[above, ["a1"]], [below, ["a2", "a3"]]]) {
            probe.add(() => model.toggleProcessGroup(program), () => model.rowCount(model.index(-1, 0)) > 1);
            probe.add(() => model.toggleDomainGroup(program, "example.com"));
            for (const id of ids) probe.add(() => model.toggleHostGroup(program, "example.com", id + ".example.com"));
        }
        return at.bind(null, above);
    }

    // The click's own flush resets the model, or pushes the clicked row out of
    // view: it sends once, and a row sent to the pool is not latched.
    function ownFlushCases() {
        probe.flatRows(10);
        probe.add(() => {
            const others = [];
            for (let i = 1; i <= 10; ++i) if (i !== 5) others.push("a" + i);
            probe.buffer("removeConnectionRows", { ids: others });
            probe.mouse(probe.button("a5", "Deny"), "mouseClick");
            probe.expectSent(["deny a5 until_restart"], "a click whose own flush resets the model");
        }, () => { const b = probe.button("a5", "Deny"); return b && b.enabled; });

        const above = probe.twoPrograms(true);
        probe.add(() => { probe.sent = []; probe.list.positionViewAtBeginning(); },
                  () => probe.button("a2", "Deny") && probe.button("a2", "Deny").enabled);
        probe.add(() => {
            const owner = probe.item("a2");
            const rows = [];
            for (let i = 0; i < 40; ++i) rows.push(above("n" + i));
            probe.buffer("insertConnectionRows", { rows: rows });
            probe.mouse(probe.button("a2", "Deny"), "mouseClick");
            probe.expectSent(["deny a2 until_restart"], "a click whose own flush pools the row");
            probe.expect(!owner.enabled, "the click did not pool its own row");
            probe.expect(owner.enabled || !owner.submitted, "a pooled row was latched");
        });
    }

    // "Decide later" goes once, though the row leaves the view and returns
    // before the bridge's update, unless the bridge did not take it.
    function decideLaterCases() {
        for (const second of ["Decide later", "Deny", "Allow"]) {
            probe.flatRows(40);
            probe.click("a1", "Decide later");
            probe.awayAndBack();
            probe.click("a1", second);
            probe.add(() => probe.expectSent(["later a1"], "Decide later then " + second));
            probe.add(() => probe.apply("updateConnectionRows", { rows: [probe.row("a1", "deny")] }));
        }
        probe.flatRows(40);
        probe.add(() => probe.laterFails = true);
        probe.click("a1", "Decide later");
        probe.awayAndBack();
        probe.click("a1", "Decide later");
        probe.add(() => probe.laterFails = false);
        probe.click("a1", "Deny");
        probe.add(() => probe.expectSent(["later a1", "later a1", "deny a1 until_restart"],
                                         "a refused Decide later holds nothing back"));
    }

    // A row whose silent answer is forgotten stops saying it needs a rule.
    function needsRuleCases() {
        const says = (text) => probe.add(() => {
            const label = probe.find(probe.item("a1"), it => it.objectName === "verdictLabel");
            probe.expect(label.text === text, "verdict label: " + label.text + ", expected " + text);
        });
        probe.flatRows(2, "allow");
        probe.add(() => {
            model.markNeedsRuleForTests("a1", 0);
            probe.apply("updateConnectionRows", { rows: [probe.row("a1", "allow")] });
        });
        says("allowed once, needs a rule");
        probe.add(() => {
            model.markNeedsRuleForTests("newest", 4096);
            probe.apply("updateConnectionRows", { rows: [probe.row("a2")] });
        });
        says("allowed");

        // Grouped, a flush for another row repaints it too.
        const leaf = (says) => probe.add(() => {
            const label = probe.find(probe.item("a1"), it => it.objectName === "verdictLabel");
            probe.expect(label.text === says, "grouped verdict label: " + label.text + ", expected " + says);
        });
        const above = probe.twoPrograms(true);
        probe.add(() => {
            model.markNeedsRuleForTests("a1", 0);
            probe.buffer("updateConnectionRows", { rows: [above("a1")] });
            probe.buffer("updateConnectionRows", { rows: [Object.assign(above("a1"), { action: "allow" })] });
            probe.flush();
        });
        probe.add(() => probe.list.positionViewAtBeginning());
        leaf("allowed once, needs a rule");
        probe.add(() => {
            model.markNeedsRuleForTests("newest-grouped", 4096);
            probe.buffer("insertConnectionRows", { rows: [probe.row("a9")] });
            probe.flush();
        });
        leaf("allowed");
    }

    function leafCases() {
        probe.flat(3);
        probe.add(() => { probe.held = probe.button("r1", "Allow"); probe.mouse(probe.held, "mousePress"); });
        probe.add(() => Durations.defaultToken = "this_time");
        probe.add(() => {
            probe.mouse(probe.held, "mouseRelease");
            probe.expectSent([], "a row's Allow (Forever) turned into Allow under the press");
            Durations.defaultToken = "forever";
        });
        probe.add(() => {
            probe.sent = [];
            probe.mouse(probe.button("r1", "Allow"), "mouseClick");
            probe.expectSent(["allow r1 forever"], "a row's Allow, unchanged");
        });
        probe.flat(3);
        probe.add(() => {
            probe.laterFails = true;
            probe.mouse(probe.button("r1", "Decide later"), "mouseClick");
            probe.expectSent(["later r1"], "Decide later");
        });
        probe.add(() => {
            probe.expect(probe.button("r1", "Decide later").enabled && probe.button("r1", "Allow").enabled,
                         "a failed Decide later left the row's buttons disabled");
            probe.laterFails = false;
        });
    }

    function pressCases() {
        probe.flat(3);
        probe.add(() => { probe.held = probe.button("r1", "Allow"); probe.mouse(probe.held, "mousePress"); });
        probe.add(() => probe.apply("updateConnectionRows", { rows: [probe.elsewhere("r1")] }));
        probe.add(() => {
            probe.mouse(probe.held, "mouseRelease");
            probe.expectSent([], "a row's host changes under its Allow");
        });
        // A release where no press began answers nothing.
        probe.flat(3);
        probe.add(() => {
            probe.button("r1", "Allow").forceActiveFocus(Qt.TabFocusReason);
            tc.keyPress(Qt.Key_Space);
            probe.button("r1", "Deny").forceActiveFocus(Qt.TabFocusReason);
            probe.button("r2", "Deny").forceActiveFocus(Qt.TabFocusReason);
            tc.keyRelease(Qt.Key_Space);
            probe.expectSent([], "Space released on a button it was not pressed on");
        });
        probe.add(() => {
            probe.button("r1", "Decide later").forceActiveFocus(Qt.TabFocusReason);
            tc.keyPress(Qt.Key_Space);
            probe.button("r2", "Decide later").forceActiveFocus(Qt.TabFocusReason);
            tc.keyRelease(Qt.Key_Space);
            probe.expectSent([], "Space released on another row's Decide later");
        });
    }

    // The rowId of the row one of whose buttons holds the focus, else "".
    function focusedRow() {
        const focused = probe.activeFocusItem;
        if (!focused || focused.parent === probe.list.contentItem) return "";
        for (let it = focused; it; it = it.parent)
            if (it.parent === probe.list.contentItem) return it.rowId;
        return "";
    }
    function scroll() {
        for (let y = 0; y <= 1500; y += 40) { probe.list.contentY = y; probe.list.forceLayout(); }
    }
    // Space now must not answer, and the focus is not on another row's button.
    function afterwards(what, was) {
        probe.add(() => {
            probe.sent = [];
            const focused = probe.focusedRow();
            probe.expect(focused === "" || focused === was, what + ": focus moved to " + focused);
            tc.keyClick(Qt.Key_Space);
            probe.expectSent([], what);
            page.connectionActions.close();
        });
    }

    // Answer r3 with `choice` (by mouse, or Tab and Space), then let its
    // delegate be shown again.
    function answered(how, choice, then, current) {
        const what = (how ? "Tab " : "mouse ") + choice + ", " + then + (current ? ", current row" : "");
        probe.flat(80);
        probe.add(() => {
            probe.list.contentY = 60;
            probe.list.forceLayout();
            if (current) probe.list.currentIndex = 3;
            const target = probe.button("r3", choice);
            if (how) { target.forceActiveFocus(Qt.TabFocusReason); tc.keyClick(Qt.Key_Space); }
            else probe.mouse(target, "mouseClick");
            probe.expect(probe.sent.length === 1, what + ": the answer sent " + JSON.stringify(probe.sent));
        });
        probe.add(() => {
            if (then === "removed, then arrivals") {
                probe.apply("removeConnectionRows", { ids: ["r3"] });
                for (let k = 0; k < 6; ++k) {
                    probe.apply("insertConnectionRows", { rows: [probe.row("n" + k)] });
                    probe.list.forceLayout();
                }
            } else {
                probe.apply("updateConnectionRows", { rows: [probe.row("r3", choice === "Deny" ? "deny" : "allow")] });
                probe.list.forceLayout();
                if (then === "answered, then scrolled") probe.scroll();
                else for (let k = 0; k < 30; ++k) {
                    probe.apply("insertConnectionRows", { rows: [probe.row("n" + k)] });
                    probe.list.positionViewAtBeginning();
                    probe.list.forceLayout();
                }
            }
        });
        probe.afterwards(what, "r3");
    }

    function focusCases() {
        for (const how of [false, true])
            for (const choice of ["Allow", "Deny"])
                for (const then of ["removed, then arrivals", "answered, then scrolled", "answered, then new activity"])
                    for (const current of [false, true])
                        probe.answered(how, choice, then, current);
        // Scrolling alone reuses the delegate.
        for (const text of ["Allow", "Deny", "Decide later", "Actions"]) {
            probe.flat(80);
            probe.add(() => { probe.button("r2", text).forceActiveFocus(Qt.TabFocusReason); probe.scroll(); });
            probe.afterwards("scroll alone, " + text, "r2");
        }
        // A reset too scattered for ranges, with a button focused.
        probe.add(() => {
            model.setGroupedMode(true);
            probe.apply("clearConnectionRows", {});
            const rows = [];
            for (let i = 0; i < 1200; ++i)
                rows.push(Object.assign(probe.row("r" + i), { dstHost: "example.com", dstPort: 1000 + i }));
            probe.apply("insertConnectionRows", { rows: rows });
            probe.flush();
            model.toggleProcessGroup("/usr/bin/app");
            model.toggleDomainGroup("/usr/bin/app", "example.com");
            model.toggleHostGroup("/usr/bin/app", "example.com", "example.com");
        });
        probe.add(() => {
            probe.button("r600", "Deny").forceActiveFocus(Qt.TabFocusReason);
            const gone = [];
            for (let i = 0; i < 1200; i += 2) gone.push("r" + i);
            probe.buffer("removeConnectionRows", { ids: gone });
            probe.flush();
        }, () => {
            probe.list.forceLayout();
            probe.list.positionViewAtIndex(probe.at_("r600"), ListView.Center);
            return !!probe.button("r600", "Deny");
        });
        probe.afterwards("a reset with a button focused", "r600");
        // A header's rule button.
        probe.add(() => {
            model.setGroupedMode(true);
            probe.apply("clearConnectionRows", {});
            const rows = [];
            for (let i = 0; i < 40; ++i) {
                const r = probe.row("g" + i, "allow");
                r.process = "app" + i;
                r.processPath = "/usr/bin/app" + i;
                rows.push(r);
            }
            probe.apply("insertConnectionRows", { rows: rows });
            probe.flush();
        });
        probe.add(() => {
            const owner = probe.list.itemAtIndex(2);
            probe.shownId = owner.rowId;
            owner.ruleButton.button.forceActiveFocus(Qt.TabFocusReason);
            probe.scroll();
        }, () => probe.list.count === 40 && probe.list.itemAtIndex(2) !== null);
        probe.add(() => {
            const focused = probe.focusedRow();
            probe.expect(focused === "" || focused === probe.shownId, "rule button: focus moved to " + focused);
        });
    }

    Timer {
        interval: 10
        running: true
        repeat: true
        onTriggered: {
            // Key presses run events, so a tick can arrive inside a step.
            if (probe.stepping) return;
            if (probe.steps.length === 0) {
                probe.headerCases();
                probe.menuCases();
                probe.openedMenuCases();
                probe.ruleMenuCases();
                probe.leafFlushCases();
                probe.shiftedCases();
                probe.ownFlushCases();
                probe.decideLaterCases();
                probe.needsRuleCases();
                probe.leafCases();
                probe.pressCases();
                probe.focusCases();
            }
            if (!probe.active) probe.requestActivate();
            const next = probe.steps[probe.step];
            // A tick between steps for the view to settle.
            const ready = ++probe.ticks > 1 && probe.active && (!next.ready || next.ready());
            if (!ready) {
                if (probe.ticks < 1000) return;
                probe.failures.push("never ready for step " + probe.step);
            }
            probe.ticks = 0;
            probe.stepping = true;
            try {
                if (ready) next.run();
            } catch (e) {
                probe.failures.push("step " + probe.step + " threw: " + e);
            }
            probe.stepping = false;
            if (++probe.step < probe.steps.length && ready) return;
            running = false;
            for (const what of probe.failures) console.warn("PRESS_FAILURE " + what);
            console.warn("PRESS_DONE " + probe.step + "/" + probe.steps.length);
            Qt.quit();
        }
    }
}
