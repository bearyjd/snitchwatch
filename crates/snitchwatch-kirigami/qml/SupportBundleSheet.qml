import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami

Controls.Dialog {
    id: sheet
    objectName: "supportBundleSheet"
    required property var controller
    title: "Support bundle"
    modal: true
    width: Math.min(parent ? parent.width - 24 : 760, 760)
    height: Math.min(parent ? parent.height - 24 : 680, 680)
    anchors.centerIn: parent
    closePolicy: controller.saving ? Controls.Popup.NoAutoClose
                                  : Controls.Popup.CloseOnEscape | Controls.Popup.CloseOnPressOutside

    onClosed: {
        controller.cancel();
        crash.checked = false;
        gui.checked = false;
    }

    contentItem: ColumnLayout {
        spacing: Kirigami.Units.smallSpacing

        Controls.ScrollView {
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            contentWidth: availableWidth

            ColumnLayout {
                width: parent.width

                Controls.Label {
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: "Create a redacted diagnostic bundle without connection history. Review it before saving or sharing."
                }

                Controls.CheckBox {
                    id: crash
                    objectName: "supportBundleCrashLog"
                    text: "Include the last 50 crash log lines"
                    enabled: !sheet.controller.saving
                    onToggled: sheet.controller.cancel()
                }

                Controls.CheckBox {
                    id: gui
                    objectName: "supportBundleGuiLog"
                    text: "Include the last 200 GUI log lines"
                    enabled: !sheet.controller.saving
                    onToggled: sheet.controller.cancel()
                }

                Controls.Label {
                    objectName: "supportBundleTailWarning"
                    Layout.fillWidth: true
                    visible: crash.checked || gui.checked
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: "This includes log text that may contain host names, addresses and file paths."
                }

                Controls.Label {
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: "The daemon log is excluded. Review and redact any daemon log excerpt you add by hand."
                }

                Controls.Label {
                    Layout.fillWidth: true
                    visible: text.length > 0
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: sheet.controller.statusText
                }

                Controls.Label {
                    Layout.fillWidth: true
                    visible: text.length > 0
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: sheet.controller.sizeText
                }

                Controls.Label {
                    objectName: "supportBundlePreview"
                    Layout.fillWidth: true
                    Layout.minimumHeight: visible ? 160 : 0
                    visible: text.length > 0
                    activeFocusOnTab: false
                    textFormat: Text.PlainText
                    wrapMode: Text.WrapAnywhere
                    text: sheet.controller.previewText
                    Accessible.role: Accessible.StaticText
                    Accessible.name: "Support bundle JSON preview"
                    Accessible.description: text
                }

                Controls.Label {
                    objectName: "supportBundleSavedLocation"
                    Layout.fillWidth: true
                    visible: text.length > 0
                    textFormat: Text.PlainText
                    wrapMode: Text.WrapAnywhere
                    text: sheet.controller.savedLocation
                }
            }
        }

        Flow {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing

            GuardedButton {
                objectName: "supportBundleRequest"
                text: "Build preview"
                enabled: !sheet.controller.busy && !sheet.controller.saving
                onClicked: sheet.controller.requestPreview(crash.checked, gui.checked)
            }

            GuardedButton {
                objectName: "supportBundleSave"
                text: sheet.controller.saving ? "Saving…" : "Save privately"
                enabled: sheet.controller.previewReady && !sheet.controller.saving
                onClicked: sheet.controller.save()
            }

            GuardedButton {
                objectName: "supportBundleOpenFolder"
                text: "Open folder"
                visible: sheet.controller.savedLocation.length > 0
                onClicked: sheet.controller.openFolder()
            }

            Controls.Button {
                text: "Close"
                enabled: !sheet.controller.saving
                onClicked: sheet.close()
            }
        }
    }
}
