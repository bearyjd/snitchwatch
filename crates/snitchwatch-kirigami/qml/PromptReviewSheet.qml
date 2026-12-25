// What the prompt banner's Review opens: the one request it held at the click,
// program and destination in full, whatever the Connections list's filter,
// grouping or collapse shows. Its answers are the inspector's own
// (PendingDecisionSheet.qml).
//
// The keyboard starts on the request; the arrow, page, Home and End keys
// scroll; the control it is on is kept on screen, and an answer scrolled away
// gives it back to the request.
import QtQuick
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

SizedOverlaySheet {
    id: review
    title: "Waiting connection"

    property var model: null
    property var bridgeFeed: null
    // PromptSlotBanner: its latch of answered rows is this sheet's too.
    property var answers: null
    readonly property bool answered: review.answers !== null
        && review.answers.answeredRows[review.rowId] === true
    // Copied at the click: a later holder never takes its place.
    property string rowId: ""
    property var details: ({})
    property bool pending: false
    // Not seen waiting yet, and still in time to arrive: grouped, the model
    // holds a new row back for 150 ms.
    readonly property bool arriving: !review.pending && arrival.running
        && !(review.bridgeFeed && review.bridgeFeed.ok === false)
    property Timer arrival: Timer { interval: 1000 }
    // Exposed for the headless probe (tests/prompt_banner_review_qml.rs).
    property alias decision: decisionSheet
    signal explained(string text)

    function show(id) {
        review.rowId = id;
        arrival.restart();
        review.refresh();
        opening.restart();
        review.open();
    }
    function stillWaiting() {
        review.refresh();
        return review.pending && !review.answered;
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
        // There, decided or not: nothing left to wait for.
        if (details.dstIp !== undefined)
            arrival.stop();
    }
    // So the next opening waits again before it takes a press, and so does the
    // banner under it.
    onClosed: {
        review.rowId = "";
        if (review.answers !== null)
            review.answers.rearm();
    }
    onOpened: (decisionSheet.visible ? decisionSheet.request : column).forceActiveFocus(Qt.PopupFocusReason)

    // The second click of a double-click on Review lands outside the sheet,
    // which would close it.
    property Timer opening: Timer { interval: Qt.styleHints.mouseDoubleClickInterval }
    // Inside the sheet's own item: a child of the window's overlay would keep
    // the overlay up, and it takes every click, after the sheet has closed.
    property Item openingShield: Item {
        parent: review.contentItem.parent
        z: 1000
        visible: review.opening.running

        // Past the window on every side.
        MouseArea {
            x: -10000
            y: -10000
            width: 20000
            height: 20000
            acceptedButtons: Qt.AllButtons
        }
    }

    // The sheet's scrolling area.
    readonly property Item view: column.parent ? column.parent.parent : null
    function scroll(to) {
        const view = review.view;
        const first = view.originY - view.topMargin;
        view.contentY = Math.max(first, Math.min(to, view.originY + view.contentHeight
                                                    + view.bottomMargin - view.height));
    }
    // The sheet's control with the keyboard, or null.
    function focused() {
        const item = column.Window.activeFocusItem;
        for (let it = item; it; it = it.parent)
            if (it === column)
                return item;
        return null;
    }
    function top(item) { return item.mapToItem(review.view.contentItem, 0, 0).y; }
    property bool handingBack: false
    // Scrolls to the control the keyboard moved to.
    function reveal() {
        const item = review.focused();
        if (!item || item === column || item.visualFocus === false || review.handingBack)
            return;
        const view = review.view, y = review.top(item), bottom = view.contentY + view.height;
        if (y < view.contentY || y >= bottom)
            review.scroll(y);
        else if (y + item.height > bottom && item.height <= view.height)
            review.scroll(y + item.height - view.height);
    }
    // An answer or menu not wholly on screen takes no key.
    function handBack() {
        const item = review.focused(), request = decisionSheet.request;
        if (!item || item === column || item === request)
            return;
        const y = review.top(item);
        if (y >= review.view.contentY - 0.5 && y + item.height <= review.view.contentY + review.view.height + 0.5)
            return;
        review.handingBack = true;
        request.forceActiveFocus(Qt.OtherFocusReason);
        review.handingBack = false;
    }
    // Once the layout has moved what it will. The request alone keeps the
    // keyboard off screen: scrolling back to it because something further down
    // grew would move the answers being read.
    function settle() {
        if (review.focused() !== decisionSheet.request)
            review.reveal();
        review.handBack();
    }
    Connections {
        target: column.Window.window
        function onActiveFocusItemChanged() { review.reveal(); }
    }
    Connections {
        target: review.view
        function onContentYChanged() { review.handBack(); }
        function onHeightChanged() { Qt.callLater(review.settle); }
        function onContentHeightChanged() { Qt.callLater(review.settle); }
    }
    Binding {
        target: decisionSheet.request
        property: "activeFocusOnTab"
        value: true
    }

    // A row the list doesn't show can go with no row signal at all.
    Connections {
        target: review.model
        enabled: review.rowId !== ""
        ignoreUnknownSignals: true
        function onDataChanged() { review.refresh(); }
        function onModelReset() { review.refresh(); }
        function onRowsInserted() { review.refresh(); }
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
        id: column
        Layout.preferredWidth: review.preferredWidth
        Keys.onPressed: event => {
            const line = Kirigami.Units.gridUnit * 2, page = review.view.height * 0.8;
            const at = review.view.contentY;
            const to = ({ [Qt.Key_Up]: at - line, [Qt.Key_Down]: at + line,
                          [Qt.Key_PageUp]: at - page, [Qt.Key_PageDown]: at + page,
                          [Qt.Key_Home]: -Infinity, [Qt.Key_End]: Infinity })[event.key];
            if (to === undefined)
                return;
            review.scroll(to);
            event.accepted = true;
        }

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: review.arriving
            type: Kirigami.MessageType.Information
            text: "Loading the waiting connection…"
        }

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: !review.pending && !review.arriving
            type: Kirigami.MessageType.Warning
            text: "This connection is no longer waiting for a decision. It may have "
                + "timed out (opensnitchd then applies its default action), been decided "
                + "elsewhere, or the connection to the background service may have been lost."
        }

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: review.pending && review.answered
            type: Kirigami.MessageType.Information
            text: "Your answer has been sent. This connection is shown as waiting until "
                + "the background service confirms it."
        }

        PendingDecisionSheet {
            id: decisionSheet
            objectName: "reviewDecision"
            Layout.fillWidth: true
            visible: review.pending && !review.answered
            // Its answers wait again whenever they appear.
            onVisibleChanged: if (visible) rearm()
            leftToRight: true
            stillWaiting: review.stillWaiting
            onSent: rowId => {
                if (review.answers !== null)
                    review.answers.latch(rowId, true);
            }
            rowId: review.rowId
            process: review.details.shownProgram || ""
            host: review.details.shownDestination || ""
            remoteIp: review.details.dstIp || ""
            bindableProcessPath: review.details.bindableProcessPath === true
            exactHostOnly: review.details.exactHostOnly === true
            appBoundRules: review.rowId !== "" && verdicts.rowAppBoundRules(review.rowId)
            decideLater: review.rowId !== "" && verdicts.rowDecideLater(review.rowId)
            deadlineMs: review.details.answerDeadlineMs || -1
            bridgeFeed: review.bridgeFeed
            // Sent or not, the sheet goes: cover where its answers were.
            onDecided: {
                if (review.answers !== null)
                    review.answers.coverWindow();
                review.close();
            }
            onExplained: text => review.explained(text)
        }

        // The scrolled area stops short of the column's end by one spacing.
        Item { Layout.preferredHeight: Kirigami.Units.largeSpacing }
    }
}
