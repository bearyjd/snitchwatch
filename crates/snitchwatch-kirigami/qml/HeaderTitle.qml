// A group header's title: its name, the program a domain or host header answers
// for, then the connection count and the pending chip. The counts go under the
// name only when the line cannot hold them.
import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami

Item {
    id: title

    // The ConnectionRow delegate.
    required property Item src
    // The counts follow the name, rather than end the line.
    property bool packed: false

    readonly property real gap: Kirigami.Units.largeSpacing
    // Measured apart from the items these widths place, else the bindings loop.
    property real nameWant: 0
    readonly property real ownerText: Math.ceil(ownerMetrics.advanceWidth) + 1
    readonly property bool named: title.src.groupLevel > 0 && title.src.groupPending > 0
    // The least the program's name takes beside the header's: all of a short one.
    readonly property real ownerWant: title.named
        ? Math.min(title.ownerText, Kirigami.Units.gridUnit * 3) + title.gap : 0
    // The name's room on the first line: a host keeps its end.
    readonly property real nameRoom: Math.min(title.nameWant, Kirigami.Units.gridUnit
        * (title.src.groupPending === 0 ? 6 : title.src.groupLevel > 0 ? 10 : 8))
    // The width it all takes on one line, the name cut to its room.
    readonly property real oneLine: title.nameRoom + title.ownerWant + title.gap + counts.implicitWidth
    readonly property bool beside: title.width >= title.oneLine
    // Left for the names on the first line.
    readonly property real room: title.beside ? title.width - counts.implicitWidth - title.gap : title.width
    // The host comes first. Where the line would cost it its end, the program's
    // name goes under it, with the counts.
    readonly property bool ownerBelow: title.named && !title.beside && title.width - title.ownerWant
        < Math.min(title.nameWant, Kirigami.Units.gridUnit * 13)
    // A long program name is shortened, down to three units.
    readonly property real ownerWidth: title.named ? Math.min(title.ownerText, Math.max(Kirigami.Units.gridUnit * 3,
        Math.min(Kirigami.Units.gridUnit * 6, title.room - (title.ownerBelow ? counts.implicitWidth
            : title.nameWant) - title.gap))) : 0
    readonly property real lineHeight: Math.max(name.implicitHeight, title.beside ? counts.implicitHeight : 0)
    readonly property bool countsByOwner: title.ownerBelow
        && title.ownerWidth + title.gap + counts.implicitWidth <= title.width
    readonly property real countsTop: title.lineHeight + (title.ownerBelow && !title.countsByOwner ? owner.height : 0)

    implicitWidth: title.oneLine
    implicitHeight: title.beside ? title.lineHeight : title.countsTop + counts.implicitHeight

    TextMetrics {
        id: ownerMetrics
        font: owner.font
        text: owner.text
    }
    ProgramLabel {
        id: name
        y: (title.lineHeight - name.height) / 2
        width: Math.max(0, Math.min(title.nameWant,
            title.room - (title.named && !title.ownerBelow ? title.ownerWidth + title.gap : 0)))
        height: name.implicitHeight
        src: title.src
        onImplicitWidthChanged: title.nameWant = name.implicitWidth
        Component.onCompleted: title.nameWant = name.implicitWidth
        bold: title.src.groupLevel < 2
        elide: title.src.groupLevel > 0 ? Text.ElideMiddle : Text.ElideRight
        labelColor: title.src.groupPending > 0 ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.textColor
    }
    Controls.Label {
        id: owner
        objectName: "groupProgramLabel"
        visible: title.named
        x: title.ownerBelow ? 0 : name.width + title.gap
        y: title.ownerBelow ? title.lineHeight : (title.lineHeight - owner.height) / 2
        width: title.ownerWidth
        textFormat: Text.PlainText
        text: title.src.groupProgram
        elide: Text.ElideMiddle
        opacity: 0.7
        font: Kirigami.Theme.smallFont
    }
    RowLayout {
        id: counts
        spacing: title.gap
        readonly property real followed: (title.ownerBelow ? 0 : name.width + title.gap)
            + (title.named ? title.ownerWidth + title.gap : 0)
        x: title.beside ? (title.packed ? counts.followed : title.width - counts.width)
            : title.countsByOwner ? counts.followed : 0
        y: title.beside ? (title.lineHeight - counts.height) / 2 : title.countsTop
        width: counts.implicitWidth
        height: counts.implicitHeight
        Controls.Label {
            text: title.src.actions.totalText(title.src)
            color: Kirigami.Theme.disabledTextColor
        }
        GroupPendingBadge {
            visible: title.src.groupPending > 0
            count: title.src.groupPending
        }
    }
}
