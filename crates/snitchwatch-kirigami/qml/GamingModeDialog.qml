import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Controls.Dialog {
    id: dialog
    objectName: "gamingModeDialog"
    required property GamingSession session

    title: "Gaming Mode"
    modal: true
    parent: Controls.Overlay.overlay
    anchors.centerIn: parent
    width: Math.min(parent ? parent.width - 2 * Kirigami.Units.largeSpacing : 460, 500)
    property bool startFailed: false
    readonly property int seconds: session.remainingSeconds
    readonly property string remainingText: Math.floor(seconds / 60) + " min " + (seconds % 60) + " s"

    onOpened: {
        startFailed = false;
        session.tick();
    }

    contentItem: ColumnLayout {
        spacing: Kirigami.Units.smallSpacing
        Controls.Label {
            Layout.fillWidth: true
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            text: "Temporarily hide automatic connection prompts and new pending-decision notifications. You can review a waiting prompt from the tray."
        }
        Controls.Label {
            Layout.fillWidth: true
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            text: "Filtering, your Silent Mode setting, and prompt deadlines stay in effect. If a prompt goes unanswered, the firewall’s configured default action applies as usual."
        }
        Controls.ComboBox {
            id: duration
            objectName: "gamingDuration"
            visible: dialog.seconds === 0
            Accessible.name: "Gaming Mode duration"
            textRole: "text"
            valueRole: "minutes"
            model: [{text: "15 minutes", minutes: 15}, {text: "30 minutes", minutes: 30}, {text: "1 hour", minutes: 60}]
            currentIndex: 1
        }
        Controls.Label {
            objectName: "gamingCountdown"
            Layout.fillWidth: true
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            text: dialog.seconds > 0 ? "Gaming Mode ends in " + dialog.remainingText + "."
                                     : "Gaming Mode is off."
        }
        Controls.Label {
            Layout.fillWidth: true
            visible: dialog.startFailed
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            text: "Gaming Mode could not start. Your prompt settings are unchanged."
        }
    }

    footer: Controls.DialogButtonBox {
        GuardedButton {
            text: "Close"
            onClicked: dialog.close()
        }
        GuardedButton {
            objectName: "gamingStart"
            visible: dialog.seconds === 0
            text: "Start Gaming Mode"
            onClicked: dialog.startFailed = !dialog.session.start(duration.currentValue)
        }
        GuardedButton {
            objectName: "gamingStop"
            visible: dialog.seconds > 0
            text: "End Gaming Mode now"
            onClicked: dialog.session.stop()
        }
    }
}
