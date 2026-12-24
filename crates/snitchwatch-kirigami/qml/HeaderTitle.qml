// A group header's title: its name, the program a domain or host header answers
// for, then the connection count and the pending chip. A header that can be
// answered never cuts its name to keep any of the others on its line.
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
    readonly property real ownerSpacing: Kirigami.Units.smallSpacing
    readonly property real ownerNameText: Math.ceil(ownerNameSize.implicitWidth)
    readonly property real ownerTailText: Math.ceil(ownerTailSize.implicitWidth)
    readonly property bool pending: title.src.groupPending > 0
    readonly property bool named: title.src.groupLevel > 0 && title.pending
    // A program's name with its path gets more, so the path's end still reads.
    readonly property bool pathed: title.named && title.src.groupProgramTail !== ""
    readonly property real ownerText: title.ownerNameText
        + (title.pathed ? title.ownerSpacing + title.ownerTailText : 0)
    readonly property real ownerLeast: Math.min(title.ownerText, Kirigami.Units.gridUnit * (title.pathed ? 10 : 3))
    readonly property real ownerWant: title.named ? title.ownerLeast + title.gap : 0
    // The name's room on the first line: all of it where the header can be
    // answered, else enough to tell it by.
    readonly property real nameRoom: title.pending ? title.nameWant
        : Math.min(title.nameWant, Kirigami.Units.gridUnit * (title.src.programPathTail !== "" ? 10 : 6))
    // The width it all takes on one line.
    readonly property real oneLine: title.nameRoom + title.ownerWant + title.gap + counts.implicitWidth
    readonly property bool beside: title.width >= title.oneLine
    // Left for the names on the first line.
    readonly property real room: title.beside ? title.width - counts.implicitWidth - title.gap : title.width
    // The host comes first. Where sharing the line would cut it, the program's
    // name goes under it, with the counts.
    readonly property bool ownerBelow: title.named && !title.beside
        && title.width - title.ownerWant < title.nameRoom
    // A long one is shortened, its end kept; under the host it has the line.
    readonly property real ownerWidth: !title.named ? 0 : title.ownerBelow ? Math.min(title.ownerText, title.width)
        : Math.max(title.ownerLeast, Math.min(title.ownerText, title.room - title.nameWant - title.gap,
            Kirigami.Units.gridUnit * (title.pathed ? 12 : 6)))
    readonly property real lineHeight: Math.max(name.implicitHeight, title.beside ? counts.implicitHeight : 0)
    readonly property bool countsByOwner: title.ownerBelow
        && title.ownerWidth + title.gap + counts.implicitWidth <= title.width
    readonly property real countsTop: title.lineHeight + (title.ownerBelow && !title.countsByOwner ? owner.height : 0)

    implicitWidth: title.oneLine
    implicitHeight: title.beside ? title.lineHeight : title.countsTop + counts.implicitHeight

    Text {
        id: ownerNameSize
        visible: false
        textFormat: Text.PlainText
        font: ownerName.font
        text: title.src.groupProgram
    }
    Text {
        id: ownerTailSize
        visible: false
        textFormat: Text.PlainText
        font: ownerName.font
        text: title.src.groupProgramTail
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
        showTail: title.src.programPathTail !== ""
        wraps: title.pending
        bold: title.src.groupLevel < 2
        elide: title.src.groupLevel > 0 ? Text.ElideMiddle : Text.ElideRight
        labelColor: title.src.groupPending > 0 ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.textColor
    }
    // The program's name and the end of its path, apart: the name gives way
    // first, so a shortened pair still reads as a path.
    Item {
        id: owner
        objectName: "groupProgramLabel"
        readonly property string text: title.src.actions.groupProgramText(title.src)
        visible: title.named
        x: title.ownerBelow ? 0 : name.width + title.gap
        y: title.ownerBelow ? title.lineHeight : (title.lineHeight - owner.height) / 2
        width: title.ownerWidth
        height: ownerName.height
        implicitWidth: title.ownerText
        opacity: 0.7
        Controls.Label {
            id: ownerName
            width: Math.min(title.ownerNameText, !title.pathed ? owner.width
                : Math.max(Math.min(title.ownerNameText, Kirigami.Units.gridUnit * 3),
                           owner.width - title.ownerSpacing - title.ownerTailText))
            textFormat: Text.PlainText
            text: title.src.groupProgram
            elide: Text.ElideMiddle
            font: Kirigami.Theme.smallFont
        }
        Controls.Label {
            visible: title.pathed
            x: ownerName.width + title.ownerSpacing
            width: Math.max(0, Math.min(title.ownerTailText, owner.width - x))
            textFormat: Text.PlainText
            text: title.src.groupProgramTail
            elide: Text.ElideMiddle
            font: Kirigami.Theme.smallFont
        }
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
