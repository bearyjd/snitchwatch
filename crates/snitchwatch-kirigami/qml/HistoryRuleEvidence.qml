import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

ColumnLayout {
    id: panel
    property var event: null
    property var evidence: null
    property string firewallContext: ""
    readonly property var liveFirewall: firewallContext ? JSON.parse(firewallContext) : null
    visible: event !== null
    spacing: Kirigami.Units.smallSpacing

    readonly property string comparisonLabel: {
        const comparison = evidence ? evidence.comparison : "";
        switch (comparison) {
        case "sameRecordedFields": return "The recorded fields match the current rule.";
        case "changed": return "The recorded fields differ from the current rule.";
        case "notPresent": return "No rule with this name is in the current daemon rule list.";
        case "rulesUnavailable": return "The current daemon rule list is unavailable.";
        case "definitionUnavailable": return "The current rule could not be compared.";
        case "noRecordedIdentity": return "This event has no comparable recorded rule identity.";
        default: return "Rule snapshot details are unavailable.";
        }
    }

    Kirigami.Heading {
        Layout.fillWidth: true
        level: 3
        text: "Connection decision"
    }

    SelectableText {
        Layout.fillWidth: true
        textFormat: Text.PlainText
        wrapMode: Text.WrapAnywhere
        text: {
            if (!panel.event)
                return "";
            const outcomes = {
                allow: "Allowed", deny: "Blocked", blocklist: "Blocklisted",
                "default-allow": "Allowed by default", "default-deny": "Blocked by default",
                "pending-unanswered": "Prompt unanswered"
            };
            const outcome = outcomes[panel.event.action] || "Unknown";
            const rule = panel.event.rule_name || "Unavailable";
            return "Recorded outcome: " + outcome + "\nRecorded rule: " + rule;
        }
    }

    Controls.Label {
        Layout.fillWidth: true
        wrapMode: Text.WordWrap
        textFormat: Text.PlainText
        text: panel.comparisonLabel
    }

    Controls.Label {
        Layout.fillWidth: true
        wrapMode: Text.WordWrap
        textFormat: Text.PlainText
        text: "Rule snapshots omit list contents and some condition values. Firewalld zone and policy attribution is unavailable for recorded connections."
    }

    SelectableText {
        Layout.fillWidth: true
        textFormat: Text.PlainText
        wrapMode: Text.WrapAnywhere
        visible: panel.liveFirewall !== null && !!panel.liveFirewall.default_zone
        text: visible ? "Firewalld default zone at last inspection: " + panel.liveFirewall.default_zone : ""
    }

    Repeater {
        model: [
            { title: "Recorded rule snapshot", value: panel.evidence ? panel.evidence.recorded : null },
            { title: "Current rule snapshot", value: panel.evidence ? panel.evidence.current : null }
        ]

        delegate: ColumnLayout {
            required property var modelData
            Layout.fillWidth: true
            visible: modelData.value !== null && modelData.value !== undefined

            Controls.Label {
                Layout.fillWidth: true
                textFormat: Text.PlainText
                text: modelData.title
            }

            SelectableText {
                Layout.fillWidth: true
                textFormat: Text.PlainText
                wrapMode: Text.WrapAnywhere
                text: modelData.value ? JSON.stringify(modelData.value, null, 2) : ""
            }
        }
    }
}
