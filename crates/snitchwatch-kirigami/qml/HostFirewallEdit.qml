import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

ColumnLayout {
    id: editor
    required property FirewallController controller
    required property string zoneName
    required property bool liveAvailable
    required property bool savedAvailable
    visible: zoneName.length > 0

    readonly property var preview: controller.previewJson ? JSON.parse(controller.previewJson) : null
    readonly property bool reviewing: preview !== null

    property bool ready: false
    Component.onCompleted: ready = true

    onZoneNameChanged: {
        if (!ready)
            return;
        // Start each zone at Live only with an empty entry.
        itemKind.currentIndex = 0;
        operation.currentIndex = 0;
        protocol.currentIndex = 0;
        itemValue.clear();
        live.checked = true;
    }

    function previewStates(draft) {
        if (!draft)
            return "";
        const adding = draft.change.operation === "add";
        const item = draft.change.entry.port;
        if (!item)
            return adding ? "Before · Service absent\nAfter · Service configured"
                : "Before · Service configured\nAfter · Service absent";

        const requested = item.port.split("-").map(Number);
        const start = requested[0];
        const end = requested.length > 1 ? requested[1] : start;
        const overlapping = draft.zone.ports.filter(port => {
            if (port.protocol !== item.protocol)
                return false;
            const range = port.port.split("-").map(Number);
            const high = range.length > 1 ? range[1] : range[0];
            return range[0] <= end && start <= high;
        }).map(port => port.port + "/" + port.protocol);
        const before = overlapping.length ? "Before · Overlapping explicit ports include " + overlapping.join(", ")
            : "Before · No overlapping explicit ports";
        const after = adding ? "After · Entire request covered by explicit ports"
            : "After · No explicit ports overlap the request";
        return before + "\n" + after;
    }

    onReviewingChanged: {
        if (reviewing)
            confirmation.open();
        else
            confirmation.close();
    }

    Kirigami.Heading {
        Layout.fillWidth: true
        level: 3
        text: "Change a service or port"
    }

    ColumnLayout {
        Layout.fillWidth: true
        enabled: !editor.controller.busy && !editor.reviewing

        RowLayout {
            Controls.ButtonGroup { id: scope }
            GuardedRadioButton {
                id: live
                text: "Live only"
                checked: true
                Controls.ButtonGroup.group: scope
                enabled: editor.liveAvailable
            }
            GuardedRadioButton {
                id: saved
                text: "Saved only"
                Controls.ButtonGroup.group: scope
                enabled: editor.savedAvailable
            }
        }

        GridLayout {
            Layout.fillWidth: true
            columns: 2
            Controls.Label { text: "Operation" }
            Controls.ComboBox {
                id: operation
                Layout.fillWidth: true
                Accessible.name: "Operation"
                model: ["Add", "Remove"]
            }
            Controls.Label { text: "Allowance" }
            Controls.ComboBox {
                id: itemKind
                Layout.fillWidth: true
                Accessible.name: "Allowance type"
                model: ["Service", "Port or range"]
            }
            Controls.Label { text: itemKind.currentIndex === 0 ? "Service name" : "Port or range" }
            RoundedField {
                id: itemValue
                Layout.fillWidth: true
                Accessible.name: itemKind.currentIndex === 0 ? "Service name" : "Port or range"
                placeholderText: itemKind.currentIndex === 0 ? "e.g. https" : "e.g. 443 or 8000-8010"
            }
            Controls.Label {
                text: "Protocol"
                visible: protocol.visible
            }
            Controls.ComboBox {
                id: protocol
                Layout.fillWidth: true
                visible: itemKind.currentIndex === 1
                Accessible.name: "Protocol"
                model: ["TCP", "UDP"]
            }
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: !live.enabled && !saved.enabled
            text: "Refresh the firewall configuration before editing this zone."
            wrapMode: Text.WordWrap
        }

        GuardedButton {
            objectName: "firewallReviewButton"
            text: "Review change"
            enabled: itemValue.text.trim().length > 0 && ((live.checked && live.enabled)
                || (saved.checked && saved.enabled))
            onClicked: editor.controller.reviewChange(
                saved.checked ? "saved" : "live", editor.zoneName,
                operation.currentIndex === 0 ? "add" : "remove",
                itemKind.currentIndex === 0 ? "service" : "port", itemValue.text,
                protocol.currentIndex === 0 ? "tcp" : "udp")
        }
    }

    Controls.Dialog {
        id: confirmation
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(parent ? parent.width - 2 * Kirigami.Units.largeSpacing : 480,
            Kirigami.Units.gridUnit * 30)
        modal: true
        title: "Apply firewall change?"
        closePolicy: Controls.Popup.CloseOnEscape

        onClosed: {
            if (editor.reviewing)
                editor.controller.discardPreview();
        }

        contentItem: Controls.ScrollView {
            id: previewScroll
            clip: true
            contentWidth: availableWidth
            implicitHeight: Math.min(previewContent.implicitHeight, confirmation.parent
                ? Math.max(Kirigami.Units.gridUnit * 6, confirmation.parent.height * 0.60)
                : Kirigami.Units.gridUnit * 16)
            ColumnLayout {
                id: previewContent
                width: previewScroll.availableWidth
                spacing: Kirigami.Units.smallSpacing

                Controls.Label {
                    Layout.fillWidth: true
                    font.bold: true
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: {
                        if (!editor.preview)
                            return "";
                        const change = editor.preview.change;
                        const item = change.entry.service !== undefined ? change.entry.service
                            : change.entry.port.port + "/" + change.entry.port.protocol;
                        return (change.operation === "add" ? "Add " : "Remove ") + item
                            + " in " + change.zone + " · "
                            + (change.scope === "saved" ? "Saved only" : "Live only");
                    }
                }

                Controls.Label {
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: editor.previewStates(editor.preview)
                }

                Controls.Label {
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    visible: editor.preview !== null
                    text: {
                        if (!editor.preview)
                            return "";
                        const preview = editor.preview;
                        const prefix = preview.change.scope === "saved" ? "Saved " : "";
                        let bindings = prefix + "Interfaces · " + (preview.zone.interfaces.join(", ") || "None")
                            + "\n" + prefix + "Sources · " + (preview.zone.sources.join(", ") || "None");
                        if (prefix && preview.live_bindings) {
                            bindings += "\nLive interfaces · " + ((preview.live_bindings.interfaces || []).join(", ") || "None")
                                + "\nLive sources · " + ((preview.live_bindings.sources || []).join(", ") || "None");
                        }
                        return bindings + "\nCurrent default zone · " + preview.default_zone;
                    }
                }

                Controls.Label {
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    visible: text.length > 0
                    text: editor.preview && editor.preview.service
                        ? editor.preview.service.ports.map(port => port.port + "/" + port.protocol).join(", ")
                        : ""
                }

                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    visible: editor.preview !== null
                    text: editor.preview && editor.preview.change.scope === "saved"
                        ? "Takes effect when firewalld loads its saved configuration."
                        : "Takes effect immediately and may be lost when firewalld reloads."
                }

                Kirigami.InlineMessage {
                    Layout.fillWidth: true
                    type: Kirigami.MessageType.Warning
                    visible: editor.preview !== null && editor.preview.change.operation === "remove"
                    text: "Removing an allowance may interrupt your access to this computer."
                }
            }
        }

        footer: RowLayout {
            spacing: Kirigami.Units.smallSpacing
            Item { Layout.fillWidth: true }
            GuardedButton {
                text: "Cancel"
                onClicked: confirmation.close()
            }
            GuardedButton {
                text: "Apply"
                enabled: editor.reviewing && !editor.controller.busy
                onClicked: editor.controller.applyChange()
            }
        }
    }
}
