// Who holds opensnitchd's single prompt slot (plan
// docs/superpowers/plans/2026-10-08-prompt-slot-ux.md, part A, with the
// honesty half of issue #78). main.qml floats it over every page while the
// live bridge session reports a holder.
//
// The heading is fixed text: InlineMessage renders its text as markup (issue
// #51). The program, host, wait and count come from PromptSlotStatus.text, in
// a PlainText label.
//
// "Allow" and "Deny" answer the holder with the Connections page's inline
// semantics (InlineVerdicts.qml). As on a list row, Allow names the duration it
// sends, "Allow (Forever)" for one; plain "Allow" is once only. Deny's tooltip
// and accessible description say how long it lasts, as a row's do. If either
// changes under a press, nothing is sent. They are enabled only while the model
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
// that had the focus leaves it on that row, not on an answer.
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
    readonly property bool actionable: banner.shown && banner.armed
        && banner.answeredRowId !== banner.rowId
        && banner.model !== null && banner.model.pendingCount >= 0
        && banner.model.isPendingRow(banner.rowId)
    // Exposed for the headless probe (tests/prompt_slot_banner_qml.rs).
    property alias label: holderLabel
    // Whether the holder's bridge session takes "Decide later" (Part C).
    readonly property bool decideLaterOffered: verdicts.rowDecideLater(banner.rowId)

    visible: banner.shown

    // The next holder is read from its first line.
    onRowIdChanged: {
        holderScroll.contentY = 0;
        banner.rearm();
    }
    onShownChanged: banner.rearm()
    Component.onCompleted: banner.rearm()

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
        onExplained: text => banner.explained(text)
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
    // `rowChanges` has them read again as the model changes.
    property int rowChanges: 0
    readonly property string allowText: {
        banner.rowChanges;
        return verdicts.allowLabel(banner.rowId);
    }
    readonly property string denyText: {
        banner.rowChanges;
        return verdicts.denyText(banner.rowId);
    }
    // New words cancel a press begun under the old ones.
    onAllowTextChanged: banner.rearm()
    onDenyTextChanged: banner.rearm()

    Connections {
        target: banner.model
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
        verdicts.submit(banner.rowId, choice);
    }

    function putOff() {
        if (!banner.actionable) {
            return;
        }
        banner.answeredRowId = banner.rowId;
        verdicts.decideLater(banner.rowId);
    }

    Kirigami.InlineMessage {
        Layout.fillWidth: true
        visible: true
        property bool textTraceable: true
        type: Kirigami.MessageType.Warning
        text: "A connection is waiting for your answer."
    }

    Rectangle {
        Layout.fillWidth: true
        implicitHeight: answers.implicitHeight + Kirigami.Units.smallSpacing * 2
        color: Kirigami.Theme.backgroundColor

        Flow {
            id: answers
            anchors.fill: parent
            anchors.margins: Kirigami.Units.smallSpacing
            spacing: Kirigami.Units.smallSpacing
            // A Tab stop only while it holds the focus: Qt moves Tab on from
            // nothing else.
            activeFocusOnTab: answers.activeFocus

            AnswerButton {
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
                text: "Decide later"
                icon.name: "chronometer-pause"
                visible: banner.decideLaterOffered
                // Hidden keeps the focus; disabled, no key reaches it.
                enabled: banner.actionable && banner.decideLaterOffered
                onClicked: banner.putOff()
            }
            GuardedButton {
                text: "Review"
                icon.name: "view-list-details"
                // As above: the whole banner hides.
                enabled: banner.shown
                onClicked: banner.reviewRequested()
            }
        }
    }

    // Text too tall for the window scrolls instead of running off it.
    Rectangle {
        id: holderBlock
        Layout.fillWidth: true
        readonly property real wanted: holderLabel.implicitHeight + Kirigami.Units.smallSpacing * 2
        readonly property real twoLines: holderLabel.implicitHeight / Math.max(1, holderLabel.lineCount) * 2
            + Kirigami.Units.smallSpacing * 2
        readonly property real room: banner.Window.height - banner.y - holderBlock.y - Kirigami.Units.smallSpacing
        implicitHeight: banner.Window.height > 0 ? Math.min(holderBlock.wanted, Math.max(holderBlock.room, holderBlock.twoLines))
            : holderBlock.wanted
        color: Kirigami.Theme.backgroundColor

        Flickable {
            id: holderScroll
            anchors.fill: parent
            anchors.margins: Kirigami.Units.smallSpacing
            clip: true
            contentWidth: width
            contentHeight: holderLabel.implicitHeight
            boundsBehavior: Flickable.StopAtBounds
            interactive: contentHeight > height + 0.5
            Controls.ScrollBar.vertical: Controls.ScrollBar {
                policy: holderScroll.interactive ? Controls.ScrollBar.AlwaysOn : Controls.ScrollBar.AlwaysOff
            }

            SelectableText {
                id: holderLabel
                width: holderScroll.width
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                text: banner.status ? banner.status.text : ""
            }
        }
    }
}
