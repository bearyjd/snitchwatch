import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ScrollablePage {
    id: page

    title: "Connection History"
    property bool textTraceTitle: true
    required property HistoryController controller
    property string liveFirewallJson: ""
    readonly property var status: controller.statusJson ? JSON.parse(controller.statusJson) : null
    readonly property var records: controller.pageJson ? JSON.parse(controller.pageJson) : null
    property int selectedIndex: -1
    readonly property int searchLimit: 8
    property bool searching: false
    property int checkedPages: 0
    property double timeFloor: 0
    property string searchResult: ""
    readonly property var selectedEvent: records && selectedIndex >= 0
        ? records.events[selectedIndex] : null

    // With historyFilterV1 the bridge has already filtered (HistorySearchBar);
    // without it these three fields and the time floor filter the loaded page.
    function matches(event) {
        if (controller.filterAvailable)
            return true;
        const app = appFilter.text.trim().toLowerCase();
        const destination = destinationFilter.text.trim().toLowerCase();
        const target = [event.dst_host, event.dst_ip, event.dst_port].join(" ").toLowerCase();
        return (!app || (event.process_path || "").toLowerCase().includes(app))
            && (!destination || target.includes(destination))
            && (verdictFilter.currentIndex === 0 || event.action === verdictFilter.currentValue)
            && (timeFloor === 0 || event.ts_ms >= timeFloor);
    }

    function resetSearch() {
        searching = false;
        checkedPages = 0;
        searchResult = "";
        selectedIndex = -1;
    }

    function searchOlder() {
        checkedPages = 0;
        searchResult = "";
        searching = controller.older();
    }

    function advanceSearch() {
        if (!searching || controller.busy)
            return;
        if (!records) {
            searching = false;
            searchResult = "Search stopped before all selected pages could be checked.";
            return;
        }
        checkedPages += 1;
        if (records.events.some(matches)) {
            searching = false;
            searchResult = "Match on this older page.";
        } else if (checkedPages >= searchLimit || !controller.canOlder) {
            searching = false;
            searchResult = "No match in the " + checkedPages + " older pages checked.";
        } else if (!controller.older()) {
            searching = false;
            searchResult = "Search stopped after checking " + checkedPages + " older pages.";
        }
    }

    function labelCoverage(kind) {
        switch (kind) {
        case "Recorded": return "Recording was running; no gap was reported";
        case "Gap": return "Gap reported";
        case "BeforeFloor": return "Earlier than the recorded or retained history";
        default: return "Coverage is unknown";
        }
    }

    // Plain-language text for a gap's wire cause (history `GAP_CAUSES`). Keep
    // every cause's wording here; an unknown future value is named, not hidden.
    function labelGapCause(cause) {
        switch (cause) {
        case "bridge-down": return "The Snitchwatch bridge was not running";
        case "daemon-disconnected": return "The firewall daemon was disconnected from the bridge";
        case "upstream-loss": return "The daemon reported dropped events";
        case "queue-overflow": return "Events arrived too fast to be recorded and some were dropped";
        case "admission-drop": return "Some events were not admitted to the recorder";
        case "write-failed": return "Some events could not be written to the history file";
        case "disabled": return "History recording was turned off";
        case "evicted": return "Older records were removed to stay within the history limits";
        case "clock-jump": return "The system clock jumped, so event times in this span may be unreliable";
        case "uncertain": return "A restart or crash left it not certain what was missed";
        default:
            return typeof cause === "string" && cause.length > 0
                ? "Unrecognised cause (" + cause + ")" : "Unknown cause";
        }
    }

    function coverageNotes(standing) {
        if (!standing)
            return "";
        const notes = ["History excludes traffic suppressed by no-log rules."];
        if (standing.stock_default_unobservable === "Yes")
            notes.push("The daemon may omit connections decided by its default action.");
        if (standing.no_gui_prompts === "Yes")
            notes.push("At least one prompt arrived without a GUI during this recording session.");
        if (standing.no_gui_prompts === "Unavailable" || standing.stock_default_unobservable === "Unavailable")
            notes.push("Current-session prompt or daemon reporting coverage is unavailable.");
        notes.push("Prompt coverage and reporting capabilities for earlier sessions may be unknown.");
        return notes.join(" ");
    }

    // The retention values the bridge accepts, never offered below the current
    // one: shortening needs eviction, which the bridge does not do yet.
    readonly property var retentionChoices: status
        ? [7, 30, 90].filter(days => days >= status.retentionDays).map(days => ({
            label: days + " days" + (days === status.retentionDays ? " (current)" : ""),
            value: days
        })) : []

    function sizeText(bytes) {
        if (!Number.isFinite(bytes))
            return "an unknown size";
        return bytes < 1048576 ? Math.max(1, Math.round(bytes / 1024)) + " KiB"
            : (bytes / 1048576).toFixed(1) + " MiB";
    }

    function clearText(preview) {
        if (!preview)
            return "";
        const count = Number(preview.count);
        const range = Number.isFinite(preview.fromMs) && Number.isFinite(preview.toMs)
            ? " recorded between " + when(preview.fromMs) + " and " + when(preview.toMs) : "";
        return "This removes " + count + (count === 1 ? " event" : " events") + range
            + ", about " + sizeText(preview.approxBytes) + " on disk. "
            + (preview.leftover ? "The count also includes remains of an earlier removal that are still on disk. " : "")
            + "Events recorded after this preview are kept. Recording and its settings stay as they are; "
            + "Delete history removes the store and turns recording off.";
    }

    function when(value) {
        return Number.isFinite(value) ? new Date(value).toLocaleString() : "Unknown time";
    }

    Component.onCompleted: controller.start()
    Component.onDestruction: controller.suspend()
    onRecordsChanged: selectedIndex = -1
    onStatusChanged: {
        if (!status) {
            resetSearch();
            consent.close();
            deleteDialog.close();
            clearDialog.close();
        }
    }

    Connections {
        target: page.controller
        function onAvailableChanged() {
            page.resetSearch();
            if (!page.controller.available) {
                consent.close();
                deleteDialog.close();
                clearDialog.close();
            }
        }
    }

    Timer {
        interval: 100
        repeat: true
        running: page.searching
        onTriggered: page.advanceSearch()
    }

    Timer {
        interval: 500
        repeat: true
        running: true
        onTriggered: page.controller.poll()
    }

    ColumnLayout {
        spacing: Kirigami.Units.largeSpacing

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            objectName: "historyUnavailable"
            visible: !page.controller.available
            text: "Connection history is unavailable on this bridge."
        }

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            objectName: "historyControlUnavailable"
            visible: page.controller.available && !page.controller.controlAvailable
            text: "Clearing history and changing its retention are unavailable: this bridge does not offer history controls."
        }

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.controller.notice !== ""
            text: page.controller.notice
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: page.status !== null
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: !page.status ? "" : (page.status.recording ? "Recording"
                : page.status.enabled ? "Enabled; the bridge is not recording" : "Recording off")
                + " · " + page.status.retentionDays + " days · " + page.status.budgetMib + " MiB"
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: Boolean(page.status && page.status.databasePath)
            wrapMode: Text.WrapAnywhere
            textFormat: Text.PlainText
            text: page.status ? "Database: " + (page.status.databasePath || "Unavailable") : ""
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: Boolean(page.status && page.status.health)
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: page.status && page.status.health ? "Storage: " + page.status.health : ""
        }

        Flow {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing

            GuardedButton {
                objectName: "historyRefresh"
                Accessible.name: "Refresh"
                text: "Refresh"
                enabled: !page.controller.busy
                onClicked: {
                    page.resetSearch();
                    if (page.controller.available)
                        page.controller.refresh();
                    else
                        page.controller.start();
                }
            }

            GuardedButton {
                objectName: "historyEnable"
                text: "Enable recording…"
                visible: Boolean(page.status && !page.status.enabled)
                enabled: !page.controller.busy && Boolean(page.status && page.status.databasePath)
                onClicked: consent.open()
            }

            GuardedButton {
                text: "Disable recording (keep history)"
                visible: Boolean(page.status && page.status.enabled)
                enabled: !page.controller.busy
                onClicked: page.controller.disable()
            }

            GuardedButton {
                objectName: "historyClear"
                text: "Clear history…"
                visible: page.controller.available && page.controller.controlAvailable
                enabled: !page.controller.busy && page.status !== null
                onClicked: page.controller.previewClear()
            }

            GuardedButton {
                text: "Delete history…"
                visible: page.controller.available
                enabled: !page.controller.busy && page.status !== null
                onClicked: page.controller.previewDelete()
            }
        }

        ColumnLayout {
            Layout.fillWidth: true
            // Settings exist only once consent is recorded; before that (or after a
            // delete) the bridge has nothing to adjust.
            visible: page.controller.available && page.controller.controlAvailable
                && Boolean(page.status && page.status.consent)

            RowLayout {
                Layout.fillWidth: true

                Controls.Label {
                    text: "Keep history for"
                    textFormat: Text.PlainText
                }

                Controls.ComboBox {
                    id: retention
                    objectName: "historyRetention"
                    Accessible.name: "Keep history for"
                    textRole: "label"
                    valueRole: "value"
                    model: page.retentionChoices
                    onModelChanged: currentIndex = 0
                }

                GuardedButton {
                    objectName: "historyRetentionApply"
                    text: "Apply"
                    enabled: !page.controller.busy && page.status !== null
                        && retention.currentIndex >= 0
                        && retention.currentValue > page.status.retentionDays
                    onClicked: page.controller.setRetention(retention.currentValue)
                }
            }

            Controls.Label {
                Layout.fillWidth: true
                objectName: "historyRetentionReduce"
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                visible: !page.controller.scopedAvailable
                text: "Shorter retention and time-range deletion are not available on this bridge."
            }
        }

        HistoryScopedControls {
            Layout.fillWidth: true
            controller: page.controller
            status: page.status
        }

        Controls.Label {
            Layout.fillWidth: true
            objectName: "historyFilterFallback"
            visible: page.controller.available && !page.controller.filterAvailable
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            color: Kirigami.Theme.disabledTextColor
            text: "This bridge cannot filter history by application, host, port, rule or time range itself, "
                + "so filtering is limited to the page already loaded. Searching all of history that way "
                + "needs a newer bridge."
        }

        HistorySearchBar {
            id: historySearchBar
            Layout.fillWidth: true
            controller: page.controller
            visible: page.controller.available && page.controller.filterAvailable && page.status !== null
        }

        SavedHistorySearches {
            Layout.fillWidth: true
            controller: page.controller
            searchBar: historySearchBar
            historyEnabled: Boolean(page.status && page.status.enabled)
        }

        ColumnLayout {
            Layout.fillWidth: true
            visible: page.records !== null || page.searching

            Controls.Label {
                visible: !page.controller.filterAvailable
                text: "Filter this page"
                textFormat: Text.PlainText
            }

            RowLayout {
                Layout.fillWidth: true
                visible: !page.controller.filterAvailable

                Controls.TextField {
                    id: appFilter
                    objectName: "historyAppFilter"
                    Layout.fillWidth: true
                    Accessible.name: "Application on this page"
                    placeholderText: "Application"
                    maximumLength: 256
                    onTextChanged: page.resetSearch()
                }

                Controls.TextField {
                    id: destinationFilter
                    objectName: "historyDestinationFilter"
                    Layout.fillWidth: true
                    Accessible.name: "Destination on this page"
                    placeholderText: "Destination"
                    maximumLength: 256
                    onTextChanged: page.resetSearch()
                }

                Controls.ComboBox {
                    id: verdictFilter
                    objectName: "historyVerdictFilter"
                    Accessible.name: "Verdict on this page"
                    textRole: "label"
                    valueRole: "value"
                    onActivated: page.resetSearch()
                    model: [
                        { label: "All verdicts", value: "" },
                        { label: "Allow", value: "allow" },
                        { label: "Deny", value: "deny" },
                        { label: "Blocklist", value: "blocklist" },
                        { label: "Default allow", value: "default-allow" },
                        { label: "Default deny", value: "default-deny" },
                        { label: "Unanswered", value: "pending-unanswered" }
                    ]
                }
            }

            Controls.ComboBox {
                objectName: "historyTimeFilter"
                visible: !page.controller.filterAvailable
                Accessible.name: "Time on this page"
                model: ["Any time", "Past hour", "Past day", "Past week"]
                onActivated: {
                    const durations = [0, 3600000, 86400000, 604800000];
                    page.timeFloor = currentIndex === 0 ? 0 : Date.now() - durations[currentIndex];
                    page.resetSearch();
                }
            }

            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                text: page.records ? "Page interval: " + page.when(page.records.window_lo_ms)
                    + " – " + page.when(page.records.window_hi_ms) : ""
            }

            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                text: page.records && page.records.partial
                    ? "Results cover only part of this interval."
                    : "Only traffic reported to the bridge can appear in history."
            }

            Repeater {
                model: page.records ? page.records.coverage : []
                delegate: Controls.Label {
                    required property var modelData
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    textFormat: Text.PlainText
                    text: page.labelCoverage(modelData.kind) + " · " + page.when(modelData.start_ms)
                        + " – " + page.when(modelData.end_ms)
                }
            }

            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                visible: Boolean(page.records && page.records.standing)
                text: page.coverageNotes(page.records ? page.records.standing : null)
            }

            Repeater {
                model: page.records ? page.records.gaps : []
                delegate: Controls.Label {
                    required property var modelData
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    textFormat: Text.PlainText
                    objectName: "historyGapRow"
                    text: "Coverage gap · " + page.labelGapCause(modelData.cause)
                        + " · " + page.when(modelData.start_ms) + " – " + page.when(modelData.end_ms)
                }
            }

            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                visible: Boolean(page.records && page.records.summary && page.records.summary.estimated_lost)
                text: visible ? "Estimated missing events: " + page.records.summary.estimated_lost : ""
            }

            Controls.Label {
                Layout.fillWidth: true
                objectName: "historyNoMatches"
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                // With a status line the controller has already said why.
                visible: Boolean(page.records && !page.records.events.some(page.matches)) && !historySearchBar.said
                text: "No matching recorded events on this page."
            }

            Repeater {
                model: page.records ? page.records.events : []
                delegate: Item {
                    required property var modelData
                    required property int index
                    Layout.fillWidth: true
                    implicitHeight: entry.implicitHeight
                    visible: page.matches(modelData)

                    GuardedButton {
                        id: entry
                        width: parent.width
                        enabled: !page.controller.busy
                        Accessible.name: (modelData.process_path || "Unknown application")
                            + ", " + modelData.action + ", " + (modelData.dst_host || modelData.dst_ip || "Unknown destination")
                        text: ""
                        onClicked: {
                            page.selectedIndex = index;
                            page.controller.evidence(index);
                        }

                        contentItem: Controls.Label {
                            wrapMode: Text.WrapAnywhere
                            textFormat: Text.PlainText
                            text: page.when(modelData.ts_ms) + " · " + modelData.action
                                + " · " + (modelData.process_path || "Unknown application")
                                + " → " + (modelData.dst_host || modelData.dst_ip || "Unknown destination")
                                + (modelData.answered_by === "gui" ? " · Answered in GUI (may be silent mode)" : "")
                        }
                    }
                }
            }

            HistoryRuleEvidence {
                Layout.fillWidth: true
                visible: Boolean(page.selectedEvent)
                event: page.selectedEvent
                firewallContext: page.liveFirewallJson
                evidence: page.controller.evidenceJson ? JSON.parse(page.controller.evidenceJson) : null
            }

            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                visible: page.searchResult !== ""
                text: page.searchResult
            }

            RowLayout {
                GuardedButton {
                    visible: !page.controller.filterAvailable
                    text: page.searching ? "Stop search" : "Find older match"
                    enabled: page.searching || (page.controller.canOlder && !page.controller.busy)
                    onClicked: {
                        if (page.searching) {
                            page.searching = false;
                            page.searchResult = "Search stopped.";
                        } else {
                            page.searchOlder();
                        }
                    }
                }

                GuardedButton {
                    text: "Newer"
                    enabled: page.controller.canNewer && !page.controller.busy && !page.searching
                    onClicked: page.controller.newer()
                }

                GuardedButton {
                    text: "Older"
                    enabled: page.controller.canOlder && !page.controller.busy && !page.searching
                    onClicked: page.controller.older()
                }
            }
        }
    }

    Controls.Dialog {
        id: consent
        objectName: "historyConsent"
        title: "Enable connection history?"
        modal: true
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(parent ? parent.width - 2 * Kirigami.Units.largeSpacing : 480, 650)
        height: Math.min(parent ? parent.height - 2 * Kirigami.Units.largeSpacing : 480, 440)

        contentItem: ColumnLayout {
            Controls.ScrollView {
                id: consentScroll
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                contentWidth: availableWidth
                Accessible.name: "Connection history storage disclosure"
                Controls.Label {
                    id: consentText
                    objectName: "historyConsentText"
                    width: consentScroll.availableWidth
                    wrapMode: Text.Wrap
                    textFormat: Text.PlainText
                    text: "The bridge stores connection times, raw application paths and destination hosts, "
                        + "IP addresses, ports, verdicts, prompt outcomes, rule snapshots, sessions and gaps. Raw paths and hosts can contain private information. "
                        + "Traffic the daemon does not report, including connections suppressed by no-log rules, "
                        + "cannot be recorded. Some rule conditions and list contents are not retained.\n\n"
                        + "The database is unencrypted and protected by file permissions. The bridge’s account "
                        + "and administrators can access it on disk. Authorized Snitchwatch GUI users can read it "
                        + "through the bridge. Exclude its parent directory from backups if you do not want "
                        + "backups to retain history.\n\n"
                        + "Database: " + (page.status ? (page.status.databasePath || "Unavailable") : "Unavailable")
                }
            }
            RowLayout {
                Layout.alignment: Qt.AlignRight
                GuardedButton {
                    text: "Cancel"
                    onClicked: consent.reject()
                }
                GuardedButton {
                    text: "Enable recording"
                    enabled: page.controller.available && !page.controller.busy && Boolean(page.status)
                    onClicked: {
                        consent.accept();
                        page.controller.enable();
                    }
                }
            }
        }
    }

    property var deletion: controller.deleteJson ? JSON.parse(controller.deleteJson) : null
    onDeletionChanged: {
        if (deletion)
            deleteDialog.open();
        else
            deleteDialog.close();
    }

    Controls.Dialog {
        id: deleteDialog
        title: "Delete connection history?"
        modal: true
        onRejected: page.controller.cancelDelete()
        footer: Controls.DialogButtonBox {
            GuardedButton {
                text: "Cancel"
                onClicked: deleteDialog.reject()
            }
            GuardedButton {
                text: "Delete history"
                enabled: page.controller.available && !page.controller.busy
                onClicked: {
                    deleteDialog.accept();
                    page.controller.confirmDelete();
                }
            }
        }

        Controls.Label {
            textFormat: Text.PlainText
            text: "Previewed rows: " + (page.deletion ? page.deletion.count : 0)
                + ". Deleting also turns recording off."
        }
    }

    property var clearing: controller.clearJson ? JSON.parse(controller.clearJson) : null
    onClearingChanged: {
        if (clearing)
            clearDialog.open();
        else
            clearDialog.close();
    }

    Controls.Dialog {
        id: clearDialog
        objectName: "historyClearDialog"
        title: "Clear connection history?"
        modal: true
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(parent ? parent.width - 2 * Kirigami.Units.largeSpacing : 480, 520)
        onRejected: page.controller.cancelClear()
        footer: Controls.DialogButtonBox {
            GuardedButton {
                objectName: "historyClearCancel"
                text: "Cancel"
                onClicked: clearDialog.reject()
            }
            GuardedButton {
                objectName: "historyClearConfirm"
                text: "Clear history"
                enabled: page.controller.available && page.controller.controlAvailable && !page.controller.busy
                onClicked: {
                    clearDialog.accept();
                    page.controller.confirmClear();
                }
            }
        }

        Controls.Label {
            objectName: "historyClearText"
            width: parent.width
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: page.clearText(page.clearing)
        }
    }
}
