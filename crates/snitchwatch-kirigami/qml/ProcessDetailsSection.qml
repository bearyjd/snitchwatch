import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami

ColumnLayout {
    id: section
    objectName: "processDetailsSection"
    property var controller
    property string rowId
    property bool fresh: false
    property bool expanded: false

    // A result can be delivered while the inspector is switching rows. Never
    // render it unless this panel still owns the matching selection.
    readonly property var details: {
        if (!visible || !expanded || controller.detailsRow !== rowId
                || controller.detailsJson.length === 0) {
            return null;
        }
        try {
            return JSON.parse(controller.detailsJson);
        } catch (e) {
            return null;
        }
    }
    readonly property string withheldText: {
        if (!details)
            return "";
        const withheld = details.withheld || [];
        if (withheld.includes("args:unknownPeer"))
            return "The service could not identify this desktop user.";
        if (withheld.includes("args:otherUser"))
            return "This connection belongs to another user.";
        if (withheld.includes("args:redactionFailed"))
            return "The command line was withheld because redaction failed.";
        return "";
    }
    visible: Boolean(controller && controller.available && controller.enabled && controller.settingsKnown
        && fresh && rowId !== "")
    onRowIdChanged: expanded = false
    onVisibleChanged: if (!visible) expanded = false

    GuardedButton {
        objectName: "processDetailsDisclosure"
        Layout.fillWidth: true
        text: "Process"
        checkable: true
        checked: section.expanded
        Accessible.name: section.expanded ? "Collapse process details" : "Expand process details"
        icon.name: section.expanded ? "arrow-down" : "arrow-right"
        onToggled: section.expanded = checked
    }

    Controls.Label {
        objectName: "processDetailsStatus"
        Layout.fillWidth: true
        visible: section.expanded && !section.details
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        text: !section.controller ? ""
            : section.controller.detailsBusy ? "Loading process details…"
            : section.controller.detailsNotice
    }

    ColumnLayout {
        Layout.fillWidth: true
        visible: section.expanded && section.details !== null
        spacing: Kirigami.Units.smallSpacing

        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            visible: section.withheldText !== ""
            text: section.withheldText
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: Boolean(section.details && (section.details.tree || []).length > 0)
            textFormat: Text.PlainText
            text: section.details && section.details.treeOrder === "selfFirst" ? "Started by" : "Reported process tree"
            font.bold: true
        }

        Repeater {
            model: section.details ? section.details.tree || [] : []
            delegate: Controls.Label {
                required property var modelData
                required property int index
                objectName: "processTreeEntry"
                Layout.fillWidth: true
                Layout.leftMargin: section.details && section.details.treeOrder === "selfFirst"
                    ? Math.min(index, 4) * Kirigami.Units.smallSpacing : 0
                textFormat: Text.PlainText
                wrapMode: Text.WrapAnywhere
                text: (modelData.path.split("/").pop() || modelData.path) + " · PID " + modelData.pid
                HoverTip { text: modelData.path }
                Accessible.description: modelData.path
            }
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: Boolean(section.details && section.details.treeTruncated)
            textFormat: Text.PlainText
            text: "Some process tree entries were omitted."
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: Boolean(section.details && section.details.args !== undefined)
            textFormat: Text.PlainText
            text: "Command line"
            font.bold: true
        }

        Repeater {
            model: section.details ? section.details.args || [] : []
            delegate: Controls.Label {
                required property string modelData
                objectName: "processArgument"
                Layout.fillWidth: true
                wrapMode: Text.WrapAnywhere
                textFormat: Text.PlainText
                font.family: "monospace"
                color: modelData.includes("[redacted]")
                    ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.textColor
                text: modelData
            }
        }

        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            visible: Boolean(section.details && section.details.args !== undefined)
            text: section.details
                ? section.details.redactions + " values hidden. Snitchwatch hides common secrets but cannot recognise every one."
                    + (section.details.argsTruncated ? " Long arguments were shortened." : "")
                    + (section.details.argsOmitted ? " " + section.details.argsOmitted + " arguments were omitted." : "")
                : ""
        }

        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            visible: Boolean(section.details && (section.details.withheld || []).some(reason => reason.endsWith(":notSent")))
            text: "The firewall service did not report all process fields."
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: Boolean(section.details && section.details.cwd !== undefined)
            textFormat: Text.PlainText
            font.bold: true
            text: "Working directory"
        }

        Controls.Label {
            objectName: "processWorkingDirectory"
            Layout.fillWidth: true
            visible: Boolean(section.details && section.details.cwd !== undefined)
            textFormat: Text.PlainText
            wrapMode: Text.WrapAnywhere
            text: section.details ? section.details.cwd || "" : ""
        }
    }
}
