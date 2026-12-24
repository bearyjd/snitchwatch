// A program's friendly label (`app_names.rs`) as the Connections list shows it.
// Display only: group keys stay path-based. A label that cannot be trusted
// (`programUnverified`: from the path's shape, a desktop file, or altered)
// gets a " ?" marker. That one, and the bare name of a program outside the
// system's directories, have the tail of the real path beside them and the full
// real path in a tooltip, because a program controls its own path and name.
// All text is data, so every label is PlainText.
import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami

Item {
    id: part

    // The ConnectionRow delegate: its programLabel, programLabelUnverified and
    // programPathTail roles are what is shown.
    property var src
    readonly property bool programUnverified: part.src ? part.src.programLabelUnverified : false
    // The real path for the tooltip, with unsafe characters shown as escapes.
    readonly property string fullPath: part.src ? part.src.programPathFull : ""
    property bool bold: false
    // The small face, for the program a header names beside its host.
    property bool small: false
    property color labelColor: Kirigami.Theme.textColor
    // Where a long label is cut: a host's end must stay.
    property int elide: Text.ElideRight
    property bool showTail: part.programUnverified
    // Whether the tail may go under the name, rather than shorten beside it.
    property bool wraps: false

    readonly property real spacing: Kirigami.Units.smallSpacing
    // Measured apart from the labels these widths place, else the bindings loop.
    // By text items, as font metrics come up short at some sizes.
    readonly property real nameText: Math.ceil(nameSize.implicitWidth)
    readonly property real tailText: Math.ceil(tailSize.implicitWidth)
    readonly property real tailWant: part.showTail
        ? Math.min(part.tailText, Kirigami.Units.gridUnit * 12) : 0
    // Set by hand: the height it gives lays the label out again, which a
    // binding would see as a loop.
    property bool under: false
    function place() { part.under = part.wraps && part.showTail && part.width < part.implicitWidth; }
    onWidthChanged: part.place()
    onImplicitWidthChanged: part.place()
    onShowTailChanged: part.place()
    onWrapsChanged: part.place()
    Component.onCompleted: part.place()

    // Asks for part of a long tail only, and draws it into any width it is given.
    implicitWidth: part.nameText + (part.showTail ? part.spacing + part.tailWant : 0)
    readonly property real fullWidth: part.nameText + (part.showTail ? part.spacing + part.tailText : 0)
    implicitHeight: part.under ? name.implicitHeight + tail.implicitHeight
        : Math.max(name.implicitHeight, part.showTail ? tail.implicitHeight : 0)

    Controls.Label {
        id: name
        y: part.under ? 0 : (part.height - name.height) / 2
        width: Math.min(part.nameText, part.under || !part.showTail ? part.width
            : Math.max(part.width / 2, part.width - part.spacing - part.tailWant))
        textFormat: Text.PlainText
        text: part.src.programLabel + (part.programUnverified ? " ?" : "")
        font.bold: part.bold
        color: part.labelColor
        // Cut in the middle, the " ?" stays.
        elide: part.programUnverified ? Text.ElideMiddle : part.elide
        HoverTip {
            text: part.fullPath
            onlyWhen: part.showTail
        }
    }
    Controls.Label {
        id: tail
        visible: part.showTail
        x: part.under ? 0 : name.width + part.spacing
        y: part.under ? name.height : (part.height - tail.height) / 2
        width: Math.max(0, Math.min(part.tailText, part.under ? part.width : part.width - tail.x))
        textFormat: Text.PlainText
        text: part.src.programPathTail
        opacity: part.small ? 1 : 0.7
        font: Kirigami.Theme.smallFont
        elide: Text.ElideMiddle
        HoverTip {
            text: part.fullPath
            onlyWhen: part.showTail
        }
    }
    Binding {
        target: name
        property: "font"
        value: Kirigami.Theme.smallFont
        when: part.small
    }
    // After the two labels, which are the first children.
    Text {
        id: nameSize
        visible: false
        textFormat: Text.PlainText
        font: name.font
        text: name.text
    }
    Text {
        id: tailSize
        visible: false
        textFormat: Text.PlainText
        font: tail.font
        text: tail.text
    }
}
