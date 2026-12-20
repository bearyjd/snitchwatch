import QtQuick

Item {
    id: selection
    visible: false
    required property var connectionsPage
    property var controller: null
    property bool demo: false

    readonly property string row: connectionsPage.inspecting && connectionsPage.inspectSameSource && !connectionsPage.inspectNoLongerPending
        && (demo || !connectionsPage.bridgeFeed || connectionsPage.bridgeFeed.ok !== false) ? connectionsPage.inspectId : ""
    readonly property string source: connectionsPage.inspectSession

    function sync() {
        if (!controller)
            return;
        controller.selectRow(row, source);
        if (row !== "" && !controller.enabled && !demo)
            controller.refresh();
    }

    onRowChanged: sync()
    onSourceChanged: sync()
    onControllerChanged: sync()
    Component.onDestruction: if (controller) controller.selectRow("", "")

    Connections {
        target: selection.controller
        function onAvailableChanged() { selection.sync(); }
    }

    Timer {
        interval: 5000
        repeat: true
        running: selection.controller !== null && selection.controller.enabled
            && selection.row !== "" && !selection.demo
        onTriggered: selection.controller.refresh()
    }
}
