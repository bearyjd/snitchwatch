// Browser dispatch happens only after an explicit, single-use confirmation.
import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Controls.Dialog {
    id: dialog
    objectName: "ipResearchDialog"
    property IpResearchModel model
    property var connectionPage: null
    property var target: null
    property var providers: []
    property var preview: null
    property string errorText: ""
    property bool launchFailed: false
    property bool confirming: false
    onPreviewChanged: if (preview === null) launchFailed = false
    // Injectable for offscreen probes; never called during preparation.
    property var launcher: function(url) { return Qt.openUrlExternally(url); }

    parent: Controls.Overlay.overlay
    anchors.centerIn: parent
    width: Math.min(parent ? parent.width - 32 : 600, 600)
    height: Math.min(parent ? parent.height - 32 : 600, 600)
    modal: true
    focus: true
    popupType: Controls.Popup.Item
    closePolicy: Controls.Popup.CloseOnEscape
    title: "Research IP"

    function parse(result) {
        try { return JSON.parse(result); }
        catch (e) { return { ok: false, reason: "Research unavailable: invalid model response." }; }
    }

    function currentTarget() {
        const n = dialog.target;
        const page = dialog.connectionPage;
        if (!n || n.header || !page || !page.model || !page.bridgeFeed
                || page.bridgeFeed.ok === false || n.session !== page.model.currentSourceSession()) return false;
        const current = dialog.parse(dialog.model.researchTargetFor(n.rowId));
        return current.eligible && n.details && current.ip === n.details.dstIp;
    }

    function refreshProviders() {
        const result = dialog.model && dialog.target
            ? dialog.parse(dialog.model.providersFor(dialog.target.rowId)) : [];
        dialog.providers = Array.isArray(result) ? result : [];
    }

    function showTarget(snapshot) {
        // Keep no reference to a delegate or to the menu's mutable target.
        dialog.target = JSON.parse(JSON.stringify(snapshot));
        dialog.preview = null;
        dialog.errorText = "";
        dialog.launchFailed = false;
        dialog.confirming = false;
        dialog.refreshProviders();
        dialog.open();
    }

    function selectProvider(id) {
        if (!dialog.visible || !dialog.currentTarget()) {
            dialog.errorText = "Research unavailable: the captured connection is no longer current.";
            dialog.preview = null;
            return;
        }
        const prepared = dialog.parse(dialog.model.prepare(dialog.target.rowId, id));
        dialog.preview = prepared.ok ? prepared : null;
        dialog.launchFailed = false;
        dialog.errorText = prepared.ok ? "" : prepared.reason;
    }

    function retryPreview() {
        if (dialog.preview) dialog.selectProvider(dialog.preview.providerId);
    }

    function launchConfirmed() {
        if (!dialog.visible || !dialog.preview || !dialog.preview.canLaunch
                || dialog.launchFailed || dialog.confirming) return;
        if (!dialog.currentTarget()) {
            dialog.errorText = "Research unavailable: the captured connection is no longer current.";
            dialog.preview = null;
            return;
        }
        dialog.confirming = true;
        const result = dialog.parse(dialog.model.confirm(dialog.preview.preparationId));
        // The model rechecks the authoritative row, provider, and generation.
        if (!result.ok || result.url !== dialog.preview.url) {
            dialog.errorText = result.reason || "Research unavailable: the preview changed; choose the provider again.";
            dialog.preview = null;
            dialog.confirming = false;
            dialog.refreshProviders();
            return;
        }
        if (dialog.launcher(result.url)) {
            if (dialog.connectionPage) dialog.connectionPage.showPassiveNotice("Opening browser");
            dialog.close();
        } else {
            dialog.launchFailed = true;
            dialog.errorText = "Could not open the browser. Copy the URL, or retry to review a new preview before opening.";
        }
        dialog.confirming = false;
    }

    onClosed: {
        dialog.target = null;
        dialog.preview = null;
        dialog.providers = [];
        dialog.launchFailed = false;
        providerSettings.close();
    }

    ClipboardCopy { id: clipboard }

    contentItem: Controls.ScrollView {
        clip: true
        contentWidth: availableWidth
        ColumnLayout {
            width: dialog.availableWidth
            spacing: Kirigami.Units.largeSpacing
            SelectableText {
                objectName: "researchIndicator"
                Layout.fillWidth: true
                textFormat: Text.PlainText
                wrapMode: Text.WrapAnywhere
                text: "IP address: " + (dialog.target && dialog.target.details ? dialog.target.details.dstIp : "")
            }
            ColumnLayout {
                Layout.fillWidth: true
                visible: dialog.preview === null
                SelectableText {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    text: "Choose a provider. All providers are off by default. Selecting a provider only prepares a preview; nothing is sent."
                }
                Repeater {
                    model: dialog.providers
                    RoundedButton {
                        id: providerButton
                        required property var modelData
                        objectName: "researchProvider_" + modelData.id
                        Layout.fillWidth: true
                        text: modelData.name + (modelData.custom ? " — Custom / unverified" : "")
                            + (!modelData.enabled ? " — Enable in settings" : !modelData.available ? " — " + modelData.reason : "")
                        Accessible.name: text
                        enabled: modelData.enabled && modelData.available
                        contentItem: Controls.Label {
                            text: providerButton.text
                            textFormat: Text.PlainText
                            wrapMode: Text.WrapAnywhere
                            horizontalAlignment: Text.AlignHCenter
                            color: providerButton.palette.buttonText
                        }
                        onClicked: dialog.selectProvider(modelData.id)
                    }
                }
                RoundedButton {
                    objectName: "researchManageProviders"
                    text: "Manage providers…"
                    Accessible.name: text
                    onClicked: { settings.refresh(); providerSettings.open(); }
                }
            }
            ColumnLayout {
                Layout.fillWidth: true
                visible: dialog.preview !== null
                SelectableText {
                    objectName: "researchPreviewProvider"
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    wrapMode: Text.WrapAnywhere
                    text: dialog.preview ? "Provider: " + dialog.preview.name : ""
                }
                SelectableText {
                    objectName: "researchPreviewRecipient"
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    wrapMode: Text.WrapAnywhere
                    text: dialog.preview ? "Initial recipient: " + dialog.preview.providerHost
                        + (dialog.preview.intermediary ? " (intermediary; redirects to the responsible RDAP service)" : "") : ""
                }
                SelectableText {
                    objectName: "researchPreviewSent"
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    wrapMode: Text.WrapAnywhere
                    text: dialog.preview ? "Sends: IP address " + dialog.preview.whatIsSent + ". No hostname, port, app name, or connection history is sent." : ""
                }
                SelectableText {
                    objectName: "researchPreviewUrl"
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    wrapMode: Text.WrapAnywhere
                    text: dialog.preview ? dialog.preview.url : ""
                }
                RoundedButton {
                    objectName: "researchCopyUrl"
                    text: "Copy URL"
                    Accessible.name: text
                    onClicked: if (dialog.preview) clipboard.copy(dialog.preview.url)
                }
                SelectableText {
                    objectName: "researchLaunchBlocked"
                    Layout.fillWidth: true
                    visible: dialog.preview !== null && !dialog.preview.canLaunch
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: dialog.preview ? dialog.preview.launchBlockedReason : ""
                }
                SelectableText {
                    objectName: "researchDisclosure"
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    text: "This may reveal that you connected to this IP. Your browser may identify you, and the website may contact other services."
                }
                SelectableText {
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: dialog.preview ? dialog.preview.disclosure : ""
                }
            }
            SelectableText {
                objectName: "researchError"
                Layout.fillWidth: true
                visible: dialog.errorText !== ""
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                color: Kirigami.Theme.negativeTextColor
                text: dialog.errorText
            }
        }
    }

    footer: RowLayout {
        spacing: Kirigami.Units.smallSpacing
        RoundedButton {
            objectName: "researchCancel"
            text: "Cancel"
            Accessible.name: text
            onClicked: dialog.close()
        }
        Item { Layout.fillWidth: true }
        GuardedButton {
            objectName: "researchRetry"
            visible: dialog.launchFailed && dialog.preview !== null
            text: "Retry"
            Accessible.name: "Retry: review a new preview"
            onClicked: dialog.retryPreview()
        }
        GuardedButton {
            objectName: "researchOpenBrowser"
            visible: dialog.preview !== null && dialog.preview.canLaunch && !dialog.launchFailed
            text: "Open in browser"
            Accessible.name: text
            enabled: visible && !dialog.confirming
            onClicked: dialog.launchConfirmed()
        }
    }

    Controls.Dialog {
        id: providerSettings
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(parent ? parent.width - 32 : 620, 620)
        height: Math.min(parent ? parent.height - 32 : 640, 640)
        title: "IP research providers"
        modal: true
        focus: true
        popupType: Controls.Popup.Item
        closePolicy: Controls.Popup.CloseOnEscape
        standardButtons: Controls.Dialog.Close
        onClosed: dialog.refreshProviders()
        contentItem: Controls.ScrollView {
            clip: true
            contentWidth: availableWidth
            IpResearchSettings {
                id: settings
                width: providerSettings.availableWidth
                model: dialog.model
            }
        }
    }
}
