// What the prompt banner's Review opens: the one request it held at the click,
// program and destination in full, whatever the Connections list's filter,
// grouping or collapse shows. Its answers are the inspector's own
// (PendingDecisionSheet.qml).
import QtQuick
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

SizedOverlaySheet {
    id: review
    title: "Waiting connection"

    property var model: null
    property var bridgeFeed: null
    // Copied at the click: a later holder never takes its place.
    property string rowId: ""
    property var details: ({})
    property bool pending: false
    // Exposed for the headless probe (tests/prompt_banner_review_qml.rs).
    property alias decision: decisionSheet
    signal explained(string text)

    function show(id) {
        review.rowId = id;
        review.refresh();
        review.open();
    }
    function refresh() {
        if (review.rowId === "")
            return;
        let details = {};
        try {
            details = JSON.parse(review.model.rowDetailsJson(review.rowId));
        } catch (e) {
            // Nothing to name: `pending` decides what shows.
        }
        review.details = details;
        review.pending = !(review.bridgeFeed && review.bridgeFeed.ok === false)
            && review.model.isPendingRow(review.rowId);
    }
    // So the next opening waits again before it takes a press.
    onClosed: review.rowId = ""

    // A row the list doesn't show can go with no row signal at all.
    Connections {
        target: review.model
        enabled: review.rowId !== ""
        ignoreUnknownSignals: true
        function onDataChanged() { review.refresh(); }
        function onModelReset() { review.refresh(); }
        function onRowsInserted() { review.refresh(); }
        function onRowsRemoved() { review.refresh(); }
        function onPendingCountChanged() { review.refresh(); }
        function onLiveUpdateApplied() { review.refresh(); }
    }
    Connections {
        target: review.bridgeFeed
        enabled: review.rowId !== ""
        ignoreUnknownSignals: true
        function onOkChanged() { review.refresh(); }
    }

    InlineVerdicts {
        id: verdicts
        model: review.model
        bridgeFeed: review.bridgeFeed
    }

    ColumnLayout {
        Layout.preferredWidth: review.preferredWidth

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: !review.pending
            type: Kirigami.MessageType.Warning
            text: "This connection is no longer waiting for a decision. It may have "
                + "timed out (opensnitchd then applies its default action), been decided "
                + "elsewhere, or the connection to the background service may have been lost."
        }

        PendingDecisionSheet {
            id: decisionSheet
            objectName: "reviewDecision"
            Layout.fillWidth: true
            visible: review.pending
            rowId: review.rowId
            process: review.details.shownProgram || ""
            host: review.details.shownDestination || ""
            remoteIp: review.details.dstIp || ""
            bindableProcessPath: review.details.bindableProcessPath === true
            appBoundRules: review.rowId !== "" && verdicts.rowAppBoundRules(review.rowId)
            decideLater: review.rowId !== "" && verdicts.rowDecideLater(review.rowId)
            deadlineMs: review.details.answerDeadlineMs || -1
            bridgeFeed: review.bridgeFeed
            onDecided: review.close()
            onExplained: text => review.explained(text)
        }
    }
}
