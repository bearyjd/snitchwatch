import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ScrollablePage {
    id: page
    title: "Host Firewall"
    property bool textTraceTitle: true
    required property FirewallController controller
    property string scope: "live"
    property string selectedZoneName: ""
    readonly property var live: controller.liveJson ? JSON.parse(controller.liveJson) : null
    readonly property var saved: controller.savedJson ? JSON.parse(controller.savedJson) : null
    readonly property bool canCompare: live !== null && saved !== null
        && !controller.liveError && !controller.savedError && !controller.savedStale
    readonly property var snapshot: scope === "live" ? live : saved
    readonly property string loadError: scope === "live" ? controller.liveError : controller.savedError
    readonly property var zones: sortedZones(snapshot)
    readonly property var selectedZone: findZone(snapshot, selectedZoneName)
        || (zones.length ? zones[0] : null)

    function findZone(data, name) {
        return data ? data.zones.find(zone => zone.name === name) || null : null;
    }

    function comparisonStatus() {
        if (!live || controller.liveError)
            return "Refresh Live to compare configurations.";
        if (controller.savedError || controller.savedStale)
            return "Refresh Saved to compare configurations.";
        if (!saved)
            return "Load Saved to compare configurations.";

        const liveOnly = live.zones.map(zone => zone.name)
            .filter(name => !findZone(saved, name)).sort();
        const savedOnly = saved.zones.map(zone => zone.name)
            .filter(name => !findZone(live, name)).sort();
        const lines = [];
        if (liveOnly.length)
            lines.push("Live-only zones: " + liveOnly.join(", "));
        if (savedOnly.length)
            lines.push("Saved-only zones: " + savedOnly.join(", "));
        return lines.join("\n");
    }

    function sortedZones(data) {
        if (!data)
            return [];
        const rank = zone => zone.active ? 0 : zone.name === data.default_zone ? 1 : 2;
        return data.zones.slice().sort((left, right) =>
            rank(left) - rank(right) || left.name.localeCompare(right.name));
    }

    function zoneLabel(zone) {
        let labels = [];
        if (scope === "live" && zone.active)
            labels.push("active");
        if (zone.name === snapshot.default_zone)
            labels.push("default");
        return labels.length ? zone.name + " (" + labels.join(", ") + ")" : zone.name;
    }

    function selectScope(nextScope) {
        if (scope === nextScope)
            return;
        controller.discardPreview();
        scope = nextScope;
        if (!findZone(snapshot, selectedZoneName))
            selectedZoneName = "";
    }

    Timer {
        id: refreshTimer
        interval: 300
        onTriggered: page.controller.refresh()
    }

    Connections {
        target: page.controller
        function onRefreshRequested() { refreshTimer.restart(); }
    }

    ColumnLayout {
        spacing: Kirigami.Units.largeSpacing

        RowLayout {
            Layout.fillWidth: true
            Controls.ButtonGroup { id: scopeGroup }
            GuardedRadioButton {
                text: "Live"
                checked: page.scope === "live"
                Controls.ButtonGroup.group: scopeGroup
                enabled: !page.controller.busy
                onClicked: page.selectScope("live")
            }
            GuardedRadioButton {
                text: "Saved"
                checked: page.scope === "saved"
                Controls.ButtonGroup.group: scopeGroup
                enabled: !page.controller.busy
                onClicked: page.selectScope("saved")
            }
            Item { Layout.fillWidth: true }
            GuardedButton {
                objectName: "firewallRefresh"
                text: page.scope === "live" ? "Refresh Live"
                    : page.saved ? "Refresh Saved" : "Load Saved"
                icon.name: "view-refresh"
                enabled: !page.controller.busy
                onClicked: {
                    if (page.scope === "live")
                        page.controller.refresh();
                    else
                        page.controller.refreshSaved();
                }
            }
            Controls.BusyIndicator {
                implicitWidth: Kirigami.Units.iconSizes.smallMedium
                implicitHeight: implicitWidth
                running: page.controller.busy
                visible: running
                Accessible.name: "Working with firewalld"
            }
        }

        Controls.Label {
            objectName: "firewallStatus"
            Layout.fillWidth: true
            textFormat: Text.PlainText
            wrapMode: Text.WordWrap
            Accessible.role: Accessible.AlertMessage
            color: Kirigami.Theme.neutralTextColor
            visible: text.length > 0
            text: {
                if (page.loadError)
                    return page.snapshot ? "Showing stale firewall data. " + page.loadError : page.loadError;
                if (page.scope === "saved" && page.saved && page.controller.savedStale)
                    return "Showing stale Saved data. Refresh Saved for current settings.";
                return "";
            }
        }

        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            visible: page.snapshot !== null
            text: page.scope === "live"
                ? "Live is the configuration currently loaded by firewalld."
                : "Saved is firewalld’s on-disk configuration. NetworkManager profiles can also assign interfaces."
        }

        Controls.Label {
            objectName: "firewallSavedAuthorization"
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            visible: page.scope === "saved"
            text: "Loading Saved may ask for administrator authorization."
        }

        Controls.Label {
            objectName: "firewallChangeStatus"
            Layout.fillWidth: true
            visible: text.length > 0
            text: page.controller.changeMessage
            color: page.controller.changeFailed ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.positiveTextColor
            textFormat: Text.PlainText
            wrapMode: Text.WordWrap
            Accessible.role: Accessible.AlertMessage
        }

        Controls.Label {
            visible: page.scope === "live" && !page.snapshot && !page.loadError
            text: "Loading Live configuration…"
        }

        Controls.Label {
            objectName: "firewallComparisonStatus"
            Layout.fillWidth: true
            visible: text.length > 0
            text: page.comparisonStatus()
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            Accessible.name: text
        }

        GridLayout {
            Layout.fillWidth: true
            visible: page.snapshot !== null
            columns: width >= Kirigami.Units.gridUnit * 38 ? 2 : 1
            columnSpacing: Kirigami.Units.largeSpacing
            rowSpacing: Kirigami.Units.largeSpacing

            ColumnLayout {
                Layout.fillWidth: true
                Layout.preferredWidth: Kirigami.Units.gridUnit * 14
                Layout.alignment: Qt.AlignTop
                spacing: Kirigami.Units.smallSpacing

                Kirigami.Heading {
                    level: 2
                    text: "Zones and bindings"
                }

                Controls.Label {
                    Layout.fillWidth: true
                    text: page.snapshot && !page.zones.length ? "No zones found." : ""
                    visible: text.length > 0
                }

                Repeater {
                    model: page.zones
                    delegate: Kirigami.AbstractCard {
                        required property var modelData
                        id: zoneCard
                        Layout.fillWidth: true
                        checkable: true
                        showClickFeedback: true
                        checked: page.selectedZone !== null && page.selectedZone.name === modelData.name
                        enabled: !page.controller.busy
                        // A card takes no focus by default: Tab skipped every zone.
                        focusPolicy: Qt.StrongFocus
                        Accessible.role: Accessible.RadioButton
                        Accessible.name: page.zoneLabel(modelData)
                        onClicked: {
                            page.controller.discardPreview();
                            page.selectedZoneName = modelData.name;
                        }

                        contentItem: ColumnLayout {
                            spacing: Kirigami.Units.smallSpacing
                            Controls.Label {
                                Layout.fillWidth: true
                                font.bold: true
                                text: page.zoneLabel(zoneCard.modelData)
                                textFormat: Text.PlainText
                                wrapMode: Text.Wrap
                            }
                            Controls.Label {
                                Layout.fillWidth: true
                                visible: zoneCard.modelData.interfaces.length > 0
                                text: "Interfaces · " + zoneCard.modelData.interfaces.join(", ")
                                textFormat: Text.PlainText
                                wrapMode: Text.Wrap
                            }
                            Controls.Label {
                                Layout.fillWidth: true
                                visible: zoneCard.modelData.sources.length > 0
                                text: "Sources · " + zoneCard.modelData.sources.join(", ")
                                textFormat: Text.PlainText
                                wrapMode: Text.Wrap
                            }
                            Controls.Label {
                                Layout.fillWidth: true
                                visible: !zoneCard.modelData.interfaces.length && !zoneCard.modelData.sources.length
                                text: "No explicit bindings"
                            }
                        }
                    }
                }
            }

            ColumnLayout {
                Layout.fillWidth: true
                Layout.preferredWidth: Kirigami.Units.gridUnit * 23
                Layout.alignment: Qt.AlignTop
                visible: page.selectedZone !== null
                spacing: Kirigami.Units.largeSpacing

                HostFirewallZone {
                    objectName: "firewallZoneDetails"
                    Layout.fillWidth: true
                    zone: page.selectedZone
                    services: page.snapshot ? page.snapshot.services : []
                    liveZone: page.selectedZone ? page.findZone(page.live, page.selectedZone.name) : null
                    savedZone: page.selectedZone ? page.findZone(page.saved, page.selectedZone.name) : null
                    canCompare: page.canCompare
                }

                HostFirewallEdit {
                    objectName: "firewallEditor"
                    Layout.fillWidth: true
                    controller: page.controller
                    zoneName: page.selectedZone ? page.selectedZone.name : ""
                    liveAvailable: page.selectedZone !== null && !page.controller.liveError
                        && page.findZone(page.live, page.selectedZone.name) !== null
                    savedAvailable: page.selectedZone !== null && !page.controller.savedError && !page.controller.savedStale
                        && page.findZone(page.saved, page.selectedZone.name) !== null
                }
            }
        }

        Kirigami.Heading {
            level: 2
            visible: page.snapshot !== null
            text: "Policies"
        }

        Controls.Label {
            objectName: "firewallPolicyStatus"
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            visible: page.snapshot !== null && (!page.snapshot.policy_available || !page.snapshot.policies.length)
            text: page.snapshot && page.snapshot.policy_available ? "No policies reported."
                : "This firewalld API does not provide policy details."
        }

        Repeater {
            model: page.snapshot ? page.snapshot.policies : []
            delegate: Kirigami.AbstractCard {
                required property var modelData
                id: policyCard
                Layout.fillWidth: true
                showClickFeedback: false

                contentItem: ColumnLayout {
                    spacing: Kirigami.Units.smallSpacing
                    Controls.Label {
                        Layout.fillWidth: true
                        font.bold: true
                        textFormat: Text.PlainText
                        wrapMode: Text.Wrap
                        text: policyCard.modelData.name + (page.scope === "live"
                            && page.snapshot && page.snapshot.policy_activity_available
                            ? (policyCard.modelData.active ? " (active)" : " (inactive)") : "")
                    }
                    Controls.Label {
                        Layout.fillWidth: true
                        textFormat: Text.PlainText
                        wrapMode: Text.Wrap
                        visible: text.length > 0
                        text: policyCard.modelData.description
                    }
                    Controls.Label {
                        Layout.fillWidth: true
                        textFormat: Text.PlainText
                        wrapMode: Text.Wrap
                        text: "Ingress · " + (policyCard.modelData.ingress_zones.join(", ") || "None")
                            + "\nEgress · " + (policyCard.modelData.egress_zones.join(", ") || "None")
                            + "\nTarget · " + policyCard.modelData.target
                            + "\nPriority · " + policyCard.modelData.priority
                    }
                }
            }
        }
    }
}
