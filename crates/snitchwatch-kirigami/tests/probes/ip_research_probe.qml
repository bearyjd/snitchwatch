import QtQuick
import QtQuick.Window
import QtTest
import com.snitchwatch.shell

Window {
    id: probe
    visible: true
    width: 1400
    height: 1000
    property var failures: []
    property int step: 0
    property int stalls: 0
    property string lastSignature: ""
    property int launches: 0
    property string launchedUrl: ""
    property string shownUrl: ""
    property bool dispatchSucceeds: true
    property string sourceSession: ""
    property var focusedProviderSwitch: null
    readonly property var actions: page.connectionActions
    readonly property var menu: actions.menu
    readonly property var dialog: actions.researchDialog
    readonly property var research: actions.researchModel
    readonly property var list: page.connectionList

    QtObject {
        id: feedStub
        property bool ok: true
        function appBoundRulesFor(rowId) { return true; }
        function submitVerdict(rowId, choice, scope, duration, path) { return true; }
    }
    ConnectionsPage {
        id: page
        anchors.fill: parent
        bridgeFeed: feedStub
        model: ConnectionsModel { id: model }
    }
    IpResearchSettings {
        id: providerSettings
        x: 20
        y: 20
        width: 620
        visible: false
        model: probe.research
    }
    TestCase { id: tc; name: "ipResearch"; when: false }
    Component.onCompleted: {
        // Install the substitute before any connection arrives, so even a
        // regression during initial rendering cannot open a real browser.
        probe.dialog.launcher = url => {
            probe.launches++;
            probe.launchedUrl = String(url);
            return probe.dispatchSucceeds;
        };
        model.startBridgeFeed();
    }

    function expect(ok, what) {
        if (!ok) probe.failures.push("step " + probe.step + ": " + what);
    }
    function leaf(id) {
        const index = model.visibleRowIndex(probe.sourceSession + id);
        return index >= 0 ? probe.list.itemAtIndex(index) : null;
    }
    function header(level) {
        for (let i = 0; i < probe.list.count; ++i) {
            const item = probe.list.itemAtIndex(i);
            if (item && item.isGroupHeader && item.groupLevel === level) return item;
        }
        return null;
    }
    function find(root, name) {
        if (!root) return null;
        if (root.objectName === name) return root;
        const kids = root.children || [];
        for (let i = 0; i < kids.length; ++i) {
            const item = probe.find(kids[i], name);
            if (item) return item;
        }
        return null;
    }
    function control(name) { return probe.find(probe.dialog.contentItem, name) || probe.find(probe.dialog.footer, name); }
    function menuItem(name) {
        for (let i = 0; i < probe.menu.count; ++i) {
            const item = probe.menu.itemAt(i);
            if (item && item.objectName === name) return item;
        }
        return null;
    }
    function unavailable(reason) {
        const action = probe.menuItem("researchConnection");
        const why = probe.menuItem("researchUnavailable");
        probe.expect(!action || !action.visible || !action.enabled, "Research offered for ineligible target");
        probe.expect(why && why.visible && !why.enabled &&
            (String(why.text) + String(why.Accessible.description)).toLowerCase().indexOf(reason) >= 0,
            "missing unavailable reason " + reason);
    }
    function chooseProvider() {
        const button = probe.control("researchProvider_probe-browser");
        probe.expect(button && button.enabled && button.visible, "enabled provider choice missing");
        if (button) tc.mouseClick(button);
    }
    function openResearch(id) {
        probe.actions.open(probe.leaf(id), 0, 0);
        probe.actions.research();
        probe.menu.close();
    }
    function previewReady() { return probe.dialog.opened && probe.dialog.preview && probe.dialog.preview.ok; }
    function click(name) {
        const button = probe.control(name);
        probe.expect(button && button.visible && button.enabled, "missing usable " + name);
        if (button && button.visible && button.enabled) tc.mouseClick(button);
    }
    function noLaunches() { probe.expect(probe.launches === 0, "passive interaction launched a browser"); }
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
    readonly property var steps: [
        { wait: () => model.currentSourceSession() !== "" && model.totalCount === 5 ? "" : "authenticated connection snapshot", run: () => {
            probe.sourceSession = model.currentSourceSession();
            model.setGroupedMode(true);
        } },
        { wait: () => probe.header(0) ? "" : "app header", run: () => probe.actions.open(probe.header(0), 0, 0) },
        { wait: () => probe.menu.opened ? "" : "app menu", run: () => {
            probe.unavailable("connection"); probe.menu.close();
            model.toggleProcessGroup("/usr/bin/app");
        } },
        { wait: () => !probe.menu.visible && probe.header(1) ? "" : "domain header", run: () => probe.actions.open(probe.header(1), 0, 0) },
        { wait: () => probe.menu.opened ? "" : "domain menu", run: () => {
            probe.unavailable("connection"); probe.menu.close();
            model.toggleDomainGroup("/usr/bin/app", "example.com");
        } },
        { wait: () => !probe.menu.visible && probe.header(2) ? "" : "host header", run: () => probe.actions.open(probe.header(2), 0, 0) },
        { wait: () => probe.menu.opened ? "" : "host menu", run: () => {
            probe.unavailable("connection"); probe.menu.close();
            model.setGroupedMode(false);
        } },
        { wait: () => !probe.menu.visible && probe.leaf("private") ? "" : "private row", run: () => probe.actions.open(probe.leaf("private"), 0, 0) },
        { wait: () => probe.menu.opened ? "" : "private menu", run: () => {
            probe.unavailable("private"); probe.menu.close();
        } },
        { wait: () => !probe.menu.visible && probe.leaf("ipv6") ? "" : "IPv6 row", run: () => probe.actions.open(probe.leaf("ipv6"), 0, 0) },
        { wait: () => probe.menu.opened ? "" : "IPv6 menu", run: () => {
            probe.unavailable("ipv6"); probe.menu.close();
        } },
        { wait: () => !probe.menu.visible && probe.leaf("public") ? "" : "public row", run: () => probe.actions.openRule(probe.leaf("public"), page) },
        { wait: () => probe.menu.opened ? "" : "rules menu", run: () => {
            probe.expect(!probe.menuItem("researchConnection").visible && !probe.menuItem("researchUnavailable").visible,
                "rules-only menu includes research");
            probe.menu.close();
        } },
        { wait: () => !probe.menu.visible ? "" : "rules menu closed for overflow", run: () => {
            const overflow = probe.find(probe.leaf("public"), "connectionActionsButton");
            probe.expect(overflow && overflow.visible && overflow.Accessible.name === "Actions for this connection",
                "concrete row has no accessible overflow");
            tc.mouseClick(overflow);
        } },
        { wait: () => probe.menu.opened ? "" : "touch accessible menu", run: () => {
            probe.expect(probe.menuItem("researchConnection").visible, "overflow omits Research");
            probe.noLaunches(); probe.menu.close();
        } },
        { wait: () => !probe.menu.visible ? "" : "rules menu closed", run: () => {
            tc.mouseMove(probe.leaf("public"), 5, 5);
            probe.noLaunches();
            probe.list.currentIndex = model.visibleRowIndex(probe.sourceSession + "public");
            probe.list.forceActiveFocus(); tc.keyClick(Qt.Key_Menu);
        } },
        { wait: () => probe.menu.opened ? "" : "public menu", run: () => {
            const action = probe.menuItem("researchConnection");
            probe.expect(action && action.visible && action.enabled && action.Accessible.name === "Research this connection's IP",
                "eligible public IPv4 has no accessible Research action");
            for (let i = 0; i < probe.menu.count + 1; ++i) tc.keyClick(Qt.Key_Up);
            for (let i = 0; i < probe.menu.count * 2 + 2; ++i) {
                if (probe.menu.itemAt(probe.menu.currentIndex) === action) break;
                tc.keyClick(Qt.Key_Down);
            }
            probe.expect(probe.menu.itemAt(probe.menu.currentIndex) === action, "Research unreachable by keyboard");
            tc.keyClick(Qt.Key_Return);
        } },
        { wait: () => probe.dialog.opened ? "" : "chooser", run: () => {
            probe.expect(probe.dialog.providers.length === 3, "initial provider catalog differs");
            for (const provider of probe.dialog.providers) {
                const button = probe.control("researchProvider_" + provider.id);
                probe.expect(!provider.enabled && button && !button.enabled && button.text.indexOf("Enable in settings") >= 0,
                    "provider not visibly default off: " + provider.id);
            }
            probe.expect(probe.dialog.providers.some(p => p.id === "rdap-org" && p.intermediary), "rdap.org intermediary flag missing");
            probe.noLaunches(); tc.keyClick(Qt.Key_Escape);
        } },
        { wait: () => !probe.dialog.visible ? "" : "Escape cancellation", run: () => {
            probe.noLaunches();
            probe.expect(JSON.parse(probe.research.setProviderEnabled("hurricane-electric", true)).ok, "enable builtin failed");
            probe.openResearch("public");
        } },
        { wait: () => probe.dialog.opened ? "" : "builtin chooser", run: () => {
            probe.click("researchProvider_hurricane-electric");
        } },
        { wait: () => probe.previewReady() ? "" : "builtin preview", run: () => {
            const blocked = probe.control("researchLaunchBlocked");
            probe.expect(blocked.visible && blocked.text.includes("route not yet verified")
                && !probe.control("researchOpenBrowser").visible, "unverified builtin must disclose its launch status");
            probe.dialog.launchConfirmed();
            probe.noLaunches();
            probe.click("researchCancel");
        } },
        { wait: () => !probe.dialog.visible ? "" : "builtin preview closed", run: () => {
            probe.expect(JSON.parse(probe.research.setProviderEnabled("hurricane-electric", false)).ok, "disable builtin failed");
            probe.expect(JSON.parse(probe.research.addCustomProvider(JSON.stringify({
                id: "probe-browser", name: "Probe browser", template: "https://research.example.com/ip/{ip}",
                supports_ipv4: true, supports_ipv6: false }))).ok, "browser fixture creation failed");
            probe.expect(JSON.parse(probe.research.setProviderEnabled("probe-browser", true)).ok, "enable failed");
            probe.noLaunches(); probe.openResearch("public");
        } },
        { wait: () => probe.dialog.opened ? "" : "enabled chooser", run: () => {
            tc.mouseMove(probe.control("researchProvider_probe-browser"), 5, 5);
            probe.noLaunches(); probe.chooseProvider();
        } },
        { wait: () => probe.previewReady() ? "" : "preview", run: () => {
            probe.shownUrl = probe.control("researchPreviewUrl").text;
            probe.expect(probe.shownUrl === "https://research.example.com/ip/8.8.8.8", "incorrect preview URL");
            probe.expect(probe.dialog.preview.providerHost === "research.example.com" && probe.dialog.preview.whatIsSent === "8.8.8.8", "preview does not disclose recipient and IP");
            probe.expect(probe.control("researchPreviewRecipient").text.indexOf("research.example.com") >= 0
                && probe.control("researchPreviewSent").text.indexOf("8.8.8.8") >= 0
                && probe.control("researchPreviewProvider").text.indexOf("Probe browser") >= 0
                && probe.control("researchDisclosure").text === "This may reveal that you connected to this IP. Your browser may identify you, and the website may contact other services.",
                "mandatory visible disclosure incomplete");
            probe.noLaunches(); probe.click("researchCopyUrl"); probe.noLaunches();
            probe.click("researchCancel");
        } },
        { wait: () => !probe.dialog.visible ? "" : "Cancel", run: () => { probe.noLaunches(); probe.openResearch("public"); } },
        { wait: () => probe.dialog.opened ? "" : "Escape preview chooser", run: () => probe.chooseProvider() },
        { wait: () => probe.previewReady() ? "" : "Escape preview", run: () => { probe.noLaunches(); tc.keyClick(Qt.Key_Escape); } },
        { wait: () => !probe.dialog.visible ? "" : "Escape preview closed", run: () => { probe.noLaunches(); probe.openResearch("public"); } },
        { wait: () => probe.dialog.opened ? "" : "chooser before launch", run: () => probe.chooseProvider() },
        { wait: () => probe.previewReady() ? "" : "explicit preview", run: () => {
            probe.shownUrl = probe.control("researchPreviewUrl").text; probe.noLaunches(); probe.click("researchOpenBrowser");
            probe.expect(probe.launches === 1 && probe.launchedUrl === probe.shownUrl, "explicit launch must send preview URL exactly once");
        } },
        { wait: () => !probe.dialog.visible ? "" : "successful dispatch", run: () => probe.openResearch("public") },
        { wait: () => probe.dialog.opened ? "" : "disable chooser", run: () => probe.chooseProvider() },
        { wait: () => probe.previewReady() ? "" : "disable preview", run: () => {
            probe.expect(JSON.parse(probe.research.setProviderEnabled("probe-browser", false)).ok, "disable failed");
            probe.click("researchOpenBrowser");
            probe.expect(probe.launches === 1 && probe.dialog.errorText.length > 0, "disabled provider launched stale preview");
            tc.keyClick(Qt.Key_Escape);
        } },
        { wait: () => !probe.dialog.visible ? "" : "disabled preview closed", run: () => {
            probe.expect(JSON.parse(probe.research.setProviderEnabled("probe-browser", true)).ok, "re-enable failed");
            probe.openResearch("public");
        } },
        { wait: () => probe.dialog.opened ? "" : "failure chooser", run: () => probe.chooseProvider() },
        { wait: () => probe.previewReady() ? "" : "failure preview", run: () => {
            probe.dispatchSucceeds = false; probe.shownUrl = probe.dialog.preview.url;
            probe.click("researchOpenBrowser");
            probe.expect(probe.launches === 2 && probe.launchedUrl === probe.shownUrl, "failed dispatch URL differs");
        } },
        { wait: () => probe.dialog.launchFailed ? "" : "failure retained", run: () => {
            probe.expect(probe.dialog.target.rowId === probe.sourceSession + "public", "failure lost captured target");
            probe.expect(probe.launches === 2, "automatic retry after failed dispatch");
            probe.click("researchCopyUrl"); probe.click("researchRetry");
            probe.expect(probe.launches === 2, "retry bypassed mandatory fresh preview");
        } },
        { wait: () => probe.previewReady() && !probe.dialog.launchFailed ? "" : "retry preview", run: () => {
            probe.dispatchSucceeds = true; probe.shownUrl = probe.dialog.preview.url;
            probe.click("researchOpenBrowser");
            probe.expect(probe.launches === 3 && probe.launchedUrl === probe.shownUrl, "retry confirm did not dispatch exact fresh preview");
        } },
        { wait: () => !probe.dialog.visible ? "" : "retry closed", run: () => {
            probe.expect(probe.launches === 3, "unexpected extra browser dispatch");
            page.visible = false; providerSettings.visible = true;
        } },
        { wait: () => providerSettings.visible && probe.find(providerSettings, "researchEnabled_probe-browser") ? "" : "settings form", run: () => {
            const toggle = probe.find(providerSettings, "researchEnabled_probe-browser");
            probe.expect(toggle.checked, "enabled provider missing from settings");
            providerSettings.forceActiveFocus();
            for (let i = 0; i < 30 && !toggle.activeFocus; ++i) tc.keyClick(Qt.Key_Tab);
            probe.expect(toggle.activeFocus, "provider switch unreachable by Tab");
            probe.focusedProviderSwitch = toggle;
            tc.keyClick(Qt.Key_Space);
        } },
        { wait: () => providerSettings.providers.some(p => p.id === "probe-browser" && !p.enabled) ? "" : "settings toggle saved", run: () => {
            probe.expect(probe.find(providerSettings, "researchEnabled_probe-browser") === probe.focusedProviderSwitch
                && probe.focusedProviderSwitch.activeFocus, "toggle replaced its focused delegate");
            probe.expect(probe.launches === 3, "settings toggle launched browser");
            probe.find(providerSettings, "researchCustomId").text = "probe-custom";
            probe.find(providerSettings, "researchCustomName").text = "Probe custom";
            probe.find(providerSettings, "researchCustomTemplate").text = "http://lookup.example.com/ip/{ip}";
            tc.mouseClick(probe.find(providerSettings, "researchAddProvider"));
        } },
        { wait: () => providerSettings.errorText.length > 0 ? "" : "invalid template error", run: () => {
            const error = probe.find(providerSettings, "researchSettingsError");
            probe.expect(error.visible && error.text === providerSettings.errorText, "model validation error not shown");
            probe.expect(!providerSettings.providers.some(p => p.id === "probe-custom"), "invalid template was saved");
            probe.find(providerSettings, "researchCustomTemplate").text = "https://lookup.example.com/ip/{ip}";
            tc.mouseClick(probe.find(providerSettings, "researchAddProvider"));
        } },
        { wait: () => providerSettings.providers.some(p => p.id === "probe-custom") ? "" : "valid custom provider saved", run: () => {
            const provider = providerSettings.providers.find(p => p.id === "probe-custom");
            probe.expect(provider.custom && !provider.enabled && !provider.ipv6 && providerSettings.errorText === "", "custom provider not default-off IPv4-only");
            probe.expect(probe.launches === 3, "adding custom provider launched browser");
            tc.mouseClick(probe.find(providerSettings, "researchRemove_probe-custom"));
        } },
        { wait: () => !providerSettings.providers.some(p => p.id === "probe-custom") ? "" : "custom provider removed", run: () => {
            probe.expect(probe.launches === 3, "removing custom provider launched browser");
            probe.expect(JSON.parse(probe.research.setProviderEnabled("probe-browser", true)).ok, "enable for removal failed");
            providerSettings.visible = false; page.visible = true;
        } },
        { wait: () => probe.leaf("retry-removed") ? "" : "retry row", run: () => probe.openResearch("retry-removed") },
        { wait: () => probe.dialog.opened ? "" : "retry removal chooser", run: () => probe.chooseProvider() },
        { wait: () => probe.previewReady() ? "" : "retry removal preview", run: () => {
            probe.dispatchSucceeds = false; probe.click("researchOpenBrowser");
            probe.expect(probe.launches === 4 && probe.dialog.launchFailed, "expected failed handoff before removal");
            model.startBridgeFeed();
        } },
        { wait: () => model.rowDetailsJson(probe.sourceSession + "retry-removed") === "{}" ? "" : "retry row removed", run: () => {
            probe.click("researchRetry");
            probe.expect(probe.dialog.preview === null && !probe.dialog.launchFailed
                && !probe.control("researchRetry").visible, "stale Retry remained visible without a preview");
            probe.expect(probe.launches === 4, "Retry after removal dispatched a browser");
            tc.keyClick(Qt.Key_Escape);
        } },
        { wait: () => !probe.dialog.visible ? "" : "stale retry closed", run: () => { probe.dispatchSucceeds = true; } },
        { wait: () => probe.leaf("removed") ? "" : "row before removal", run: () => probe.openResearch("removed") },
        { wait: () => probe.dialog.opened ? "" : "removed chooser", run: () => probe.chooseProvider() },
        { wait: () => probe.previewReady() ? "" : "removed preview", run: () => {
            // The local fixture responds to this second snapshot request with
            // a real removal event, preserving the authenticated session.
            model.startBridgeFeed();
        } },
        { wait: () => model.totalCount === 3 && model.rowDetailsJson(probe.sourceSession + "removed") === "{}" ? "" : "same-session removal delivered", run: () => {
            probe.expect(model.currentSourceSession() === probe.sourceSession, "removal unexpectedly changed the session");
            probe.expect(model.rowDetailsJson(probe.sourceSession + "public") !== "{}", "removal cleared unrelated rows");
            probe.click("researchOpenBrowser");
            probe.expect(probe.launches === 4, "removed row launched stale preview");
            tc.keyClick(Qt.Key_Escape);
        } },
        { wait: () => !probe.dialog.visible && model.rowDetailsJson(probe.sourceSession + "removed") === "{}" ? "" : "removed row and dialog closed", run: () => {
            probe.expect(probe.launches === 4, "row removal launched browser");
        } }
    ]
    Timer {
        interval: 50
        running: true
        repeat: true
        onTriggered: {
            let done = false;
            try {
                if (probe.step >= probe.steps.length) done = true;
                else {
                    let waiting = probe.steps[probe.step].wait();
                    if (waiting === "") {
                        const signature = probe.treeSignature();
                        if (signature !== probe.lastSignature) waiting = "stable layout";
                        probe.lastSignature = signature;
                    }
                    if (waiting !== "") {
                        if (++probe.stalls < 600) return;
                        throw new Error("never ready for " + waiting);
                    }
                    probe.stalls = 0;
                    probe.steps[probe.step].run();
                    probe.step++;
                }
            } catch (error) {
                probe.failures.push("step " + probe.step + " threw: " + error);
                done = true;
            }
            if (done) {
                stop();
                try {
                    if (probe.failures.length) throw new Error(probe.failures.join("; "));
                    console.warn("IP_RESEARCH_PROBE_DONE");
                } finally { Qt.quit(); }
            }
        }
    }
}
