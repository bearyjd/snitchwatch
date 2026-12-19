import QtQuick
import QtQuick.Window
import QtQuick.Controls as Controls
import QtTest
import com.snitchwatch.shell

// Q01: the Host Firewall page by keyboard alone. One window; each step puts
// the page in a state, waits until it holds still (#237), then Tabs through it
// with real key events and asserts the exact ordered names.
Window {
    id: probe
    visible: true
    width: 1000
    height: 1400
    readonly property string doneMarker: "HOST_FIREWALL_KEYBOARD_PROBE_DONE"
    // @a11y-guard
    // @list-keys

    Item { id: start; width: 1; height: 1; activeFocusOnTab: true }
    FirewallController { id: firewall }
    HostFirewallPage {
        id: page
        anchors { top: start.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }
        controller: firewall
    }

    function zone(name, active, services) {
        return { name: name, active: active, services: services, description: "", target: "default",
            interfaces: active ? ["enp1s0"] : [], sources: [], ports: [{ port: "443", protocol: "tcp" }],
            forward: false, masquerade: false, rich_rules: [], forward_ports: [] };
    }
    function snapshot() {
        return JSON.stringify({ default_zone: "public", policy_available: true,
            zones: [probe.zone("other", false, []), probe.zone("public", false, ["ssh"]),
                    probe.zone("work", true, ["https", "dns"])],
            policies: [{ name: "allow-host-ipv6", description: "", active: true, ingress_zones: ["ANY"],
                         egress_zones: ["HOST"], target: "CONTINUE", priority: -15000 }],
            services: [] });
    }
    readonly property var zones: ["work (active)", "public (default)", "other"]
    // Only Live knows which zones are active.
    readonly property var savedZones: ["work", "public (default)", "other"]
    readonly property var scopeAndRefresh: ["Live", "Saved", "Refresh Live"]
    // Saved only is disabled until Saved has been loaded: not a Tab stop.
    readonly property var editor: ["Live only", "Operation", "Allowance type", "Service name"]
    readonly property var portEditor: ["Operation", "Allowance type", "Port or range", "Protocol", "Review change"]

    function control(name) {
        return probe.find(probe.contentItem, it => it.Accessible && it.visible && it.width > 0
                          && String(it.Accessible.name) === name);
    }
    function shown(name) { return probe.control(name) ? "" : name; }
    function focusedName() { return probe.nameOf(probe.focused()); }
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
        probe.step("nothing loaded", null, function () {
            probe.sweep("empty");
            probe.checkItinerary("empty", start, probe.scopeAndRefresh);
        });
        probe.step("live data", null, function () { firewall.liveJson = probe.snapshot(); });
        probe.step("live: itinerary", function () { return probe.shown(probe.zones[2]); }, function () {
            probe.sweep("live");
            probe.checkItinerary("live", start, probe.scopeAndRefresh.concat(probe.zones, probe.editor));
        });
        probe.step("Space chooses a zone", null, function () {
            probe.expect(probe.tabTo(start, "other", 16) === "", "no Tab to the zone 'other'");
            probe.key(Qt.Key_Space);
            probe.expect(page.selectedZone && page.selectedZone.name === "other",
                         "Space on 'other' chose " + (page.selectedZone ? page.selectedZone.name : "nothing"));
        });
        probe.step("a typed service enables Review", null, function () {
            probe.expect(probe.tabTo(start, "Service name", 16) === "", "no Tab to the service field");
            probe.typeText("https");
            probe.key(Qt.Key_Tab);
            probe.expect(probe.focusedName() === "Review change", "Tab from the field went to " + probe.focusedName());
            probe.sweep("review enabled");
        });
        probe.step("a port entry", null, function () {
            probe.control("Allowance type").currentIndex = 1;
        });
        probe.step("port entry: itinerary", function () { return probe.shown("Protocol"); }, function () {
            probe.sweep("port entry");
            probe.checkItinerary("port entry", start, probe.scopeAndRefresh.concat(probe.zones,
                ["Live only"].concat(probe.portEditor)));
        });
        probe.step("saved data", null, function () {
            firewall.savedJson = probe.snapshot();
            page.selectScope("saved");
        });
        probe.step("saved: itinerary", function () { return probe.shown("Refresh Saved"); }, function () {
            probe.sweep("saved");
            probe.checkItinerary("saved", start, ["Live", "Saved", "Refresh Saved"].concat(probe.savedZones,
                ["Live only", "Saved only"].concat(probe.portEditor)));
            page.selectScope("live");
        });
        probe.step("a change to review", null, function () {
            probe.expect(probe.tabTo(start, "Review change", 24) === "", "no Tab to Review change");
            firewall.previewJson = JSON.stringify({ change: { operation: "add", zone: "work", scope: "live",
                entry: { service: "https" } }, zone: { interfaces: ["enp1s0"], sources: [], ports: [] },
                default_zone: "public", service: { ports: [{ port: "443", protocol: "tcp" }] } });
        });
        probe.step("review dialog", function () { return probe.shown("Apply"); }, function () {
            probe.expect(probe.inPopup(probe.focused()), "after opening the review dialog focus is on " + probe.focusedName() + ", behind it");
            probe.expect(probe.focusedName() !== "Apply", "focus opened on Apply, which changes the host firewall");
            probe.sweep("review");
            probe.same("review dialog", probe.dialogStops("Cancel"), ["Cancel", "Apply"]);
            probe.key(Qt.Key_Escape);
        });
        probe.step("Escape closes it; focus returns", function () { return probe.control("Apply") ? "the dialog to close" : ""; }, function () {
            probe.expect(probe.focusedName() === "Review change", "focus after Escape is on " + probe.focusedName());
            firewall.previewJson = "";
        });
        probe.step("names", null, function () {
            probe.sawNames(["Live", "Saved", "Refresh Live", "Refresh Saved", "work (active)", "work", "Live only", "Saved only",
                "Operation", "Allowance type", "Service name", "Port or range", "Protocol", "Review change", "Cancel", "Apply"]);
            probe.noMissingNames();
        });
    }
}
