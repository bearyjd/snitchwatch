// Status: one read-only overview of the health signals the GUI already holds
// (bridge transport, opensnitchd, process monitor, history, blocklists), each
// with an honest Unknown state and a link to the page with the detail. It
// reads models. The support sheet only starts a request on Build preview. Inputs are `var` so
// no Rust type is named here. Text is fixed sentences or a model's own fixed
// text, never the bridge runtime's error text (`statusText`).
//
// History is deliberately a fixed line plus a link: HistoryController only
// holds state between its own start() and suspend(), and a page swap creates
// the new page before the old one is destroyed, so driving it from here could
// wipe the History page's state (or the reverse). See
// docs/superpowers/plans/2026-12-19-unified-status-page.md.
import QtQuick
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ScrollablePage {
    id: page
    title: "Status"
    property bool textTraceTitle: true

    property var bridge: null
    property var daemonHealth: null
    property var traffic: null
    property var blocklists: null
    // The GlobalDrawer page key to open (main.qml routes it through the drawer).
    signal openPage(string key)

    SupportBundleController { id: bundleController }
    SupportBundleSheet { id: bundleSheet; controller: bundleController }

    readonly property bool bridgeUp: page.bridge !== null && page.bridge.ok === true
    readonly property string healthySummary: "Daemon reachable; firewall checks passed"
    readonly property string downText: "Not known while the background service is not connected."

    function transportRow() {
        switch (page.bridge ? String(page.bridge.linkState) : "") {
        case "connected":
            return ["Healthy", "Connected to the Snitchwatch background service."];
        case "connecting":
            return ["Unknown", "Connecting to the Snitchwatch background service."];
        case "retrying":
            return ["Problem", "Can't reach the Snitchwatch background service; it keeps retrying."];
        case "failed":
            return ["Problem", "Couldn't start the connection to the Snitchwatch background service. Restart Snitchwatch to try again."];
        case "stopped":
            return ["Problem", "The connection to the Snitchwatch background service has ended. Restart Snitchwatch to connect again."];
        default:
            return ["Unknown", "The state of the connection to the background service is not known."];
        }
    }

    // The last report may be stale once the link is down, so it is not shown
    // as the daemon's state.
    function daemonRow() {
        const h = page.daemonHealth;
        if (!h || !page.bridgeUp) return ["Unknown", page.downText];
        const summary = String(h.statusSummary);
        if (h.hasProblem) return ["Problem", summary];
        // Only the model's one healthy sentence is Healthy; a pending, partial
        // or future sentence is Unknown (DaemonHealthModel's SUMMARY_HEALTHY,
        // pinned by the "healthy" scenario of tests/status_page_qml.rs).
        if (summary === page.healthySummary) return ["Healthy", summary];
        return ["Unknown", summary];
    }

    function daemonNote() {
        if (page.daemonRow()[0] !== "Healthy") return "";
        const t = page.traffic;
        if (!t || !t.statsReceived) return "No statistics received from opensnitchd yet.";
        const version = String(t.daemonVersion);
        return "Receiving statistics from opensnitchd" + (version !== "" ? " " + version : "") + ".";
    }

    // The model's own line; it never names a mode (a fallback is only reported).
    function monitorRow() {
        const h = page.daemonHealth;
        if (!h) return ["Unknown", "The process monitor state is not available."];
        const line = String(h.monitorStatus);
        return [line.indexOf("not reported by opensnitchd") >= 0 ? "Unknown" : "Warning", line];
    }

    // The model has no "first list message received" flag, so zero lists is
    // "none reported", never "none".
    function blocklistsRow() {
        const m = page.blocklists;
        if (!m || !page.bridgeUp) return ["Unknown", page.downText];
        const problems = [];
        if (m.storageUnreadable) problems.push("Saved blocklist subscriptions could not be read.");
        if (m.perUserBlocklists) problems.push("This per-user Snitchwatch service does not apply blocklists to the firewall.");
        if (m.anyOverLimit) problems.push("Some blocklists are over the size limit and are not applied.");
        if (m.anyNotEnforced && !m.storageUnreadable) problems.push("Some blocklists are not confirmed to be blocking.");
        if (m.count > 0 && !m.storagePersistent)
            problems.push("Subscriptions are kept in memory only and are not applied to the firewall.");
        if (m.leftoverRules > 0)
            problems.push(m.leftoverRules + (m.leftoverRules === 1
                ? " leftover blocklist rule in the firewall is" : " leftover blocklist rules in the firewall are")
                + " not managed by this service.");
        if (problems.length > 0) return ["Warning", problems.join(" ")];
        if (m.count === 0) return ["Unknown", "No blocklist subscriptions reported."];
        return ["Healthy", m.count + (m.count === 1 ? " blocklist subscribed" : " blocklists subscribed")
                + "; no problems reported."];
    }

    readonly property var transport: page.transportRow()
    readonly property var daemon: page.daemonRow()
    readonly property var monitor: page.monitorRow()
    readonly property var blocklistsState: page.blocklistsRow()

    ColumnLayout {
        width: page.width
        spacing: Kirigami.Units.largeSpacing

        SelectableText {
            Layout.fillWidth: true
            textFormat: Text.PlainText
            wrapMode: Text.WordWrap
            text: "What Snitchwatch knows right now. Open a page for the detail."
        }

        StatusRow {
            key: "transport"
            heading: "Background service connection"
            stateWord: page.transport[0]
            detail: page.transport[1]
        }
        StatusRow {
            key: "daemon"
            heading: "opensnitchd (firewall daemon)"
            stateWord: page.daemon[0]
            detail: page.daemon[1]
            note: page.daemonNote()
            linkText: "Open Daemon Health"
            linkKey: "daemonHealth"
            onOpenRequested: key => page.openPage(key)
        }
        StatusRow {
            key: "monitor"
            heading: "Process monitor"
            stateWord: page.monitor[0]
            detail: page.monitor[1]
        }
        StatusRow {
            key: "history"
            heading: "Connection history"
            stateWord: "See page"
            detail: "Recording state and coverage gaps are shown on the Connection History page, not here."
            linkText: "Open Connection History"
            linkKey: "history"
            onOpenRequested: key => page.openPage(key)
        }
        StatusRow {
            key: "blocklists"
            heading: "Blocklists"
            stateWord: page.blocklistsState[0]
            detail: page.blocklistsState[1]
            linkText: "Open Blocklists"
            linkKey: "blocklists"
            onOpenRequested: key => page.openPage(key)
        }
        GuardedButton {
            objectName: "openSupportBundle"
            text: "Create support bundle…"
            onClicked: bundleSheet.open()
        }

    }
}
