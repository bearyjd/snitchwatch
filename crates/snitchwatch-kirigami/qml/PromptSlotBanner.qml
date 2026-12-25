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
// in an area whose height depends on the room and the font, never on who
// holds, so no answer moves. They wrap there; too long, a host loses its start
// and a program's path its middle, keeping its first folder (two under /var), cut between whole
// characters and escapes, marked "…", and another line says so. Both are drawn
// left to right. The heading shows where they leave it room. Then the answers,
// then the waiting text, which scrolls in what is left.
//
// No answer works unless those folders, the program's file name and the
// host's registrable domain with the port (all of an address) are on screen,
// inside the window, and a cut name has its line; otherwise a line stands for
// both and points to Review. When the answers move or change size,
// as when a banner above arrives, they are armed afresh. Allow and Deny also
// need to be wholly inside the window.
//
// Going with the keyboard in it, it leaves the focus on an inert item until
// any key that clicks is up and a double-click interval has passed, so that
// key reaches no page control; then the focus goes back where it came from.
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
// "Review" opens the holder's own row in full (PromptReviewSheet.qml),
// whatever the Connections list's filter or grouping shows.
// "Decide later" (Part C) shows only while the holder's bridge session takes
// it, under the same arming.
//
// The three answers are AnswerButtons: a press or key answers only the holder
// it began on. They sit with Review in a wrapping row of the banner's own, never
// in an overflow menu. The banner takes every pointer event over its own area,
// so nothing beneath gets a second click on a just-disabled answer. An answer
// that had the focus leaves it on that row, not on an answer; when the banner
// hides, the focus goes back where it came from. A send that fails leaves the
// prompt answerable.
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
    signal reviewRequested(string rowId)

    // Rows answered here or in the sheet Review opens that the model still
    // holds as waiting: none is answered twice. A row that stops waiting is
    // taken out, and is answerable if it waits again.
    property var answeredRows: ({})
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
        && banner.answersShown && banner.answeredRows[banner.rowId] !== true
        // An update can end one row's wait and begin another's: same count.
        && banner.rowChanges >= 0 && banner.model !== null && banner.model.pendingCount >= 0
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
    readonly property real windowLeft: {
        let x = 0;
        for (let it = banner; it; it = it.parent)
            x += it.x;
        return x;
    }
    function inWindow(button) {
        const x = banner.windowLeft + answerBlock.x + answers.x + button.x;
        const y = banner.windowTop + answerBlock.y + answers.y + button.y;
        return x >= -0.5 && y >= -0.5 && x + button.width <= banner.Window.width + 0.5
            && y + button.height <= banner.Window.height + 0.5;
    }
    readonly property bool answersShown: banner.inWindow(allowButton) && banner.inWindow(denyButton)
    onAnswersShownChanged: banner.rearm()
    // The height the window leaves it, and what the answers take of that. The
    // layout depends on nothing about the holder but these.
    readonly property real room: banner.Window.height - banner.windowTop
    readonly property real identityRoom: banner.room - answerBlock.implicitHeight - Kirigami.Units.smallSpacing
    readonly property real lineHeight: Math.ceil(metrics.height)
    // Lines of the program and destination: up to six, three where the waiting
    // text would otherwise have under two, never more than fit.
    readonly property int identityLines: {
        const fit = Math.max(0, Math.floor((banner.identityRoom - Kirigami.Units.smallSpacing)
                                           / banner.lineHeight));
        return Math.min(fit, Math.max(3, Math.min(6, fit - 2)));
    }
    readonly property string shortenedNote: "Full name: Review"
    readonly property string tooLongNote: "Too long: Review"
    // What the area draws, and whether an answer may rest on it. Set by
    // `relayout`, not bound: measuring writes to `ruler`.
    property var names: ({ program: [], destination: [], programWidth: 0, note: "", side: false, ok: false })
    // What `names` was laid out from: a long path takes tens of milliseconds,
    // and every model update comes here.
    property string laidOut: ""
    function relayout() {
        const id = banner.identity, lines = banner.identityLines;
        const width = identityBlock.width - Kirigami.Units.smallSpacing * 2;
        const key = JSON.stringify([id.shownProgramAtoms, id.shownDestinationAtoms, id.shownProgramHead,
                                    id.shownProgramKeep, id.shownDestinationKeep, width, lines]);
        if (key === banner.laidOut)
            return;
        banner.laidOut = key;
        banner.names = banner.layOut(width, lines);
    }
    onIdentityChanged: banner.relayout()
    onIdentityLinesChanged: banner.relayout()
    // It is drawn as laid out, inside the window.
    readonly property bool identityShown: banner.programText !== "" && banner.destinationText !== ""
        && banner.names.ok === true
        && programLabel.contentWidth <= programLabel.width + 0.5
        && destinationLabel.contentWidth <= destinationLabel.width + 0.5
        && identityBlock.height >= identityBlock.implicitHeight - 0.5
        && banner.windowTop + identityBlock.y >= 0
        && banner.windowTop + identityBlock.y + identityBlock.height <= banner.Window.height + 0.5

    visible: banner.shown

    // Where the answers are: a press aimed at one must not land on another.
    readonly property real answersTop: banner.windowTop + answerBlock.y
    onAnswersTopChanged: banner.rearm()

    // The next holder is read from its first line.
    onRowIdChanged: {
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
        // Counted from the answer, whichever prompt was shown since.
        // No longer than the interval, should the clock step back.
        const left = Math.min(Qt.styleHints.mouseDoubleClickInterval,
                              Qt.styleHints.mouseDoubleClickInterval - (Date.now() - banner.answeredAt));
        if (left > 0)
            banner.coverOldArea(left);
        // Once the banner is out of the focus chain.
        Qt.callLater(banner.handFocusOn);
    }
    Component.onCompleted: {
        banner.relayout();
        banner.rearm();
    }

    // When a prompt was last answered here: going within a double-click of
    // that covers where the banner was.
    property double answeredAt: 0
    function coverOldArea(ms) {
        const window = banner.Window.contentItem;
        if (!window)
            return;
        const at = banner.mapToItem(window, 0, 0);
        shield.x = at.x;
        shield.y = at.y;
        shield.width = banner.width;
        shield.height = banner.height;
        shieldTimer.interval = ms;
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
    function inPopup(item) {
        for (let it = item; it; it = it.parent)
            if (it === banner.Controls.Overlay.overlay)
                return true;
        return false;
    }
    Connections {
        target: banner.Window.window
        function onActiveFocusItemChanged() {
            const item = banner.Window.activeFocusItem;
            // Back on the keeper once a dialog closes; or on the answers of a
            // banner that went while the window was away.
            if (item === keeper)
                keeperTimer.restart();
            else if (!banner.shown && banner.holds(item))
                Qt.callLater(banner.handFocusOn);
            // A disabled control drops the focus on the window's own item for a
            // moment: that is not a place to go back to.
            if (item && item !== banner.Window.contentItem && item !== keeper && !banner.holds(item)) {
                // A dialog's items are gone when it closes: no way back.
                if (!banner.inPopup(item))
                    banner.cameFrom = item;
                // A release out there is not heard.
                banner.clickKeyDown = false;
            }
        }
    }
    function handFocusOn() {
        if (banner.shown || !banner.holds(banner.Window.activeFocusItem))
            return;
        keeper.forceActiveFocus(Qt.OtherFocusReason);
        keeperTimer.restart();
    }
    // Where it was, or nowhere: never a control the user didn't focus.
    function giveFocusBack() {
        const back = banner.cameFrom;
        if (keeper.activeFocus && !banner.clickKeyDown && back && back.visible && back.enabled)
            back.forceActiveFocus(Qt.OtherFocusReason);
    }
    // A key that clicks is down on the banner: its release hasn't come.
    property bool clickKeyDown: false
    function keyDown(event) {
        if (Theme.clickKeys.includes(event.key))
            banner.clickKeyDown = true;
    }
    function keyUp(event) {
        if (!event.isAutoRepeat && Theme.clickKeys.includes(event.key))
            banner.clickKeyDown = false;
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

    // After an answer in the sheet: nothing under it takes the second click of
    // a double-click.
    function coverWindow() {
        sheetShieldTimer.restart();
    }
    Item {
        parent: banner.Window.contentItem
        anchors.fill: parent
        z: 999
        visible: sheetShieldTimer.running

        MouseArea {
            anchors.fill: parent
            acceptedButtons: Qt.AllButtons
            hoverEnabled: true
            onWheel: wheel => wheel.accepted = true
        }
    }
    Timer {
        id: sheetShieldTimer
        interval: Qt.styleHints.mouseDoubleClickInterval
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

    Timer { id: shieldTimer }

    // Holds the keyboard where the banner was: a key still down, or tapped
    // again, does nothing here. Tab moves on from where the banner was.
    Item {
        id: keeper
        objectName: "bannerFocusKeeper"
        parent: banner.parent
        activeFocusOnTab: keeper.activeFocus
        Accessible.ignored: !keeper.activeFocus
        Accessible.role: Accessible.Grouping
        Accessible.name: "The prompt has closed"
        Keys.onPressed: event => {
            banner.keyDown(event);
            event.accepted = Theme.clickKeys.includes(event.key);
            if (event.key !== Qt.Key_Tab && event.key !== Qt.Key_Backtab)
                return;
            const next = answers.nextItemInFocusChain(event.key === Qt.Key_Tab);
            if (next)
                next.forceActiveFocus(event.key === Qt.Key_Tab ? Qt.TabFocusReason : Qt.BacktabFocusReason);
            event.accepted = true;
        }
        Keys.onReleased: event => {
            event.accepted = Theme.clickKeys.includes(event.key);
            if (event.accepted && !event.isAutoRepeat) {
                banner.keyUp(event);
                keeperTimer.restart();
            }
        }
    }

    Timer {
        id: keeperTimer
        interval: Qt.styleHints.mouseDoubleClickInterval
        onTriggered: banner.giveFocusBack()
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
    // focus to the row. GuardedButton keeps a held key from repeating onto a
    // later holder.
    component AnswerButton: GuardedButton {
        enabled: banner.actionable
        Keys.onPressed: event => banner.keyDown(event)
        Keys.onReleased: event => banner.keyUp(event)
        onEnabledChanged: {
            if (!enabled && focus) {
                focus = false;
                answers.focus = true;
            }
        }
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
        // Grouped, a batch into a list that stays empty (a filter or search
        // that matches nothing) says so only here. The rule buttons' repaint
        // covers a list with rows, which is not something to rely on.
        function onLiveUpdateApplied() { banner.rowChanges += 1; }
    }

    // The latch the sheet Review opens shares.
    function latch(rowId, answered) {
        const rows = Object.assign({}, banner.answeredRows);
        if (answered) {
            rows[rowId] = true;
        } else {
            delete rows[rowId];
            delete verdicts.submittedIds[rowId];
        }
        banner.answeredRows = rows;
    }
    function forgetDecided() {
        for (const id of Object.keys(banner.answeredRows))
            if (!banner.model.isPendingRow(id))
                banner.latch(id, false);
    }
    // Whether the banner shows or not.
    Connections {
        target: banner.model
        enabled: Object.keys(banner.answeredRows).length > 0
        ignoreUnknownSignals: true
        function onDataChanged() { banner.forgetDecided(); }
        function onModelReset() { banner.forgetDecided(); }
        function onRowsInserted() { banner.forgetDecided(); }
        function onPendingCountChanged() { banner.forgetDecided(); }
        function onLiveUpdateApplied() { banner.forgetDecided(); }
    }

    // Sends `how` for the holder, if it still waits.
    function send(how) {
        if (!banner.actionable) {
            return;
        }
        const id = banner.rowId, before = banner.answeredAt;
        if (!banner.model.isPendingRow(id)) {
            banner.rowChanges += 1;
            return;
        }
        // Set first: the banner can hide during the call.
        banner.latch(id, true);
        banner.answeredAt = Date.now();
        if (!how(id)) {
            banner.latch(id, false);
            banner.answeredAt = before;
        }
    }

    function answer(choice) {
        // The bridge's capability changes with no signal: send only what the
        // button says.
        if (choice === "allow" ? verdicts.allowLabel(banner.rowId) !== banner.allowText
                               : verdicts.denyText(banner.rowId) !== banner.denyText) {
            banner.rowChanges += 1;
            return;
        }
        banner.send(id => verdicts.submit(id, choice));
    }

    function putOff() {
        banner.send(id => verdicts.decideLater(id));
    }

    FontMetrics {
        id: metrics
        font.bold: true
    }

    // What measures it as the labels draw it: font metrics come out short for
    // some mixtures of scripts.
    Text {
        id: ruler
        visible: false
        textFormat: Text.PlainText
        font: metrics.font
        onFontChanged: {
            banner.laidOut = "";
            banner.relayout();
        }
    }
    // The width `text` takes, with a pixel to spare.
    function wide(text) {
        ruler.text = Theme.leftToRight(text);
        return ruler.contentWidth + 1;
    }

    // `atoms` in at most `max` lines of `width`, filled from the end so the
    // end stays together on the last line. `lead` starts the first line, with
    // "…" after it when atoms are left out. `kept` atoms are drawn; -1 if a
    // line is wider than that.
    function fill(atoms, lead, width, max) {
        const lines = [];
        let end = atoms.length;
        // Where the longest run ending at `end` that fits after `head` starts.
        const reach = head => {
            let low = 0, high = end;
            while (low < high) {
                const middle = (low + high) >> 1;
                if (banner.wide(head + atoms.slice(middle, end).join("")) <= width)
                    high = middle;
                else
                    low = middle + 1;
            }
            return high;
        };
        while (end > 0 && lines.length < max) {
            let start = reach(lead);
            if (start === 0) {
                lines.unshift(lead + atoms.slice(0, end).join(""));
                end = 0;
                break;
            }
            if (lines.length === max - 1) {
                const cut = reach(lead + "…");
                lines.unshift(lead + "…" + atoms.slice(cut, end).join(""));
                end = cut;
                break;
            }
            // All of it fits only without the lead: leave some for that line.
            start = reach("") || start;
            if (start === end)
                break;
            lines.unshift(atoms.slice(start, end).join(""));
            end = start;
        }
        const fits = lines.every(line => banner.wide(line) <= width);
        return { lines: lines, kept: fits ? atoms.length - end : -1, cut: end > 0 };
    }

    // The fewest lines, up to `max`, that show the last `keep` atoms.
    function fewest(atoms, lead, width, max, keep) {
        for (let n = 1; n <= max; ++n)
            if (banner.fill(atoms, lead, width, n).kept >= keep)
                return n;
        return max + 1;
    }

    // Both names whole; or cut with a line saying so; or a line alone, where
    // what says who they are doesn't fit or there is none to say it was cut.
    function layOut(width, max) {
        const id = banner.identity;
        const whole = id.shownProgramAtoms, destination = id.shownDestinationAtoms;
        const nothing = { program: [], destination: [], programWidth: 0, note: "", side: false, ok: false };
        if (!whole || !destination || width <= 0 || max < 1)
            return nothing;
        // A program is cut after the folders it must keep, a host from the left.
        const first = whole.slice(0, id.shownProgramHead).join("");
        const program = whole.slice(id.shownProgramHead);
        const keep = Math.min(id.shownProgramKeep, program.length);
        const stacked = (p, d, note) => ({ program: p.lines, destination: d.lines, programWidth: 0,
                                           note: note, side: false, ok: true });
        // One line between them, or null where what must show doesn't fit,
        // or a name is cut and `note` is empty.
        const beside = note => {
            const rest = width - Kirigami.Units.largeSpacing;
            let least = banner.wide(first + program.join(""));
            if (keep < program.length)
                least = Math.min(least, banner.wide(first + "…" + program.slice(-keep).join("")));
            const d = banner.fill(destination, "→ ", rest - least, 1);
            if (d.kept < id.shownDestinationKeep)
                return null;
            const p = banner.fill(program, first, rest - banner.wide(d.lines[0]), 1);
            return p.kept >= keep && (note !== "" || !(p.cut || d.cut))
                ? { program: p.lines, destination: d.lines, programWidth: banner.wide(p.lines[0]),
                    note: note, side: true, ok: true } : null;
        };
        const noteLines = banner.wide(banner.shortenedNote) <= width ? 1 : 2;
        if (max === 1) {
            // No line for the note, so only whole names.
            const one = beside("");
            if (one)
                return one;
        } else {
            let p = banner.fill(program, first, width, max);
            let d = banner.fill(destination, "→ ", width, max);
            if (!p.cut && !d.cut && p.kept >= 0 && d.kept >= 0 && p.lines.length + d.lines.length <= max)
                return stacked(p, d, "");
            const left = max - noteLines;
            const least = banner.fewest(program, first, width, left, keep);
            if (least + banner.fewest(destination, "→ ", width, left, id.shownDestinationKeep) <= left) {
                // The program has what it must; the destination grows first.
                d = banner.fill(destination, "→ ", width, left - least);
                p = banner.fill(program, first, width, left - d.lines.length);
                return stacked(p, d, banner.shortenedNote);
            }
            const one = left >= 1 ? beside(banner.shortenedNote) : null;
            if (one)
                return one;
        }
        return { program: [], destination: [], programWidth: 0, note: banner.tooLongNote,
                 side: false, ok: false };
    }

    component IdentityLabel: Controls.Label {
        id: part
        property var lines: []
        property string full: ""
        visible: part.lines.length > 0
        height: part.lines.length * banner.lineHeight
        text: part.lines.map(Theme.leftToRight).join("\n")
        textFormat: Text.PlainText
        font: metrics.font
        lineHeightMode: Text.FixedHeight
        lineHeight: banner.lineHeight
        Accessible.name: part.full
    }

    Rectangle {
        id: identityBlock
        Layout.fillWidth: true
        implicitHeight: banner.identityLines > 0
            ? banner.identityLines * banner.lineHeight + Kirigami.Units.smallSpacing : 0
        // A layout takes an implicit height of 0 to mean "keep the old one".
        Layout.preferredHeight: implicitHeight
        color: Kirigami.Theme.backgroundColor
        clip: true

        onWidthChanged: banner.relayout()
        readonly property real textWidth: identityBlock.width - Kirigami.Units.smallSpacing * 2
        // The names sit on the answers; `namesTop` is where they begin.
        readonly property int noteLines: banner.names.note === "" ? 0 : noteLabel.lineCount
        readonly property real used: banner.lineHeight * (identityBlock.noteLines
            + (banner.names.side ? 1 : banner.names.program.length + banner.names.destination.length))
        readonly property real namesTop: identityBlock.height - identityBlock.used - Kirigami.Units.smallSpacing / 2

        // Kept at its own height inside: Kirigami gives a hidden one none, and
        // whether it fits is decided from it.
        Item {
            readonly property bool shown: heading.implicitHeight <= identityBlock.namesTop
            width: parent.width
            height: heading.implicitHeight
            opacity: shown ? 1 : 0

            Kirigami.InlineMessage {
                id: heading
                width: parent.width
                visible: true
                property bool textTraceable: true
                type: Kirigami.MessageType.Warning
                text: "A connection is waiting for your answer."
            }
        }

        IdentityLabel {
            id: programLabel
            objectName: "holderProgram"
            x: Kirigami.Units.smallSpacing
            y: identityBlock.namesTop
            width: banner.names.side ? banner.names.programWidth : identityBlock.textWidth
            lines: banner.names.program
            full: banner.programText
        }
        IdentityLabel {
            id: destinationLabel
            objectName: "holderDestination"
            x: banner.names.side ? programLabel.x + programLabel.width + Kirigami.Units.largeSpacing
                                 : Kirigami.Units.smallSpacing
            y: banner.names.side ? identityBlock.namesTop : identityBlock.namesTop + programLabel.lines.length * banner.lineHeight
            width: identityBlock.width - destinationLabel.x - Kirigami.Units.smallSpacing
            lines: banner.names.destination
            full: "to " + banner.destinationText
        }
        Controls.Label {
            id: noteLabel
            objectName: "holderNote"
            visible: banner.names.note !== ""
            x: Kirigami.Units.smallSpacing
            y: identityBlock.height - identityBlock.noteLines * banner.lineHeight - Kirigami.Units.smallSpacing / 2
            width: identityBlock.textWidth
            textFormat: Text.PlainText
            text: banner.names.note
            wrapMode: Text.Wrap
            lineHeightMode: Text.FixedHeight
            lineHeight: banner.lineHeight
            // With no names drawn, this is what names them.
            Accessible.name: banner.names.ok ? banner.names.note
                : banner.names.note + ". " + banner.programText + " to " + banner.destinationText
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
            Keys.onPressed: event => banner.keyDown(event)
            Keys.onReleased: event => banner.keyUp(event)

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
                id: allowButton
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
                    // Below, and only where it fits there: moved up to fit, it
                    // would cover the names.
                    y: denyButton.height + Kirigami.Units.smallSpacing
                    visible: denyButton.hovered && banner.windowTop + answerBlock.y + answers.y
                        + denyButton.y + y + implicitHeight + Kirigami.Units.gridUnit <= banner.Window.height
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
                // Disabled, it would drop the focus on the window.
                onEnabledChanged: {
                    if (!enabled && focus) {
                        focus = false;
                        answers.focus = true;
                    }
                }
                Keys.onPressed: event => banner.keyDown(event)
                Keys.onReleased: event => banner.keyUp(event)
                // The holder at the press: released under another, nothing.
                property string began: ""
                onPressed: began = banner.rowId
                onCanceled: began = ""
                onClicked: {
                    const same = began === "" || began === banner.rowId;
                    began = "";
                    if (same)
                        banner.reviewRequested(banner.rowId);
                }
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
            Keys.onReleased: event => banner.keyUp(event)
            Keys.onPressed: event => {
                banner.keyDown(event);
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
