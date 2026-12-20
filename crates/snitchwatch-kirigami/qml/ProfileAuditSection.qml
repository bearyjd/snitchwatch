import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

ColumnLayout {
    id: section
    objectName: "profileAuditSection"
    property var model
    property bool expanded: false
    readonly property alias confirmationDialog: confirmation
    property double now: Date.now()
    readonly property var audit: model && model.auditJson ? JSON.parse(model.auditJson) : ({})
    readonly property var settings: audit.settings || null
    readonly property bool live: visible && !audit.demo && !!audit.session
    readonly property string locationDisclosure: "Even with network names off, an automatic switch names the profile that matched. A profile tied to a place can show when the computer was there."
    spacing: Kirigami.Units.smallSpacing
    visible: audit.available === true

    onExpandedChanged: if (model) model.setAuditOpen(expanded)
    Component.onDestruction: if (expanded && model) model.setAuditOpen(false)
    onAuditChanged: if (confirmation && confirmation.visible && confirmation.session !== audit.session) confirmation.close()

    function request(action) {
        if (live) model.requestAudit(action, audit.session);
    }

    function confirm(action) {
        if (!live || audit.busy) return;
        confirmation.operation = action;
        confirmation.session = audit.session;
        confirmation.open();
    }

    function actor(uid) {
        if (uid === null || uid === undefined) return "manual";
        return uid === audit.localUid ? "you (uid " + uid + ")" : "uid " + uid;
    }

    function description(row) {
        const from = row.from ? row.from.name : "none";
        const to = row.to ? row.to.name : "none";
        let text;
        switch (row.kind) {
        case "startup":
            text = row.to ? "Snitchwatch started. " + to + " was active." : "Snitchwatch started. No profile was active.";
            break;
        case "manualChoiceCleared":
            text = "Manual choice released: moved to another network";
            break;
        case "enforced": {
            if (!row.enforcement) return "Profile rule installation checked";
            const counts = row.enforcement;
            const name = row.to ? row.to.name + " · " : "";
            return name + counts.installed + " installed, " + counts.notEnforced + " not installed, "
                + counts.pending + " pending" + (counts.reasonSample ? ". " + counts.reasonSample : "");
        }
        case "cleared":
            return "Profile history cleared by " + (row.actorUid === null ? "a local request" : actor(row.actorUid));
        case "activated":
        case "deactivated":
            text = from + " → " + to + ": ";
            text += row.trigger === "network" ? "automatic" :
                row.trigger === "profileDeleted" ? "profile deleted by " +
                    (row.actorUid === null ? "a local request" : actor(row.actorUid)) : actor(row.actorUid);
            break;
        default:
            return "Profile history update";
        }
        if (settings && settings.enabled && row.network)
            text += ", network “" + row.network + "”";
        return text;
    }

    function relativeTime(ms) {
        const seconds = Math.max(0, Math.floor((now - ms) / 1000));
        if (seconds < 60) return "Just now";
        const unit = seconds < 3600 ? "minute" : seconds < 86400 ? "hour" : "day";
        const count = Math.floor(seconds / (unit === "minute" ? 60 : unit === "hour" ? 3600 : 86400));
        return count + " " + unit + (count === 1 ? "" : "s") + " ago";
    }

    Timer {
        interval: 1000
        repeat: true
        running: section.visible && section.expanded
        onTriggered: {
            section.now = Date.now();
            section.model.tickAudit();
        }
    }

    Controls.Button {
        objectName: "profileAuditToggle"
        text: "Recent changes"
        icon.name: section.expanded ? "go-down" : "go-next"
        Accessible.description: section.expanded ? "Collapse profile history" : "Expand profile history"
        onClicked: section.expanded = !section.expanded
    }

    ColumnLayout {
        objectName: "profileAuditBody"
        visible: section.expanded
        Layout.fillWidth: true
        spacing: Kirigami.Units.smallSpacing

        Controls.Label {
            Layout.fillWidth: true
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            text: "Snitchwatch keeps up to " + (section.audit.recordLimit || 200) + " changes for up to "
                + (section.audit.ageDays || 90) + " days in the bridge’s private state directory when storage is available. "
                + "Network names are off by default. " + section.locationDisclosure
        }

        Controls.Label {
            objectName: "profileAuditStorage"
            visible: section.audit.persistent === false
            Layout.fillWidth: true
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            text: "Profile history is kept in memory only."
                + (section.audit.reason ? " " + section.audit.reason + "." : "")
        }

        RowLayout {
            Layout.fillWidth: true
            Controls.Switch {
                id: recording
                objectName: "profileAuditNetworkSwitch"
                text: "Record network names"
                checked: !!section.settings && section.settings.enabled
                enabled: section.live && !section.audit.busy && !!section.settings
                onClicked: {
                    const enable = checked;
                    checked = Qt.binding(function () { return !!section.settings && section.settings.enabled; });
                    section.confirm(enable ? "enable" : "disable");
                }
            }
            Item { Layout.fillWidth: true }
            Controls.Button {
                objectName: "profileAuditRefresh"
                text: "Refresh"
                icon.name: "view-refresh"
                enabled: section.live && !section.audit.busy
                onClicked: section.request("refresh")
            }
        }

        Controls.Label {
            objectName: "profileAuditConsentActor"
            Layout.fillWidth: true
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            visible: !section.settings || !!section.settings.enabled
            text: !section.settings ? "Network recording status is unavailable."
                : section.settings.consent && section.settings.consent.acceptedByUid !== null
                ? "Network names turned on by uid " + section.settings.consent.acceptedByUid + "."
                : "Network name recording is on."
        }

        Controls.Label {
            objectName: "profileAuditNotice"
            Layout.fillWidth: true
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            visible: text.length > 0
            text: section.audit.notice || ""
        }

        Controls.Label {
            objectName: "profileAuditDropped"
            Layout.fillWidth: true
            text: "Some changes were not recorded."
            visible: section.audit.dropped === true
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: section.audit.busy || (section.audit.persistent !== null && section.audit.persistent !== undefined
                && (!section.audit.rows || section.audit.rows.length === 0))
            text: section.audit.busy ? "Waiting for the bridge…" : "No recent profile changes."
        }

        Repeater {
            model: section.audit.rows || []
            delegate: ColumnLayout {
                required property var modelData
                objectName: "profileAuditRow"
                Layout.fillWidth: true
                spacing: 0
                Kirigami.Separator { Layout.fillWidth: true }
                Controls.Label {
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: section.description(modelData)
                }
                Controls.Label {
                    objectName: "profileAuditTime"
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    font: Kirigami.Theme.smallFont
                    text: section.relativeTime(modelData.atMs) + " · "
                        + Qt.formatDateTime(new Date(modelData.atMs), "yyyy-MM-dd HH:mm:ss")
                }
                Controls.Label {
                    Layout.fillWidth: true
                    visible: (modelData.droppedBefore || 0) > 0
                    text: "Some changes were not recorded."
                }
            }
        }

        Flow {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            Controls.Button {
                objectName: "profileAuditOlder"
                text: "Load older changes"
                visible: section.audit.older === true
                enabled: section.live && !section.audit.busy
                onClicked: section.request("older")
            }
            Controls.Button {
                objectName: "profileAuditClear"
                text: "Clear history"
                icon.name: "edit-delete"
                enabled: section.live && !section.audit.busy
                onClicked: section.confirm("clear")
            }
            Controls.Button {
                objectName: "profileAuditEraseRetry"
                text: "Retry erasing saved network names"
                visible: section.audit.eraseRetry === true
                enabled: section.live && !section.audit.busy
                onClicked: section.confirm("disable")
            }
        }
    }

    Kirigami.PromptDialog {
        id: confirmation
        objectName: "profileAuditConfirm"
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        // Disable Kirigami's animated position binding. Popup anchors center
        // the dialog while its contents and opacity change.
        x: 0
        y: 0
        property string operation
        property string session
        title: operation === "clear" ? "Clear profile history?"
            : operation === "enable" ? "Record network names?" : "Turn off network name recording?"
        subtitle: operation === "clear"
            ? "This removes saved profile history, including records written by a newer bridge. Snitchwatch keeps a new entry showing who cleared it."
            : operation === "enable"
            ? "Network names show where the computer has been. Every user of this computer who can open Snitchwatch can read them. Switching this off erases the saved names. " + section.locationDisclosure
            : "This stops recording network names and erases saved names. If the bridge owns a history file it cannot read, the bridge replaces it, removing its saved history."
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                objectName: "profileAuditConfirmAction"
                text: confirmation.operation === "clear" ? "Clear history"
                    : confirmation.operation === "enable" ? "Record network names" : "Turn off and erase"
                enabled: section.live && !section.audit.busy && confirmation.session === section.audit.session
                onTriggered: {
                    section.model.requestAudit(confirmation.operation, confirmation.session);
                    confirmation.close();
                }
            }
        ]
    }
}
