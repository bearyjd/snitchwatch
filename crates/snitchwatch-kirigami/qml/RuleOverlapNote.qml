// A duplicate or over-broad finding from "Analyze rules" on a Rules row
// (R06, `rules::insights::overlap`): plain text naming the rules and the
// reason, and a link that opens the first rule named. It describes only;
// nothing here changes, disables or removes a rule.
import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami

RowLayout {
    id: root

    // One finding per line; empty without one.
    property string text: ""
    // The rule the link opens.
    property string by: ""
    signal showRule(string name)

    visible: root.text.length > 0
    Layout.fillWidth: true

    Controls.Label {
        objectName: "overlapLabel"
        textFormat: Text.PlainText
        text: root.text
        wrapMode: Text.Wrap
        font: Kirigami.Theme.smallFont
        color: Kirigami.Theme.neutralTextColor
        Layout.fillWidth: true
    }
    RoundedButton {
        objectName: "overlapShow"
        flat: true
        text: "Show rule"
        font: Kirigami.Theme.smallFont
        visible: root.by.length > 0
        onClicked: root.showRule(root.by)
    }
}
