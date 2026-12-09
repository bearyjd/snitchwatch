import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

ColumnLayout {
    id: details
    required property var zone
    required property var services
    required property var liveZone
    required property var savedZone
    required property bool canCompare
    spacing: Kirigami.Units.smallSpacing

    function ports(items) {
        return items.map(port => port.port + "/" + port.protocol);
    }

    function forwardPorts(items) {
        return items.map(port => port.port + "/" + port.protocol + " → "
            + [port.to_addr, port.to_port].filter(part => part.length > 0).join(" · "));
    }

    function configuredServices(names) {
        return names.map(name => {
            const service = services.find(entry => entry.name === name);
            if (!service)
                return name;
            const definition = [service.description, ports(service.ports).join(", ")]
                .filter(part => part.length > 0);
            return definition.length ? name + " · " + definition.join(" · ") : name;
        });
    }

    function fieldValues(zone, key) {
        if (!zone)
            return [];
        if (key === "ports")
            return ports(zone.ports);
        if (key === "forward_ports")
            return forwardPorts(zone.forward_ports);
        if (key === "target")
            return [zone.target];
        if (key === "forward" || key === "masquerade")
            return [zone[key] ? "Enabled" : "Disabled"];
        return zone[key];
    }

    readonly property var comparedFields: [
        ["interfaces", "Interfaces"],
        ["sources", "Sources"],
        ["target", "Target"],
        ["services", "Services"],
        ["ports", "Ports"],
        ["rich_rules", "Rich rules"],
        ["forward", "Intra-zone forwarding"],
        ["masquerade", "Masquerading"],
        ["forward_ports", "Forwarded ports"]
    ]

    function zoneDifferences() {
        if (!canCompare)
            return [];
        return comparedFields.filter(field => (liveZone && savedZone)
            || field[0] === "services" || field[0] === "ports").map(field => {
            const live = new Set(fieldValues(liveZone, field[0]));
            const saved = new Set(fieldValues(savedZone, field[0]));
            return { label: field[1], live: [...live].filter(value => !saved.has(value)).sort(),
                saved: [...saved].filter(value => !live.has(value)).sort() };
        }).filter(change => change.live.length || change.saved.length);
    }

    readonly property var differences: zoneDifferences()

    component Field: ColumnLayout {
        required property string label
        required property var values
        Layout.fillWidth: true
        spacing: Kirigami.Units.smallSpacing
        Controls.Label {
            Layout.fillWidth: true
            font.bold: true
            text: parent.label
        }
        Controls.Label {
            Layout.fillWidth: true
            text: parent.values.length ? parent.values.join("\n") : "None"
            Accessible.name: parent.label + ": " + text
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
        }
    }

    Kirigami.Heading {
        Layout.fillWidth: true
        level: 2
        text: details.zone ? details.zone.name : ""
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
    }

    Controls.Label {
        Layout.fillWidth: true
        text: details.zone ? details.zone.description : ""
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        visible: text.length > 0
    }

    Controls.Label {
        Layout.fillWidth: true
        text: "Services and ports show configured allowances."
        wrapMode: Text.WordWrap
    }

    Repeater {
        model: details.zone ? [
            { label: "Target", values: [details.zone.target] },
            { label: "Services", values: details.configuredServices(details.zone.services) },
            { label: "Ports", values: details.ports(details.zone.ports) },
            { label: "Rich rules", values: details.zone.rich_rules },
            { label: "Intra-zone forwarding", values: details.fieldValues(details.zone, "forward") },
            { label: "Masquerading", values: details.fieldValues(details.zone, "masquerade") },
            { label: "Forwarded ports", values: details.forwardPorts(details.zone.forward_ports) }
        ] : []

        delegate: Field {
            required property var modelData
            label: modelData.label
            values: modelData.values
        }
    }

    Kirigami.Heading {
        Layout.fillWidth: true
        Layout.topMargin: Kirigami.Units.largeSpacing
        level: 3
        text: "Live and Saved differences"
        visible: details.zone !== null
    }

    Controls.Label {
        objectName: "firewallZoneComparisonStatus"
        Layout.fillWidth: true
        visible: details.zone !== null && details.canCompare
            && (!details.liveZone || !details.savedZone || !details.differences.length)
        wrapMode: Text.WordWrap
        Accessible.name: text
        text: !details.liveZone ? "This zone appears only in Saved."
            : !details.savedZone ? "This zone appears only in Live."
            : "The displayed settings match."
    }

    Repeater {
        model: details.differences
        delegate: Field {
            required property var modelData
            label: modelData.label
            values: ["Live only: " + (modelData.live.join(", ") || "None"),
                "Saved only: " + (modelData.saved.join(", ") || "None")]
        }
    }
}
