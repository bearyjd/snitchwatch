// A Connections row's or group header's Allow or Deny (GuardedButton). A press
// takes what it would send (`drawn`); ConnectionRow.decideOnce sends that or
// nothing. Disabled, it gives up the focus, so it cannot take it back later.
import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

GuardedButton {
    id: button
    required property Item answers
    required property string choice
    property bool batch: false
    property string drawn: ""
    // How long a Deny lasts: an explicit PlainText contentItem, never the
    // attached `ToolTip.text` (issue #51).
    property string explanation: ""
    flat: true
    // A press takes no focus: the list focuses the selected row when it
    // shifts, and a button that loses the focus cancels its press.
    focusPolicy: Qt.TabFocus
    onPressed: button.drawn = button.answers.drawnAnswer(button.choice, button.batch)
    onCanceled: button.drawn = ""
    onEnabledChanged: if (!button.enabled) button.focus = false
    Accessible.description: button.explanation

    Controls.ToolTip {
        visible: button.hovered && button.explanation !== ""
        delay: Kirigami.Units.toolTipDelay
        contentItem: Controls.Label {
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            // The tooltip palette, not the window one.
            color: palette.toolTipText
            text: button.explanation
        }
    }
}
