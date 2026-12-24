// A Connections row's counts and buttons: at the end of the row while the text
// beside them still has room to name the request, else on lines below it.
import QtQuick
import org.kde.kirigami as Kirigami

FitGrid {
    id: answers

    required property Item owner
    readonly property real edge: Kirigami.Units.largeSpacing
    // Room for a program, a host and its end: some 34 characters and the
    // row's indent, glyph, icon and verdict.
    readonly property real textRoom: metrics.averageCharacterWidth * 34 + Kirigami.Units.gridUnit * 7
    // What the row's own text wants beside the answers.
    property real room: answers.textRoom
    // Neither before the row has its width.
    readonly property bool tight: answers.owner.width > 0 && answers.owner.width < answers.textRoom
    readonly property bool stacked: answers.owner.width > 0 && answers.oneLine > 0
        && answers.owner.width - answers.oneLine
        < answers.owner.depth * Kirigami.Units.gridUnit + answers.room
    readonly property real below: answers.owner.verdictCountsItem.height + Kirigami.Units.smallSpacing
    // What the text beside or above gives up.
    readonly property real claimRight: answers.stacked || answers.oneLine === 0 ? 0 : answers.width + answers.edge
    readonly property real claimBelow: answers.stacked ? answers.implicitHeight + Kirigami.Units.smallSpacing : 0
    // The row's height for text this high, without the margins.
    function fitted(text) {
        return answers.stacked ? text + answers.claimBelow : Math.max(text, answers.implicitHeight);
    }

    gap: answers.edge
    available: answers.owner.width - answers.edge * 2
    width: answers.available > 0 ? Math.min(answers.implicitWidth, answers.available) : answers.implicitWidth
    height: answers.stacked ? answers.implicitHeight
        : answers.owner.height - answers.below - Kirigami.Units.smallSpacing
    x: answers.owner.width - answers.width - answers.edge
    y: answers.owner.height - answers.below - answers.height
    z: 1

    FontMetrics { id: metrics }
}
