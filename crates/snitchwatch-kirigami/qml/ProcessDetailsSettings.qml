import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami

Kirigami.FormLayout {
    id: settings
    objectName: "processDetailsSettings"
    property var controller
    property bool demoMode: false
    visible: Boolean(controller && controller.available && !demoMode)

    GuardedSwitch {
        objectName: "processDetailsSwitch"
        Kirigami.FormData.label: "Show process details"
        Accessible.name: "Show process details"
        checked: Boolean(settings.controller && settings.controller.enabled)
        enabled: Boolean(settings.controller && settings.controller.settingsKnown && !settings.controller.settingsBusy)
        onToggled: {
            const wantsDetails = checked;
            checked = Qt.binding(() => Boolean(settings.controller && settings.controller.enabled));
            if (wantsDetails)
                settings.controller.openConsent();
            else
                settings.controller.disable();
        }
    }

    Controls.Label {
        objectName: "processDetailsSettingsNotice"
        Kirigami.FormData.label: "Status"
        Layout.fillWidth: true
        visible: text !== ""
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        text: !settings.controller ? "" : settings.controller.settingsBusy
            ? "Waiting for the bridge to confirm the setting…"
            : settings.controller.settingsNotice
    }

    GuardedButton {
        objectName: "processDetailsRefresh"
        text: "Refresh setting"
        visible: Boolean(settings.controller && !settings.controller.settingsKnown && !settings.controller.settingsBusy)
        onClicked: settings.controller.refresh()
    }

    Controls.Dialog {
        id: consent
        objectName: "processDetailsConsent"
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(parent ? parent.width - 2 * Kirigami.Units.largeSpacing : 480, 560)
        title: "Show process details?"
        modal: true
        closePolicy: Controls.Popup.CloseOnEscape
        visible: Boolean(settings.visible && settings.controller && settings.controller.consentOpen)
        onClosed: if (settings.controller && settings.controller.consentOpen) settings.controller.cancelConsent()

        contentItem: ColumnLayout {
            Controls.Label {
                objectName: "processDetailsConsentDisclosure"
                Layout.fillWidth: true
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                text: "Show the command line, process tree and working directory for connections owned by your desktop user. "
                    + "This setting applies to every user of this computer. The bridge retains redacted details only in memory "
                    + "for up to 15 minutes. It hides common secrets but cannot recognise every one."
            }
            RowLayout {
                Layout.alignment: Qt.AlignRight
                GuardedButton {
                    objectName: "processDetailsConsentCancel"
                    text: "Cancel"
                    onClicked: settings.controller.cancelConsent()
                }
                GuardedButton {
                    objectName: "processDetailsConsentConfirm"
                    text: "Enable process details"
                    onClicked: settings.controller.confirmConsent()
                }
            }
        }
    }
}
