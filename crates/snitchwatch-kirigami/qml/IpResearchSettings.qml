// Local settings only. Consent to browser disclosure is always per launch.
import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

ColumnLayout {
    id: settings
    property IpResearchModel model: localModel
    property var providers: []
    property string errorText: ""
    spacing: Kirigami.Units.smallSpacing
    IpResearchModel { id: localModel }
    ListModel { id: providerRows }

    function refresh() {
        try { settings.providers = JSON.parse(settings.model.providersFor("")); }
        catch (e) { settings.providers = []; }
        // Keep delegates (and keyboard focus) alive when only a setting changes.
        const sameIds = providerRows.count === settings.providers.length
            && settings.providers.every((provider, index) => providerRows.get(index).provider.id === provider.id);
        if (!sameIds) providerRows.clear();
        for (let i = 0; i < settings.providers.length; ++i) {
            const entry = { provider: settings.providers[i] };
            if (sameIds) providerRows.set(i, entry);
            else providerRows.append(entry);
        }
    }

    function applied(result) {
        let response;
        try { response = JSON.parse(result); }
        catch (e) { response = { ok: false, reason: "Could not read the research settings response." }; }
        settings.errorText = response.ok ? "" : response.reason;
        settings.refresh();
        return response.ok;
    }

    function addProvider() {
        if (settings.applied(settings.model.addCustomProvider(JSON.stringify({
                id: providerId.text, name: providerName.text, template: providerTemplate.text,
                supports_ipv4: true, supports_ipv6: false })))) {
            providerId.clear();
            providerName.clear();
            providerTemplate.clear();
        }
    }

    Component.onCompleted: settings.refresh()
    onVisibleChanged: if (visible) settings.refresh()

    SelectableText {
        Layout.fillWidth: true
        level: 3
        text: "IP research providers"
    }
    SelectableText {
        objectName: "researchSettingsDisclosure"
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        text: "All providers are off by default. Enabling a provider sends nothing. Each browser launch requires a preview and an explicit Open in browser click. This may reveal that you connected to this IP. Your browser may identify you, and the website may contact other services."
    }
    SelectableText {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        text: "These browser actions are separate from Online research (RDAP) in the decision dialog. Only public IPv4 connection addresses can be researched. IPv6 routes are unverified and unavailable; hostnames can only be copied."
    }
    Repeater {
        model: providerRows
        RowLayout {
            required property var provider
            readonly property var modelData: provider
            Layout.fillWidth: true
            GuardedSwitch {
                id: providerSwitch
                objectName: "researchEnabled_" + modelData.id
                Layout.fillWidth: true
                text: modelData.name + (modelData.custom ? " — Custom / unverified" : "")
                Accessible.name: "Enable browser research with " + text
                checked: modelData.enabled
                contentItem: Controls.Label {
                    text: providerSwitch.text
                    textFormat: Text.PlainText
                    wrapMode: Text.WrapAnywhere
                    verticalAlignment: Text.AlignVCenter
                    leftPadding: providerSwitch.indicator.width + providerSwitch.spacing
                }
                onToggled: settings.applied(settings.model.setProviderEnabled(modelData.id, checked))
            }
            GuardedButton {
                objectName: "researchRemove_" + modelData.id
                visible: modelData.custom
                text: "Remove"
                Accessible.name: "Remove custom research provider " + modelData.name
                onClicked: settings.applied(settings.model.removeCustomProvider(modelData.id))
            }
        }
    }
    SelectableText {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        text: "rdap.org is an intermediary: it receives the IP first, then redirects your browser to the responsible RDAP service."
    }
    SelectableText {
        Layout.fillWidth: true
        text: "Add a custom provider (unverified, initially off)"
        wrapMode: Text.Wrap
    }
    RoundedField {
        id: providerId
        objectName: "researchCustomId"
        Layout.fillWidth: true
        placeholderText: "Provider ID: letters, digits, - or _"
        Accessible.name: "Custom research provider ID"
        maximumLength: 64
    }
    RoundedField {
        id: providerName
        objectName: "researchCustomName"
        Layout.fillWidth: true
        placeholderText: "Provider name"
        Accessible.name: "Custom research provider name"
        maximumLength: 128
    }
    RoundedField {
        id: providerTemplate
        objectName: "researchCustomTemplate"
        Layout.fillWidth: true
        placeholderText: "https://provider.example/ip/{ip}"
        Accessible.name: "Custom research provider HTTPS URL template"
        maximumLength: 2048
    }
    SelectableText {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        text: "Use one {ip} placeholder and a fixed public HTTPS host. No credentials, API keys, or hostname lookups. To replace a provider, remove it and add it again."
    }
    GuardedButton {
        objectName: "researchAddProvider"
        text: "Add provider"
        Accessible.name: "Add custom research provider"
        enabled: providerId.text !== "" && providerName.text !== "" && providerTemplate.text !== ""
        onClicked: settings.addProvider()
    }
    SelectableText {
        objectName: "researchSettingsError"
        Layout.fillWidth: true
        visible: settings.errorText !== ""
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        color: Kirigami.Theme.negativeTextColor
        text: settings.errorText
    }
}
