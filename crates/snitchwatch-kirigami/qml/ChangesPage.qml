import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ScrollablePage {
    id: page
    title: "What's Changed"
    objectName: "changesPage"
    // Owned by the window so repeated visits reuse the History feed.
    required property QtObject history
    required property bool bridgeConnected
    property bool routeActive: true
    signal historyRequested()
    signal draftRequested(string prefillJson)

    ChangesController { id: comparison }

    readonly property var status: history.statusJson ? JSON.parse(history.statusJson) : null
    readonly property bool canCompare: Boolean(bridgeConnected && history.available && status && status.enabled === true)
    readonly property var report: canCompare && comparison.done && comparison.reportJson
        ? JSON.parse(comparison.reportJson) : null
    property bool ready: false
    property bool active: false
    property bool scanning: false
    property string scanGeneration: ""
    property string message: ""
    property int expandedIndex: -1
    property var reviewed: ({})

    function clearComparison() {
        scanning = false;
        scanGeneration = "";
        message = "";
        expandedIndex = -1;
        reviewed = ({});
        comparison.reset();
    }

    function begin() {
        history.poll();
        if (!active || !canCompare || history.busy || scanning)
            return;
        clearComparison();
        comparison.begin(period.currentValue);
        if (comparison.errorText) {
            message = comparison.errorText;
            return;
        }
        scanGeneration = status.generation;
        scanning = true;
        // Refresh from the newest page for every run, including after a
        // prior comparison has paged to the older window.
        history.refresh();
        if (!history.busy)
            stopWithError(history.notice || "Could not refresh Connection History.");
    }

    function scheduleAdvance() {
        // History emits property notifications while handling a Rust
        // reply. Enter its invokables only after that handler unwinds.
        if (scanning)
            Qt.callLater(page.advance);
    }

    function advance() {
        if (!active || !scanning || !canCompare || history.busy)
            return;
        if (!history.pageJson) {
            stopWithError(history.notice || "History stopped before the comparison was complete.");
            return;
        }
        comparison.ingest(history.pageJson);
        if (comparison.errorText) {
            stopWithError(comparison.errorText);
        } else if (comparison.done) {
            scanning = false;
        } else if (!history.canOlder || !history.older()) {
            stopWithError(history.notice || "Could not read the next history page.");
        }
    }

    function stopWithError(text) {
        clearComparison();
        message = text;
    }

    function toggleReviewed(index) {
        const next = Object.assign({}, reviewed);
        next[index] = !next[index];
        reviewed = next;
    }

    function kindLabel(kind) {
        switch (kind) {
        case "app": return "New application";
        case "destination": return "New destination";
        case "port": return "New port";
        case "denial": return "Repeated denials";
        default: return "Change";
        }
    }

    function eventLabel(event) {
        const host = event.dst_host || event.dst_ip || "Unknown destination";
        const port = event.dst_port ? " · Port " + event.dst_port : "";
        return host + port + (event.protocol ? " · " + event.protocol : "");
    }

    function syncLifecycle() {
        if (!ready || active === routeActive)
            return;
        active = routeActive;
        if (active) {
            history.start();
        } else {
            clearComparison();
            history.suspend();
        }
    }

    Component.onCompleted: {
        ready = true;
        syncLifecycle();
    }
    Component.onDestruction: {
        if (active)
            history.suspend();
    }
    onRouteActiveChanged: syncLifecycle()
    onCanCompareChanged: if (!canCompare) clearComparison()
    onStatusChanged: if (scanGeneration && (!status || status.generation !== scanGeneration)) clearComparison()

    Connections {
        target: page.history
        function onBusyChanged() { page.scheduleAdvance(); }
        function onPageJsonChanged() { page.scheduleAdvance(); }
    }
    Timer {
        interval: 500
        running: page.active
        repeat: true
        onTriggered: page.history.poll()
    }

    ColumnLayout {
        spacing: Kirigami.Units.largeSpacing

        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: "Review an activity digest for the selected period and compare it with the preceding period of the same length."
        }
        Controls.Label {
            Layout.fillWidth: true
            visible: !page.canCompare
            wrapMode: Text.WordWrap
            text: !page.bridgeConnected || !page.history.available
                ? "Connection History is unavailable on the current bridge."
                : !page.status ? "Checking whether history recording is enabled…"
                               : "History recording is off. Enable it in Connection History to compare activity."
        }
        Controls.Button {
            objectName: "changesOpenHistory"
            visible: !page.canCompare
            text: "Open Connection History"
            onClicked: page.historyRequested()
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: !page.status && page.history.notice.length > 0
            textFormat: Text.PlainText
            wrapMode: Text.WordWrap
            text: page.history.notice
        }
        Controls.Button {
            visible: page.bridgeConnected && page.history.available && !page.status && !page.history.busy
            text: "Retry history status"
            onClicked: page.history.refresh()
        }
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: Boolean(page.canCompare && page.status.recording === false)
            type: Kirigami.MessageType.Warning
            text: "The bridge is not recording. This comparison uses the history already stored."
        }

        Flow {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            visible: page.canCompare

            Controls.ComboBox {
                id: period
                objectName: "changesPeriod"
                Accessible.name: "Comparison period"
                enabled: !page.scanning
                textRole: "label"
                valueRole: "days"
                model: [{label: "Last 24 hours", days: 1}, {label: "Last 7 days", days: 7},
                        {label: "Last 30 days", days: 30}]
                onActivated: page.clearComparison()
            }
            Controls.Button {
                objectName: "changesCompare"
                text: page.report ? "Refresh comparison" : "Compare periods"
                enabled: page.canCompare && !page.scanning && !page.history.busy
                onClicked: page.begin()
            }
        }
        Controls.BusyIndicator {
            visible: page.scanning
            running: visible
            Accessible.name: "Reading stored connections"
        }
        Controls.Label {
            Layout.fillWidth: true
            visible: page.scanning || page.message.length > 0
            wrapMode: Text.WordWrap
            textFormat: Text.PlainText
            text: page.scanning ? "Records checked: " + comparison.scanned : page.message
        }

        ActivityDigest {
            Layout.fillWidth: true
            summary: page.report ? page.report.digest : null
        }

        Kirigami.Heading {
            Layout.fillWidth: true
            level: 2
            visible: Boolean(page.report)
            textFormat: Text.PlainText
            text: page.report ? page.report.recentCount + " recent · " + page.report.baselineCount + " preceding" : ""
        }
        Repeater {
            model: page.report ? page.report.warnings : []
            delegate: Controls.Label {
                required property string modelData
                Layout.fillWidth: true
                textFormat: Text.PlainText
                wrapMode: Text.WordWrap
                text: modelData
            }
        }
        Controls.Label {
            Layout.fillWidth: true
            visible: Boolean(page.report && page.report.findings.length === 0)
            wrapMode: Text.WordWrap
            text: page.report && (!page.report.baselineUsable || page.report.recentCount === 0)
                ? "There are not enough stored records in both periods to compare changes."
                : "No findings in the records compared. Check the coverage notes above."
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: Boolean(page.report && page.report.findings.length > 0)
            wrapMode: Text.WordWrap
            text: "Review marks last until you refresh or leave this page."
        }
        Repeater {
            model: page.report ? page.report.findings : []
            delegate: Controls.Frame {
                id: finding
                required property var modelData
                required property int index
                readonly property bool expanded: page.expandedIndex === index
                Layout.fillWidth: true

                ColumnLayout {
                    width: parent.width
                    spacing: Kirigami.Units.smallSpacing

                    Kirigami.Heading {
                        Layout.fillWidth: true
                        level: 3
                        textFormat: Text.PlainText
                        text: page.kindLabel(finding.modelData.kind)
                    }
                    Controls.Label {
                        Layout.fillWidth: true
                        wrapMode: Text.Wrap
                        textFormat: Text.PlainText
                        text: [finding.modelData.app, finding.modelData.value]
                            .filter((value, index, values) => value && values.indexOf(value) === index)
                            .join(" · ")
                    }
                    Controls.Label {
                        textFormat: Text.PlainText
                        Layout.fillWidth: true
                        wrapMode: Text.WordWrap
                        text: (finding.modelData.kind === "denial" ? "Recorded denials: " : "Recent records: ")
                            + finding.modelData.count
                    }
                    Flow {
                        Layout.fillWidth: true
                        spacing: Kirigami.Units.smallSpacing
                        Controls.Button {
                            objectName: "changesSamples"
                            visible: finding.modelData.events.length > 0
                            text: finding.expanded ? "Hide sample connections" : "Show sample connections"
                            onClicked: page.expandedIndex = finding.expanded ? -1 : finding.index
                        }
                        Controls.CheckBox {
                            objectName: "changesReviewed"
                            text: "Reviewed"
                            checked: page.reviewed[finding.index] === true
                            onClicked: page.toggleReviewed(finding.index)
                        }
                    }

                    Controls.Label {
                        Layout.fillWidth: true
                        visible: finding.expanded
                        wrapMode: Text.WordWrap
                        text: "A draft opens the rule editor with the app and destination. Protocol is shown for context only. Review the match conditions before saving."
                    }
                    Repeater {
                        model: finding.expanded ? finding.modelData.events : []
                        delegate: ColumnLayout {
                            id: sample
                            required property int index
                            required property var modelData
                            // Keep only the local button eligibility in the UI.
                            readonly property bool canDraft: Boolean(page.report
                                && comparison.prefill(finding.index, index) !== "")
                            Layout.fillWidth: true

                            Controls.Label {
                                Layout.fillWidth: true
                                textFormat: Text.PlainText
                                wrapMode: Text.Wrap
                                text: page.eventLabel(sample.modelData)
                            }
                            Controls.Label {
                                Layout.fillWidth: true
                                textFormat: Text.PlainText
                                wrapMode: Text.Wrap
                                text: [new Date(sample.modelData.ts_ms).toLocaleString(),
                                    sample.modelData.process_path, sample.modelData.action,
                                    sample.modelData.rule_name,
                                    sample.modelData.repeat_count > 1 ? sample.modelData.repeat_count + " occurrences" : ""]
                                    .filter(value => value).join(" · ")
                            }
                            Controls.Button {
                                objectName: "changesDraft"
                                text: "Draft a rule…"
                                visible: sample.canDraft
                                onClicked: {
                                    const prefill = page.report ? comparison.prefill(finding.index, sample.index) : "";
                                    if (prefill)
                                        page.draftRequested(prefill);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
