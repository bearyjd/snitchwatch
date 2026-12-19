// One row of the Status page: what is being reported, one state WORD (never
// colour alone: Healthy, Warning, Problem or Unknown), one sentence, an
// optional note and an optional link to the page with the detail. Read-only:
// the link only asks the page to open another page (`openRequested`). Every
// text is PlainText; callers pass fixed sentences or a model's fixed text.
import QtQuick
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

ColumnLayout {
    id: row

    // Suffix of the objectNames (`statusState_<key>`, ...).
    required property string key
    property string heading: ""
    property string stateWord: "Unknown"
    property string detail: ""
    property string note: ""
    // The link's label; empty = no link. `linkKey` is the page it opens.
    property string linkText: ""
    property string linkKey: ""
    signal openRequested(string key)

    Layout.fillWidth: true
    spacing: Kirigami.Units.smallSpacing

    RowLayout {
        Layout.fillWidth: true
        spacing: Kirigami.Units.largeSpacing

        SelectableText {
            level: 3
            textFormat: Text.PlainText
            wrapMode: Text.NoWrap
            text: row.heading
        }
        SelectableText {
            objectName: "statusState_" + row.key
            textFormat: Text.PlainText
            wrapMode: Text.NoWrap
            font.bold: true
            color: row.stateWord === "Healthy" ? Kirigami.Theme.positiveTextColor
                : row.stateWord === "Problem" ? Kirigami.Theme.negativeTextColor
                : row.stateWord === "Warning" ? Kirigami.Theme.neutralTextColor
                : Kirigami.Theme.textColor
            text: row.stateWord
            // Heard with its heading, not as a bare "Healthy" or "Problem".
            Accessible.name: row.heading + ": " + row.stateWord
        }
    }
    SelectableText {
        objectName: "statusDetail_" + row.key
        Layout.fillWidth: true
        textFormat: Text.PlainText
        wrapMode: Text.WordWrap
        text: row.detail
    }
    SelectableText {
        objectName: "statusNote_" + row.key
        Layout.fillWidth: true
        visible: text !== ""
        opacity: 0.7
        textFormat: Text.PlainText
        wrapMode: Text.WordWrap
        text: row.note
    }
    // A held Space cannot switch pages (GuardedButton).
    GuardedButton {
        objectName: "statusLink_" + row.key
        visible: row.linkText !== ""
        text: row.linkText
        onClicked: row.openRequested(row.linkKey)
    }
}
