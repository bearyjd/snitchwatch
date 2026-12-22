import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

SizedOverlaySheet {
    id: sheet
    objectName: "ruleHealthSheet"
    title: "Rule Health Inspector"
    required property QtObject host
    readonly property var model: host.model
    readonly property var analysisInfo: host.analysisInfo
    readonly property bool listed: !!model && model.listed
    readonly property bool analyzing: Boolean(analysisInfo && analysisInfo.state === "running")
    readonly property bool ready: Boolean(visible && listed && analysisInfo && analysisInfo.state === "done")
    readonly property var report: ready ? snapshot : null
    property var snapshot: null
    property string snapshotJson: ""
    property string jumpTarget: ""
    property string selectedCategory: "all"
    signal ruleRequested(string name)

    readonly property var categories: [
        { label: "All findings", key: "all" },
        { label: "Opposing actions", key: "conflict" },
        { label: "Duplicates", key: "duplicate" },
        { label: "Broad allowances", key: "broad" },
        { label: "Shadowed rules", key: "shadow" },
        { label: "Unused rules", key: "unused" }
    ]
    readonly property var filteredFindings: report
        ? report.findings.filter(item => selectedCategory === "all" || item.kind === selectedCategory)
        : []

    function identityStatus(identity) {
        switch (identity?.state) {
        case "recorded":
            return "Recorded a baseline for " + identity.recorded + " executable paths in this bridge connection.";
        case "noIdentities":
            return "No reliable executable identities were available to record. Any earlier baseline was kept.";
        case "baselineBudgetExhausted":
            return "The bridge has reached its executable baseline limit. Try again after another baseline session ends.";
        case "noBaseline":
            return "Record an executable baseline in this bridge connection before comparing.";
        case "directoryChanged":
            return "The host directory identity changed. Record a new baseline to compare future checks.";
        case "compared":
            return "Compared " + identity.compared + " of " + identity.recorded + " baseline paths. "
                + identity.changes.length + " had file identity or metadata differences. Other paths remain unknown.";
        default:
            return "";
        }
    }

    function clearReport() {
        snapshotJson = "";
        snapshot = null;
    }

    function refreshReport() {
        if (!ready)
            return;
        const text = model.healthJson();
        if (text !== snapshotJson) {
            snapshotJson = text;
            snapshot = text ? JSON.parse(text) : null;
        }
    }

    function queueRefresh() {
        if (ready)
            Qt.callLater(sheet.refreshReport);
    }

    function rerun() {
        clearReport();
        if (model && !analyzing)
            model.analyze();
    }

    function jumpTo(name) {
        if (!report || !name)
            return;
        jumpTarget = name;
        close();
    }

    function findingLabel(kind) {
        return (categories.find(category => category.key === kind) || categories[0]).label;
    }

    function ruleLabel(rule) {
        if (rule.display && rule.identity && rule.display !== rule.identity)
            return rule.display + " (" + rule.identity + ")";
        return rule.display || rule.identity || "Unnamed rule";
    }

    onReadyChanged: {
        if (!ready)
            clearReport();
        else
            queueRefresh();
    }
    onOpened: queueRefresh()
    onClosed: {
        executableEvidence.clearExecutableEvidence();
        executableEvidence.statusText = "";
        clearReport();
        const name = jumpTarget;
        jumpTarget = "";
        const modelAtClose = model;
        const analysisAtClose = analysisInfo;
        if (name && listed && analysisAtClose?.state === "done") {
            Qt.callLater(() => {
                if (!sheet.visible && sheet.listed && sheet.model === modelAtClose
                    && sheet.analysisInfo === analysisAtClose)
                    sheet.ruleRequested(name);
            });
        }
    }

    Connections {
        target: sheet.model
        function onAnalysisJsonChanged() { sheet.queueRefresh(); }
        function onHitsInfoJsonChanged() { sheet.queueRefresh(); }
        function onDataChanged() { sheet.queueRefresh(); }
        function onModelReset() {
            executableEvidence.clearExecutableEvidence();
            sheet.jumpTarget = "";
            sheet.clearReport();
            sheet.queueRefresh();
        }
    }

    Timer {
        interval: 60000
        repeat: true
        running: sheet.ready
        onTriggered: sheet.queueRefresh()
    }

    RulesIoController {
        id: executableEvidence
        Component.onCompleted: startBridgeFeed()
    }

    Timer {
        interval: 500
        repeat: true
        running: executableEvidence.busy
        onTriggered: executableEvidence.poll()
    }

    RulesInsightsText {
        id: wording
        unusedWindowMs: sheet.host.hitsInfo?.unusedWindowMs || 14 * 86400000
    }

    ListView {
        id: findings
        objectName: "healthFindings"
        Layout.preferredWidth: sheet.preferredWidth
        clip: true
        spacing: Kirigami.Units.smallSpacing
        activeFocusOnTab: true
        keyNavigationEnabled: true
        Accessible.name: "Rule health findings"
        model: sheet.filteredFindings
        highlight: Rectangle {
            color: Kirigami.Theme.highlightColor
            opacity: findings.activeFocus ? 0.16 : 0
        }

        header: ColumnLayout {
            width: findings.width
            spacing: Kirigami.Units.smallSpacing

            Controls.Label {
                Layout.fillWidth: true
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                text: "Review rule interactions and usage evidence. The inspector does not change rules or predict the firewall’s final decision."
            }
            Controls.Button {
                objectName: "healthCheckExecutables"
                enabled: sheet.listed && !executableEvidence.busy
                text: "Check host executable paths"
                onClicked: executableEvidence.checkExecutables()
            }
            Flow {
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing
                Controls.Button {
                    objectName: "healthRecordExecutableBaseline"
                    enabled: sheet.listed && !executableEvidence.busy
                    text: "Record executable baseline"
                    onClicked: executableEvidence.recordExecutableBaseline()
                }
                Controls.Button {
                    objectName: "healthCompareExecutableBaseline"
                    enabled: sheet.listed && !executableEvidence.busy
                    text: "Compare with baseline"
                    onClicked: executableEvidence.compareExecutableBaseline()
                }
            }
            Controls.Label {
                Layout.fillWidth: true
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                text: "The executable baseline lasts until the bridge disconnects. File identity and metadata changes cannot tell whether an app was updated."
            }
            Controls.Label {
                objectName: "healthExecutableStatus"
                Layout.fillWidth: true
                visible: text.length > 0
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                text: executableEvidence.statusText
            }
            ColumnLayout {
                id: hostPaths
                Layout.fillWidth: true
                readonly property var evidence: executableEvidence.executableEvidenceJson
                    ? JSON.parse(executableEvidence.executableEvidenceJson) : null
                visible: evidence !== null
                Controls.Label {
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: hostPaths.evidence
                        ? "Resolved " + hostPaths.evidence.checked + " of " + hostPaths.evidence.eligible
                          + " rules with eligible exact paths in the system bridge’s /usr/bin. Other paths are unknown. Container and sandbox paths may differ."
                        : ""
                }
                Controls.Label {
                    objectName: "healthExecutableIdentityStatus"
                    Layout.fillWidth: true
                    visible: text.length > 0
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: sheet.identityStatus(hostPaths.evidence?.identity)
                }
                Repeater {
                    model: hostPaths.evidence?.identity?.changes || []
                    delegate: Controls.Label {
                        required property var modelData
                        objectName: "healthExecutableIdentityChange"
                        Layout.fillWidth: true
                        textFormat: Text.PlainText
                        wrapMode: Text.WrapAnywhere
                        text: modelData.path + (modelData.kind === "differentFile"
                            ? " — file identity changed" : " — file metadata changed")
                    }
                }
                Repeater {
                    model: hostPaths.evidence?.missing || []
                    delegate: Controls.Label {
                        required property var modelData
                        Layout.fillWidth: true
                        textFormat: Text.PlainText
                        wrapMode: Text.WrapAnywhere
                        text: modelData.rule + " — missing from the system bridge’s /usr/bin (" + modelData.path + ")"
                    }
                }
            }
            Flow {
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing

                Controls.Button {
                    objectName: "healthRerun"
                    text: "Analyze again"
                    enabled: sheet.listed && !sheet.analyzing
                    onClicked: sheet.rerun()
                }
                Controls.ComboBox {
                    id: category
                    objectName: "healthFilter"
                    Accessible.name: "Finding category"
                    model: sheet.categories
                    textRole: "label"
                    valueRole: "key"
                    enabled: Boolean(sheet.report)
                    onCurrentValueChanged: {
                        sheet.selectedCategory = currentValue || "all";
                        Qt.callLater(() => findings.positionViewAtBeginning());
                    }
                }
            }
            Controls.Label {
                objectName: "healthStatus"
                Layout.fillWidth: true
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                text: {
                    if (!sheet.listed)
                        return "The current firewall rules list is unavailable.";
                    if (sheet.analyzing)
                        return wording.analysisText(sheet.analysisInfo);
                    if (sheet.analysisInfo?.state === "stale")
                        return "The rules changed. Choose Analyze again to review the current list.";
                    if (sheet.analysisInfo?.state === "tooMany")
                        return wording.analysisText(sheet.analysisInfo);
                    if (!sheet.report)
                        return "Findings are not available yet.";
                    if (sheet.report.total === 0)
                        return "No findings from the checks that could run.";
                    const count = sheet.filteredFindings.length;
                    const shown = count === 0 ? "No displayed findings in this category."
                                             : "Showing " + count + (count === 1 ? " finding." : " findings.");
                    return shown + (sheet.report.limited
                        ? " The list is limited. Analysis found " + sheet.report.total + " in total." : "");
                }
            }
            Controls.Label {
                Layout.fillWidth: true
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                text: "A rule appears unused only after at least " + wording.unusedDays
                    + " days of trustworthy, persistent zero-hit counts. Missing counts, gaps, or rules that do not log can prevent a finding."
            }
            Controls.Label {
                Layout.fillWidth: true
                visible: text.length > 0
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                text: sheet.host.hitsInfo?.available
                    ? wording.hitsSummaryText(sheet.host.hitsInfo)
                    : "Rule hit reporting is unavailable. Unused rules cannot be assessed."
            }
            Controls.Label {
                Layout.fillWidth: true
                visible: text.length > 0
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                text: wording.hitsStorageText(sheet.host.hitsInfo)
            }
        }

        delegate: ColumnLayout {
            id: finding
            required property var modelData
            width: findings.width
            spacing: Kirigami.Units.smallSpacing

            Kirigami.Separator { Layout.fillWidth: true }
            Controls.Label {
                Layout.fillWidth: true
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                font.bold: true
                text: sheet.findingLabel(finding.modelData.kind) + (finding.modelData.possible ? " · Possible" : "")
            }
            Controls.Label {
                objectName: "healthFindingName"
                Layout.fillWidth: true
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                text: sheet.ruleLabel(finding.modelData) + (finding.modelData.action ? " · " + finding.modelData.action : "")
            }
            Controls.Label {
                objectName: "healthFindingReason"
                Layout.fillWidth: true
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                text: finding.modelData.reason
            }
            Controls.Button {
                objectName: "healthPrimaryRule"
                text: "Show rule"
                Accessible.name: "Show rule " + sheet.ruleLabel(finding.modelData)
                onClicked: sheet.jumpTo(finding.modelData.name)
            }
            Repeater {
                model: finding.modelData.related
                delegate: ColumnLayout {
                    id: related
                    required property var modelData
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.smallSpacing

                    Controls.Label {
                        Layout.fillWidth: true
                        textFormat: Text.PlainText
                        wrapMode: Text.Wrap
                        text: sheet.ruleLabel(related.modelData) + (related.modelData.action ? " · " + related.modelData.action : "")
                    }
                    Controls.Button {
                        objectName: "healthRelatedRule"
                        text: "Show related rule"
                        Accessible.name: "Show related rule " + sheet.ruleLabel(related.modelData)
                        onClicked: sheet.jumpTo(related.modelData.name)
                    }
                }
            }
        }
    }
}
