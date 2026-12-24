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
    // Kept from the labels' change signals, else the bindings loop.
    property real nameWant: 0
    property real ownerWant: 0
    readonly property bool pending: title.src.groupPending > 0
    readonly property bool named: title.src.groupLevel > 0 && title.pending
    // The name's room on the first line: all of it where the header can be
    // answered, else enough to tell it by.
    readonly property real nameRoom: title.pending ? title.nameWant
        : Math.min(title.nameWant, Kirigami.Units.gridUnit * (title.src.programPathTail !== "" ? 10 : 6))
    readonly property real names: title.nameRoom + (title.named ? title.gap + title.ownerWant : 0)
    // The width it all takes on one line.
    readonly property real oneLine: title.names + title.gap + counts.implicitWidth
    readonly property bool beside: title.width >= title.oneLine
    // Nothing is cut to share a line: the counts go down first, then the
    // program, which has the width to itself.
    readonly property bool ownerBelow: title.named && title.width < title.names
    // The width the program is sure of. It is drawn into what the name leaves too.
    readonly property real ownerWidth: title.named ? Math.min(title.ownerWant, title.width) : 0
    readonly property real lineHeight: Math.max(name.implicitHeight, title.beside ? counts.implicitHeight : 0,
        title.named && !title.ownerBelow ? owner.height : 0)
    readonly property bool countsByOwner: title.ownerBelow
        && title.ownerWidth + title.gap + counts.implicitWidth <= title.width
    readonly property real countsTop: title.lineHeight + (title.ownerBelow && !title.countsByOwner ? owner.height : 0)

    implicitWidth: title.oneLine
    implicitHeight: title.beside ? title.lineHeight
        : title.countsTop + Math.max(counts.implicitHeight, title.countsByOwner ? owner.height : 0)

    ProgramLabel {
        id: name
        y: (title.lineHeight - name.height) / 2
        width: Math.max(0, Math.min(name.fullWidth,
            title.width - (title.beside ? counts.implicitWidth + title.gap : 0)
            - (title.named && !title.ownerBelow ? title.ownerWidth + title.gap : 0)))
        height: name.implicitHeight
        // Hidden on a connection's row, which must not lay its name out again.
        src: title.src.isGroupHeader ? title.src : owner.src
        onImplicitWidthChanged: title.nameWant = name.implicitWidth
        Component.onCompleted: title.nameWant = name.implicitWidth
        showTail: title.src.programPathTail !== ""
        wraps: title.pending
        bold: title.src.groupLevel < 2
        elide: title.src.groupLevel > 0 ? Text.ElideMiddle : Text.ElideRight
        labelColor: title.src.groupPending > 0 ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.textColor
    }
    // The program a domain or host header answers for, its marker included.
    ProgramLabel {
        id: owner
        objectName: "groupProgramLabel"
        readonly property string text: title.src.actions.groupProgramText(title.src)
        visible: title.named
        x: title.ownerBelow ? 0 : name.width + title.gap
        y: title.ownerBelow ? title.lineHeight : (title.lineHeight - owner.height) / 2
        width: title.named ? Math.max(0, Math.min(owner.fullWidth,
            title.width - (title.ownerBelow ? 0 : name.width + title.gap)
            - ((title.ownerBelow ? title.countsByOwner : title.beside) ? counts.implicitWidth + title.gap : 0))) : 0
        height: owner.implicitHeight
        src: QtObject {
            readonly property string programLabel: title.src.groupProgram
            readonly property bool programLabelUnverified: false
            readonly property string programPathTail: title.src.groupProgramTail
            readonly property string programPathFull: title.src.groupProgramPath
        }
        onImplicitWidthChanged: title.ownerWant = owner.implicitWidth
        Component.onCompleted: title.ownerWant = owner.implicitWidth
        showTail: title.src.groupProgramTail !== ""
        wraps: true
        small: true
        elide: Text.ElideMiddle
        opacity: 0.7
    }
    RowLayout {
        id: counts
        spacing: title.gap
        readonly property real followed: (title.ownerBelow ? 0 : name.width + title.gap)
            + (title.named ? owner.width + title.gap : 0)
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
