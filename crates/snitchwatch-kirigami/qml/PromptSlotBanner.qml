// Who holds opensnitchd's single prompt slot (plan
// docs/superpowers/plans/2026-10-08-prompt-slot-ux.md, part A, with the
// honesty half of issue #78). main.qml floats it over every page while the
// live bridge session reports a holder.
//
// The heading is fixed text: InlineMessage renders its text as markup (issue
// #51). The program, host, wait and count come from PromptSlotStatus.text, in
// a PlainText label.
//
// Its program and destination (host and port, from the model row) come first,
// shortened in the middle: side by side when the window is short, where the
// heading goes too. Then the answers, then the waiting text, which scrolls in
// what is left. No answer works unless the program and destination are wholly
// inside the window. When the answers move or change size, as when a banner
// above arrives, they are armed afresh.
//
// "Allow" and "Deny" answer the holder with the Connections page's inline
// semantics (InlineVerdicts.qml). As on a list row, Allow names the duration it
// sends, "Allow (Forever)" for one; plain "Allow" is once only. Deny's tooltip
// and accessible description say how long it lasts, as a row's do. If either
// changes under a press, or the program or destination does, nothing is sent.
// Allow keeps the width of its longest label, and "Decide later" its space while
// not offered, so no answer moves from one prompt to the next. When an answer
// hides the banner, its old area takes pointer input for one double-click
// interval more. They are enabled only while the model
// holds the row as pending (the bridge announces the row before the holder,
// and grouped mode can buffer it), only once a holder has been on screen for
// `armDelayMs` (so a double-click meant for one prompt can't answer the next
// one that takes its place), and each holder is answered at most once.
// "Review" opens the Connections page, whose auto-select picks the row.
// "Decide later" (Part C) shows only while the holder's bridge session takes
// it, under the same arming.
//
// The three answers are AnswerButtons: a press or key answers only the holder
// it began on. They sit with Review in a wrapping row of the banner's own, never
// in an overflow menu. The banner takes every pointer event over its own area,
// so nothing beneath gets a second click on a just-disabled answer. An answer
// that had the focus leaves it on that row, not on an answer; when the banner
// hides, the focus goes back where it came from.
import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

ColumnLayout {
    id: banner
    spacing: 0

    // PromptSlotStatus, or a stand-in with supported/held/rowId/text.
    property var status: null
    property var model: null
    property var bridgeFeed: null

    // A once-only Deny's explanation, for the window to show.
    signal explained(string text)
    signal reviewRequested()

    // The holder this banner answered; another holder can be answered again.
    property string answeredRowId: ""
    // How long a holder must be shown before it can be answered. Restarted
    // whenever the holder changes or the banner reappears.
    property int armDelayMs: 750
    property bool armed: false
    readonly property string rowId: banner.status ? banner.status.rowId : ""
    readonly property bool shown: banner.status !== null && banner.status.supported === true
        && banner.status.held === true
        && !(banner.bridgeFeed !== null && banner.bridgeFeed.ok === false)
    // Reading `pendingCount` re-evaluates this as rows come and go.
    readonly property bool actionable: banner.shown && banner.armed && banner.identityShown
        && banner.answeredRowId !== banner.rowId
        && banner.model !== null && banner.model.pendingCount >= 0
        && banner.model.isPendingRow(banner.rowId)
    // Exposed for the headless probe (tests/prompt_slot_banner_qml.rs).
    property alias label: holderLabel
    // Whether the holder's bridge session takes "Decide later" (Part C).
    readonly property bool decideLaterOffered: verdicts.rowDecideLater(banner.rowId)

    // The banner's top in the window.
    readonly property real windowTop: {
        let y = 0;
        for (let it = banner; it; it = it.parent)
            y += it.y;
        return y;
    }
    // The height the window leaves it, and what the answers take of that. The
    // layout depends on nothing about the holder but these.
    readonly property real room: banner.Window.height - banner.windowTop
    readonly property real identityRoom: banner.room - answerBlock.implicitHeight - Kirigami.Units.smallSpacing
    readonly property real lineHeight: Math.ceil(metrics.height)
    readonly property bool identityStacked: banner.identityRoom >= banner.lineHeight * 2
    readonly property bool headingShown: banner.identityRoom
        >= heading.implicitHeight + banner.lineHeight * 4
    // The program and destination are both there, whole, inside the window.
    readonly property bool identityShown: banner.programText !== "" && banner.destinationText !== ""
        && identityBlock.width > 0 && identityBlock.height >= identityBlock.implicitHeight - 0.5
        && banner.windowTop + identityBlock.y >= 0
        && banner.windowTop + identityBlock.y + identityBlock.height <= banner.Window.height + 0.5

    visible: banner.shown

    // Where the answers are: a press aimed at one must not land on another.
    readonly property real answersTop: banner.windowTop + answerBlock.y
    onAnswersTopChanged: banner.rearm()

    // The next holder is read from its first line.
    onRowIdChanged: {
        // Another holder, not this banner's answer, is what may hide it next.
        if (banner.rowId !== "")
            banner.answered = false;
        holderScroll.contentY = 0;
        banner.rearm();
    }
    onIdentityShownChanged: banner.rearm()
    onProgramTextChanged: banner.rearm()
    onDestinationTextChanged: banner.rearm()
    onShownChanged: {
        banner.rearm();
        if (banner.shown) {
            shieldTimer.stop();
            return;
        }
        if (banner.answered) {
            banner.answered = false;
            banner.coverOldArea();
        }
        // Once the banner is out of the focus chain.
        Qt.callLater(banner.handFocusOn);
    }
    Component.onCompleted: banner.rearm()

    // This holder was answered here: hiding next covers where the banner was.
    property bool answered: false
    function coverOldArea() {
        const window = banner.Window.contentItem;
        if (!window)
            return;
        const at = banner.mapToItem(window, 0, 0);
        shield.x = at.x;
        shield.y = at.y;
        shield.width = banner.width;
        shield.height = banner.height;
        shieldTimer.restart();
    }

    // Where the keyboard was before it came into the banner.
    property Item cameFrom: null
    function holds(item) {
        for (let it = item; it; it = it.parent)
            if (it === banner)
                return true;
        return false;
    }
    Connections {
        target: banner.Window.window
        function onActiveFocusItemChanged() {
            const item = banner.Window.activeFocusItem;
            // A disabled control drops the focus on the window's own item for a
            // moment: that is not a place to go back to.
            if (item && item !== banner.Window.contentItem && !banner.holds(item))
                banner.cameFrom = item;
        }
    }
    function handFocusOn() {
        if (banner.shown || !banner.holds(banner.Window.activeFocusItem))
            return;
        const back = banner.cameFrom;
        const next = back && back.visible && back.enabled ? back : answers.nextItemInFocusChain(true);
        if (next)
            next.forceActiveFocus(Qt.OtherFocusReason);
    }

    function rearm() {
        banner.armed = false;
        if (banner.shown) {
            armTimer.restart();
        } else {
            armTimer.stop();
        }
    }

    // Declared first, so it lies under the answers and the text.
    Item {
        MouseArea {
            width: banner.width
            height: banner.height
            acceptedButtons: Qt.AllButtons
            hoverEnabled: true
            onWheel: wheel => wheel.accepted = true
        }
    }

    // Under the pointer where an answered banner was, over the page; it looks
    // like nothing and takes no keys.
    Item {
        id: shield
        parent: banner.Window.contentItem
        z: 999
        visible: shieldTimer.running

        MouseArea {
            anchors.fill: parent
            acceptedButtons: Qt.AllButtons
            hoverEnabled: true
            onWheel: wheel => wheel.accepted = true
        }
    }

    Timer {
        id: shieldTimer
        interval: Qt.styleHints.mouseDoubleClickInterval
    }

    Timer {
        id: armTimer
        interval: banner.armDelayMs
        repeat: false
        onTriggered: banner.armed = true
    }

    InlineVerdicts {
        id: verdicts
        model: banner.model
        bridgeFeed: banner.bridgeFeed
        onExplained: text => {
            // Nothing was sent, so no answer hides the banner.
            if (text === verdicts.decideLaterNotSentSentence)
                banner.answered = false;
            banner.explained(text);
        }
    }

    // Disabled (answered, next holder, free slot) cancels a press and hands the
    // focus to the row. GuardedButton ignores a Space auto-repeat; Qt's other
    // click keys (Return under some themes) must not repeat onto a later holder
    // either.
    component AnswerButton: GuardedButton {
        enabled: banner.actionable
        onEnabledChanged: {
            if (!enabled && focus) {
                focus = false;
                answers.focus = true;
            }
        }
        function dropRepeat(event) {
            if (event.isAutoRepeat && [Qt.Key_Return, Qt.Key_Enter, Qt.Key_Select].includes(event.key))
                event.accepted = true;
        }
        Keys.onPressed: event => dropRepeat(event)
        Keys.onReleased: event => dropRepeat(event)
    }

    // What Allow and Deny would send, as a list row's buttons say it.
    // `rowChanges` has them read again as the model changes. Nothing is read
    // while the banner is hidden.
    property int rowChanges: 0
    readonly property string allowText: {
        banner.rowChanges;
        return banner.shown ? verdicts.allowLabel(banner.rowId) : "";
    }
    readonly property string denyText: {
        banner.rowChanges;
        return banner.shown ? verdicts.denyText(banner.rowId) : "";
    }
    // The model row's program and destination; empty until it holds the row.
    readonly property var identity: {
        banner.rowChanges;
        if (!banner.shown || !banner.model)
            return ({});
        try {
            return JSON.parse(banner.model.rowDetailsJson(banner.rowId));
        } catch (e) {
            return ({});
        }
    }
    readonly property string programText: banner.identity.shownProgram || ""
    readonly property string destinationText: banner.identity.shownDestination || ""
    // New words cancel a press begun under the old ones.
    onAllowTextChanged: banner.rearm()
    onDenyTextChanged: banner.rearm()

    Connections {
        target: banner.model
        enabled: banner.shown
        ignoreUnknownSignals: true
        function onDataChanged() { banner.rowChanges += 1; }
        function onModelReset() { banner.rowChanges += 1; }
        function onRowsInserted() { banner.rowChanges += 1; }
    }

    function answer(choice) {
        if (!banner.actionable) {
            return;
        }
        // The bridge's capability changes with no signal: send only what the
        // button says.
        if (choice === "allow" ? verdicts.allowLabel(banner.rowId) !== banner.allowText
                               : verdicts.denyText(banner.rowId) !== banner.denyText) {
            banner.rowChanges += 1;
            return;
        }
        banner.answeredRowId = banner.rowId;
        // Set first: the banner can hide during the call.
        banner.answered = true;
        if (!verdicts.submit(banner.rowId, choice))
            banner.answered = false;
    }

    function putOff() {
        if (!banner.actionable) {
            return;
        }
        banner.answeredRowId = banner.rowId;
        banner.answered = true;
        verdicts.decideLater(banner.rowId);
    }

    FontMetrics { id: metrics }

    // Kept at its own height inside: Kirigami gives a hidden one none, and the
    // layout is decided from it.
    Item {
        Layout.fillWidth: true
        implicitHeight: banner.headingShown ? heading.implicitHeight : 0
        // A layout takes an implicit height of 0 to mean "keep the old one".
        Layout.preferredHeight: implicitHeight
        opacity: banner.headingShown ? 1 : 0
        clip: true

        Kirigami.InlineMessage {
            id: heading
            width: parent.width
            visible: true
            property bool textTraceable: true
            type: Kirigami.MessageType.Warning
            text: "A connection is waiting for your answer."
        }
    }

    // External text: PlainText, shortened in the middle so both ends stay.
    component IdentityLabel: Controls.Label {
        id: part
        property string full: ""
        height: banner.lineHeight
        textFormat: Text.PlainText
        elide: Text.ElideMiddle
        font.bold: true
        verticalAlignment: Text.AlignVCenter
        HoverTip {
            text: part.full
            onlyWhen: part.truncated
        }
    }

    Rectangle {
        id: identityBlock
        Layout.fillWidth: true
        implicitHeight: (banner.identityStacked ? 2 : 1) * banner.lineHeight + Kirigami.Units.smallSpacing
        color: Kirigami.Theme.backgroundColor

        // Side by side, neither takes the other's half.
        Item {
            id: identityLine
            anchors.fill: parent
            anchors.leftMargin: Kirigami.Units.smallSpacing
            anchors.rightMargin: Kirigami.Units.smallSpacing
            readonly property real half: (identityLine.width - Kirigami.Units.largeSpacing) / 2

            IdentityLabel {
                id: programLabel
                objectName: "holderProgram"
                text: banner.programText
                full: banner.programText
                width: banner.identityStacked ? identityLine.width : Math.min(programLabel.implicitWidth,
                    Math.max(identityLine.half, identityLine.width - Kirigami.Units.largeSpacing
                             - destinationLabel.implicitWidth))
            }
            IdentityLabel {
                id: destinationLabel
                objectName: "holderDestination"
                text: "→ " + banner.destinationText
                full: "to " + banner.destinationText
                Accessible.name: destinationLabel.full
                x: banner.identityStacked ? 0 : programLabel.width + Kirigami.Units.largeSpacing
                y: banner.identityStacked ? banner.lineHeight : 0
                width: identityLine.width - destinationLabel.x
            }
        }
    }

    Rectangle {
        id: answerBlock
        Layout.fillWidth: true
        implicitHeight: answers.implicitHeight + Kirigami.Units.smallSpacing * 2
        color: Kirigami.Theme.backgroundColor
        onWidthChanged: banner.rearm()
        onHeightChanged: banner.rearm()

        Flow {
            id: answers
            anchors.fill: parent
            anchors.margins: Kirigami.Units.smallSpacing
            spacing: Kirigami.Units.smallSpacing
            // A Tab stop only while it holds the focus: Qt moves Tab on from
            // nothing else.
            activeFocusOnTab: answers.activeFocus
            Accessible.role: Accessible.Grouping
            Accessible.name: "Answers to the waiting connection"

            // Allow is as wide as its longest label.
            readonly property real allowWidth: {
                let widest = 0;
                for (let i = 0; i < allowSizes.count; ++i) {
                    const size = allowSizes.itemAt(i);
                    widest = Math.max(widest, size ? size.implicitWidth : 0);
                }
                return widest;
            }

            AnswerButton {
                width: Math.max(implicitWidth, answers.allowWidth)
                text: banner.allowText
                icon.name: "dialog-ok-apply"
                onClicked: banner.answer("allow")
            }
            AnswerButton {
                id: denyButton
                text: "Deny"
                icon.name: "edit-delete-remove"
                onClicked: banner.answer("deny")
                Accessible.description: banner.denyText

                // PlainText, never the attached `ToolTip.text` (issue #51).
                Controls.ToolTip {
                    visible: denyButton.hovered
                    delay: Kirigami.Units.toolTipDelay
                    contentItem: Controls.Label {
                        textFormat: Text.PlainText
                        wrapMode: Text.Wrap
                        color: palette.toolTipText
                        text: banner.denyText
                    }
                }
            }
            AnswerButton {
                id: laterButton
                text: "Decide later"
                icon.name: "chronometer-pause"
                visible: banner.decideLaterOffered
                // Hidden keeps the focus; disabled, no key reaches it.
                enabled: banner.actionable && banner.decideLaterOffered
                onClicked: banner.putOff()
            }
            // Its space while not offered, so Review never takes it.
            Item {
                visible: !banner.decideLaterOffered
                width: laterButton.implicitWidth
                height: laterButton.implicitHeight
            }
            GuardedButton {
                text: "Review"
                icon.name: "view-list-details"
                // As above: the whole banner hides.
                enabled: banner.shown
                onClicked: banner.reviewRequested()
            }
        }

        // Where the keyboard rests after an answer.
        Rectangle {
            objectName: "answersFocus"
            anchors.fill: parent
            visible: answers.activeFocus && !answers.children.some(child => child.activeFocus)
            color: "transparent"
            border.width: 2
            border.color: Kirigami.Theme.focusColor
            radius: Kirigami.Units.smallSpacing
        }
    }

    // Sizes only; never shown.
    Repeater {
        id: allowSizes
        model: Durations.all
        GuardedButton {
            required property var modelData
            visible: false
            text: modelData.token === "this_time" ? "Allow" : "Allow (" + modelData.label + ")"
            icon.name: "dialog-ok-apply"
        }
    }

    // The waiting text takes what is left of the window and scrolls; with no
    // room for a line, none.
    Rectangle {
        id: holderBlock
        Layout.fillWidth: true
        readonly property real wanted: holderLabel.implicitHeight + Kirigami.Units.smallSpacing * 2
        readonly property real spare: banner.room - holderBlock.y - Kirigami.Units.smallSpacing
        implicitHeight: holderBlock.spare >= banner.lineHeight + Kirigami.Units.smallSpacing * 2
            ? Math.min(holderBlock.wanted, holderBlock.spare) : 0
        Layout.preferredHeight: implicitHeight
        color: Kirigami.Theme.backgroundColor
        clip: true

        Flickable {
            id: holderScroll
            anchors.fill: parent
            anchors.margins: Kirigami.Units.smallSpacing
            clip: true
            contentWidth: width
            contentHeight: holderLabel.implicitHeight
            boundsBehavior: Flickable.StopAtBounds
            interactive: contentHeight > height + 0.5 && height > 0
            activeFocusOnTab: holderScroll.interactive
            Accessible.role: Accessible.Pane
            Accessible.name: "About the waiting connection"
            Controls.ScrollBar.vertical: Controls.ScrollBar {
                id: holderBar
                policy: holderScroll.interactive ? Controls.ScrollBar.AlwaysOn : Controls.ScrollBar.AlwaysOff
            }

            function scrollTo(y) {
                holderScroll.contentY = Math.max(0, Math.min(y, holderScroll.contentHeight - holderScroll.height));
            }
            Keys.onPressed: event => {
                if (event.key === Qt.Key_Up)
                    holderScroll.scrollTo(holderScroll.contentY - banner.lineHeight);
                else if (event.key === Qt.Key_Down)
                    holderScroll.scrollTo(holderScroll.contentY + banner.lineHeight);
                else if (event.key === Qt.Key_PageUp)
                    holderScroll.scrollTo(holderScroll.contentY - holderScroll.height);
                else if (event.key === Qt.Key_PageDown)
                    holderScroll.scrollTo(holderScroll.contentY + holderScroll.height);
                else if (event.key === Qt.Key_Home)
                    holderScroll.scrollTo(0);
                else if (event.key === Qt.Key_End)
                    holderScroll.scrollTo(holderScroll.contentHeight);
                else
                    return;
                event.accepted = true;
            }

            SelectableText {
                id: holderLabel
                // Clear of the scroll bar, whether it shows or not.
                width: holderScroll.width - holderBar.width
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                text: banner.status ? banner.status.text : ""
            }
        }

        Rectangle {
            anchors.fill: parent
            visible: holderScroll.activeFocus
            color: "transparent"
            border.width: 2
            border.color: Kirigami.Theme.focusColor
            radius: Kirigami.Units.smallSpacing
        }
    }
}
