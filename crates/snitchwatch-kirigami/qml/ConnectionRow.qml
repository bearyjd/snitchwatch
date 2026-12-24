// A Connections list delegate: connection or group header. Rust model roles
// arrive as required properties; clicks and verdicts go to the owning page.
import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Item {
    id: row

    // The owning ConnectionsPage (set by its delegate declaration).
    property var page
    readonly property var verdictHelper: row.page.inlineVerdicts
    width: ListView.view ? ListView.view.width : implicitWidth
    implicitHeight: Math.max(Theme.hitMin, answers.fitted(content.implicitHeight) + verdictCounts.height + Kirigami.Units.smallSpacing * 2)

    required property int index
    required property string rowId
    required property string sourceSession
    required property string process
    required property string host
    required property int port
    required property string protocol
    required property string verdict
    required property bool pending

    // depth controls indentation; groupLevel: program=0, domain=1, host=2,
    // connection=3. Flat connections have depth 0 and isGroupHeader=false.
    required property int depth
    required property int groupLevel
    required property string groupProcessKey
    required property bool isGroupHeader
    required property bool expanded
    required property string groupKey
    required property string groupParentKey
    required property string groupLabel
    required property int groupTotal
    required property int groupPending
    required property string groupProgram // these three: domain and host headers
    required property string groupProgramTail
    required property string groupProgramPath
    required property int groupAllowed
    required property int groupDenied
    required property int groupBlocklisted
    required property string groupLastHour
    required property string groupToday
    // Rule button roles (headers only; "none" and "" elsewhere).
    required property string levelRuleState
    required property string levelRuleName
    required property string levelRuleReason

    // Rule-match diagnostics roles. Header rows report empty strings
    // for both (see `ConnectionsModel::grouped_entry_data`) since
    // they aren't a single decided connection.
    required property string matchedRule
    required property string matchedRuleDisplay
    // Allowed once because prompting was paused (issue #78); false on headers.
    required property bool answeredWhilePaused
    // Prompt-slot plan Part C: a put-off or default-decided row's
    // label (empty otherwise), when the bridge answers a pending one
    // (-1: never), and whether "Make a rule…" is offered (put off,
    // or decided by the firewall's default action).
    required property string outcomeText
    required property real answerDeadlineMs
    required property bool makeRuleOffered
    // Icon from the process's .desktop file (empty on headers); answered
    // silently once-only, so it needs a rule (`silent_mode.rs`).
    required property string appIcon
    required property bool needsRule
    // Issue #55: daemon events this row stands for, and the last one's time.
    required property int repeatCount
    required property int retriedCount // 0d part 2: notices held back, newest pending row only
    required property real lastSeenMs
    required property string programPathFull
    required property string programLabel
    required property bool programLabelUnverified
    required property string programPathTail
    // Issue #18 double-submit guard: the buttons stay until `pending` flips,
    // so a second click would send a second SetVerdict. Reset when the
    // delegate shows another row (reuseItems: `rowId` changes) or the row's
    // pending state changes.
    property bool submitted: false
    // A button keeps `focus` while disabled or hidden and takes it back when
    // shown again: never on another row, or once this one is answered.
    function dropFocus(every) {
        for (const button of [batchAllowButton, batchDenyButton, rowAllowButton, rowDenyButton, decideLaterButton])
            button.focus = false;
        if (every) headerRuleButton.button.focus = actionsButton.focus = false;
    }
    onRowIdChanged: { row.dropFocus(true); row.submitted = false; }
    onPendingChanged: { row.dropFocus(false); row.submitted = false; }
    onGroupPendingChanged: row.submitted = false
    // Delegates outlive live updates: read again what ids and counts can't show.
    readonly property int liveRevision: row.ListView.view ? row.ListView.view.liveRevision : 0
    onLiveRevisionChanged: if (row.isGroupHeader) row.submitted = false
    onGroupKeyChanged: row.submitted = false
    onGroupLevelChanged: row.submitted = false
    onGroupParentKeyChanged: row.submitted = false
    onGroupProcessKeyChanged: row.submitted = false
    onSourceSessionChanged: row.submitted = false

    // What this row's Deny, or this header's "Deny all", does: the
    // buttons' tooltip and accessible description. Empty where the
    // button is hidden, so other delegates never look it up.
    readonly property string denyText: !row.isGroupHeader && row.pending
        ? (row.liveRevision, verdictHelper.denyText(row.rowId)) : ""
    readonly property string denyAllText: row.isGroupHeader
        && row.groupPending > 0 ? (row.liveRevision, verdictHelper.denyAllText(row.ruleProgram)) : ""
    // The program a header's rule is about (only a host row carries it as
    // `groupProcessKey`) and the key below it ("" for a program).
    readonly property string ruleProgram: row.groupLevel === 0 ? row.groupKey
        : row.groupLevel === 1 ? row.groupParentKey : row.groupProcessKey
    readonly property string ruleKey: row.groupLevel === 0 ? "" : row.groupKey
    Connections {
        target: row.ListView
        // A press held while the row leaves must never answer it, or the
        // row this delegate shows next: disabling cancels the press.
        function onPooled() {
            row.dropFocus(true);
            row.submitted = false;
            row.enabled = false;
        }
        function onReused() {
            row.enabled = true;
        }
    }
    // Exposed for the headless probes (and the "N pending" / verdict-count
    // texts of "Copy row text", see ConnectionActions.rowText).
    property alias verdictCountsItem: verdictCounts
    property alias ruleButton: headerRuleButton
    property alias denyButton: rowDenyButton
    property alias denyAllButton: batchDenyButton
    readonly property var actions: row.page.connectionActions
    // Q01: where Tab from the list goes while this row is selected.
    readonly property Item firstTabStop: row.isGroupHeader ? (row.groupPending > 0 ? batchAllowButton : null)
        : row.pending ? rowAllowButton : null

    // Share one submission latch across every verdict button. Plain onClicked
    // receives nested button clicks; adding TapHandler dispatches twice, as
    // measured by QtTest across Basic/Fusion/Material/Universal styles.
    readonly property bool decideLaterOffered: !row.isGroupHeader && row.pending
        && verdictHelper.rowDecideLater(row.rowId)

    // What `choice` here would send as drawn now, without flushing.
    function drawnAnswer(choice, batch) {
        return batch ? verdictHelper.drawnGroup(row.ruleProgram, row.groupLevel, row.ruleKey,
                row.groupParentKey, choice, row.sourceSession)
            : verdictHelper.drawnRow(row.rowId, choice);
    }
    function decideOnce(choice, batch, button) {
        if (row.submitted) return;
        // What was drawn: at the press, or now for a click without one.
        const drawn = button && button.drawn ? button.drawn : row.drawnAnswer(choice, batch);
        if (button) button.drawn = "";
        const id = row.rowId;
        // A connection's buffered updates land before it is compared. A header
        // compares here as drawn, and again after its own flush.
        if (!batch) page.model.pendingRowIdsForProcess("");
        if (!verdictHelper.stillDrawn(drawn, batch ? row.drawnAnswer(choice, true)
                : verdictHelper.drawnRow(id, choice))) return;
        // Latched only once sent: sending may flush, which unlatches.
        const sent = batch ? page.submitGroupVerdict(row.ruleProgram, row.groupLevel, row.ruleKey,
                row.groupParentKey, choice, row.sourceSession, true)
            // Part C "Decide later": not a verdict QML builds.
            : choice === "later" ? verdictHelper.decideLater(id)
            : page.submitInlineVerdict(id, choice, true);
        // The flush may also have pooled this delegate, or given it another row.
        if (sent && row.enabled && row.rowId === id) row.submitted = true;
    }

    // Deliberately behind the rest: row clicks work in the space left,
    // while nested Buttons receive their own pointer events.
    MouseArea {
        anchors.fill: parent
        z: 0
        acceptedButtons: Qt.LeftButton | Qt.RightButton
        onClicked: mouse => {
            if (mouse.button === Qt.RightButton) {
                row.actions.open(row, mouse.x, mouse.y);
                return;
            }
            if (row.isGroupHeader) {
                if (row.groupLevel === 0) {
                    page.model.toggleProcessGroup(row.groupKey);
                } else if (row.groupLevel === 2) {
                    page.model.toggleHostGroup(row.groupProcessKey, row.groupParentKey, row.groupKey);
                } else {
                    page.model.toggleDomainGroup(row.groupParentKey, row.groupKey);
                }
                return;
            }
            row.ListView.view.currentIndex = row.index;
            page.openInspector(row);
        }
    }

    GroupVerdictCounts { id: verdictCounts; src: row }
    RowLayout {
        id: content
        anchors.fill: parent
        anchors.margins: Kirigami.Units.smallSpacing
        anchors.bottomMargin: Kirigami.Units.smallSpacing + verdictCounts.height + answers.claimBelow
        anchors.rightMargin: Kirigami.Units.largeSpacing + answers.claimRight
        z: 1
        spacing: Kirigami.Units.largeSpacing

        Item {
            Layout.preferredWidth: row.depth * (answers.tight ? Kirigami.Units.smallSpacing : Kirigami.Units.gridUnit)
        }

        Kirigami.Icon {
            visible: row.isGroupHeader
            source: row.expanded ? "arrow-down" : "arrow-right"
            Layout.preferredWidth: Kirigami.Units.iconSizes.small
            Layout.preferredHeight: Kirigami.Units.iconSizes.small
            Layout.alignment: Qt.AlignVCenter
        }

        Controls.Label {
            visible: !row.isGroupHeader
            textFormat: Text.PlainText
            text: page.verdictGlyph(row.verdict, row.pending)
            color: row.needsRule ? Theme.needsRule : Theme.verdictColor(row.verdict)
            Layout.alignment: Qt.AlignVCenter
        }

        Kirigami.Icon {
            visible: !row.isGroupHeader && !answers.tight
            source: row.appIcon
            fallback: "application-x-executable"
            Layout.preferredWidth: Theme.iconRow
            Layout.preferredHeight: Theme.iconRow
            Layout.alignment: Qt.AlignVCenter
        }

        ColumnLayout {
            visible: !row.isGroupHeader
            Layout.fillWidth: true
            spacing: 0
            ProgramLabel {
                id: programName; Layout.fillWidth: true
                src: row
                bold: row.pending
                showTail: row.programPathTail !== ""
                wraps: true
            }
            Controls.Label {
                textFormat: Text.PlainText
                objectName: "hostLabel"
                text: row.actions.hostLine(row)
                opacity: 0.7
                font: Kirigami.Theme.smallFont
                elide: Text.ElideMiddle; wrapMode: row.pending ? Text.WrapAnywhere : Text.NoWrap
                Layout.fillWidth: true
            }
            Controls.Label { objectName: "heldBackLabel"; visible: row.pending && row.retriedCount > 0; textFormat: Text.PlainText; opacity: 0.7; font: Kirigami.Theme.smallFont
                text: row.actions.heldBackText(row) }
        }

        Controls.Label {
            id: verdictShown; objectName: "verdictLabel"
            visible: !row.isGroupHeader
            textFormat: Text.PlainText
            text: row.actions.verdictText(row)
            color: row.needsRule ? Theme.needsRule : Theme.verdictColor(row.verdict)
            Layout.alignment: Qt.AlignVCenter
        }

        HeaderTitle {
            id: title
            visible: row.isGroupHeader
            Layout.fillWidth: true
            src: row
            packed: answers.stacked
        }
    }

    RowAnswers {
        id: answers
        owner: row
        // A header's title stays whole beside its buttons, else they go under it.
        // A pending row's name, marker and path tail likewise, beside its verdict.
        room: row.isGroupHeader ? title.oneLine + Kirigami.Units.gridUnit * 3 : Math.max(answers.textRoom,
            row.pending ? programName.implicitWidth + verdictShown.implicitWidth + Kirigami.Units.gridUnit * 6 : 0)
        // Batch pending decisions at every tree level. The subtree includes
        // collapsed and filtered descendants, always within this program.
        FitGrid {
            visible: row.isGroupHeader && row.groupPending > 0
            available: answers.available

            VerdictButton {
                id: batchAllowButton
                answers: row
                choice: "allow"
                batch: true
                Accessible.name: row.actions.answerName(row, text)
                Keys.onBacktabPressed: row.ListView.view.focusCurrent()
                enabled: !row.submitted
                text: "Allow all (" + row.groupPending + ")"
                icon.name: "dialog-ok-apply"
                onClicked: row.decideOnce("allow", true, batchAllowButton)
            }
            VerdictButton {
                id: batchDenyButton
                answers: row
                choice: "deny"
                batch: true
                Accessible.name: row.actions.answerName(row, text)
                enabled: !row.submitted
                text: "Deny all (" + row.groupPending + ")"
                icon.name: "edit-delete-remove"
                explanation: row.denyAllText
                onClicked: row.decideOnce("deny", true, batchDenyButton)
            }
        }

        // Issue #18: inline Allow/Deny on pending leaf rows, so a
        // decision no longer requires opening the inspector sheet.
        // Allow submits the Settings duration; Deny remembers until the
        // firewall restarts where it can (see InlineVerdicts.qml). Disabled
        // after one click (see `row.submitted`'s doc comment) until the round
        // trip flips `pending` and resets the guard.
        FitGrid {
            visible: !row.isGroupHeader && row.pending
            available: answers.available

            VerdictButton {
                id: rowAllowButton
                answers: row
                choice: "allow"
                Keys.onBacktabPressed: row.ListView.view.focusCurrent()
                enabled: !row.submitted
                text: !row.isGroupHeader && row.pending ? (row.liveRevision, verdictHelper.allowLabel(row.rowId)) : "Allow"
                Accessible.name: row.actions.answerName(row, text)
                icon.name: "dialog-ok-apply"
                onClicked: row.decideOnce("allow", false, rowAllowButton)
            }
            VerdictButton {
                id: rowDenyButton
                answers: row
                choice: "deny"
                enabled: !row.submitted
                text: "Deny"
                Accessible.name: row.actions.answerName(row, text)
                icon.name: "edit-delete-remove"
                explanation: row.denyText
                onClicked: row.decideOnce("deny", false, rowDenyButton)
            }
            DecideLaterButton {
                id: decideLaterButton
                objectName: "decideLaterButton"
                Accessible.name: row.actions.answerName(row, text, true)
                property string drawn: ""
                focusPolicy: Qt.TabFocus; visible: row.decideLaterOffered; enabled: !row.submitted
                onPressed: drawn = row.drawnAnswer("later", false)
                onCanceled: drawn = ""
                onEnabledChanged: if (!enabled) focus = false
                onClicked: row.decideOnce("later", false, decideLaterButton)
            }
        }

        // Last on the row, at a fixed width, so the rule-state column lines
        // up; the badge and Allow all / Deny all sit to its left. Its picks
        // carry the node as copied when its menu opened (this delegate is
        // reused for other rows). The page owns the popup through live updates.
        RuleButton {
            id: headerRuleButton
            objectName: "headerRuleButton"
            visible: row.isGroupHeader
            ruleState: row.levelRuleState
            ruleName: row.levelRuleName
            ruleReason: row.levelRuleReason
            level: row.groupLevel
            program: row.ruleProgram
            nodeKey: row.ruleKey
            nodeLabel: row.groupLabel
            menuActions: row.actions
            menuRow: row
            Layout.preferredWidth: implicitWidth
            Layout.alignment: Qt.AlignVCenter
            onCreateRequested: (level, program, key, label, choice) => row.page.levelRules.create(
                level, program, key, label, choice)
            onRemoveRequested: (level, program, key, label) => row.page.levelRules.remove(
                level, program, key, label)
        }
        GuardedToolButton {
            id: actionsButton
            objectName: row.isGroupHeader ? "groupActionsButton" : "connectionActionsButton"
            text: "Actions"
            icon.name: "application-menu"
            onClicked: {
                const point = mapToItem(row, 0, height);
                row.actions.open(row, point.x, point.y);
            }
            Accessible.name: row.isGroupHeader ? "Actions for this group" : "Actions for this connection"
        }
    }
}
