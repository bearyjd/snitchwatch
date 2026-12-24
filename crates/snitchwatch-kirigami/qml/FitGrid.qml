// Controls in one line when they fit in `available`, else in as many columns
// as do, so a narrow list never pushes an answer outside its row.
import QtQuick
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

GridLayout {
    id: grid

    property real available: Infinity
    property real gap: Kirigami.Units.smallSpacing
    columnSpacing: grid.gap
    rowSpacing: Kirigami.Units.smallSpacing

    readonly property var shown: Array.from(grid.children).filter(child => child.visible)
    // The width it all needs in one line, however it is wrapped now.
    readonly property real oneLine: grid.shown.reduce(
        (sum, child) => sum + (child.oneLine !== undefined ? child.oneLine : child.implicitWidth),
        grid.gap * Math.max(0, grid.shown.length - 1))

    function fits(count) {
        const widest = [];
        grid.shown.forEach((child, i) => widest[i % count] = Math.max(widest[i % count] || 0, child.implicitWidth));
        return widest.reduce((sum, width) => sum + width, grid.gap * (count - 1)) <= grid.available;
    }
    columns: {
        // One line while it fits, or before the row has its width: a count
        // that shown and hidden controls don't change, so no second layout.
        if (grid.available <= 0 || grid.oneLine <= grid.available) return Math.max(1, grid.children.length);
        for (let count = grid.shown.length - 1; count > 1; --count)
            if (grid.fits(count)) return count;
        return 1;
    }
}
