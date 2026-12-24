// One menu for right-click and the visible group Actions button. Copy the
// target before opening: ListView delegates can be recycled while it is open.
import QtQuick
import QtQuick.Controls as Controls
import com.snitchwatch.shell

Item {
    id: actions
    property var page
    property var target: null
    property alias menu: menu
    property alias researchDialog: researchDialog
    property alias researchModel: researchModel
    property bool rulesOnly: false
    property bool submitted: false
    readonly property bool connected: actions.page.bridgeFeed !== null
        && actions.page.bridgeFeed.ok !== false
    readonly property string scope: !target ? "group"
        : target.level === 0 ? "app" : target.level === 1 ? "domain" : "host"

    ClipboardCopy { id: clipboard }
    RuleScopePreview { id: scopePreview }
    IpResearchModel { id: researchModel }
    IpResearchDialog {
        id: researchDialog
        model: researchModel
        connectionPage: actions.page
    }
    Component.onCompleted: researchModel.attachConnections(actions.page.model)

    function snapshot(row) {
        let details = ({});
        try { details = JSON.parse(actions.page.model.rowDetailsJson(row.rowId)); } catch (e) {}
        const duration = actions.page.levelRules.model.levelRuleDuration();
        const allowPayload = row.isGroupHeader ? null : actions.page.inlineVerdicts.payloadFor(row.rowId, "allow");
        const denyPayload = row.isGroupHeader ? null : actions.page.inlineVerdicts.payloadFor(row.rowId, "deny");
        // The destination to pivot on, copied now like everything else: a
        // domain / host group header carries its own key; a plain row its
        // host key; an app header (level 0) has none.
        const dest = row.isGroupHeader
            ? (row.groupLevel === 1 ? { kind: "domain", key: row.groupKey }
               : row.groupLevel === 2 ? { kind: "host", key: row.groupKey } : { kind: "", key: "" })
            : { kind: details.hostKey ? "host" : "", key: details.hostKey || "" };
        let research = { eligible: false, reason: "Choose a connection to research: program, domain, and host headers do not identify one connection." };
        if (!row.isGroupHeader) {
            try { research = JSON.parse(researchModel.researchTargetFor(row.rowId)); } catch (e) {}
        }
        // What a header's pending items would answer, as the menu opens.
        const group = choice => row.isGroupHeader ? actions.page.inlineVerdicts.drawnGroup(row.ruleProgram,
            row.groupLevel, row.ruleKey, row.groupParentKey, choice, row.sourceSession) : "";
        return { details: details, research: research, destKind: dest.kind, destKey: dest.key, durationToken: duration, decisionDefault: Durations.defaultToken,
            allowPayload: allowPayload, denyPayload: denyPayload, allowDrawn: group("allow"), denyDrawn: group("deny"),
            scopeText: row.isGroupHeader ? scopePreview.describe(actions.page.levelRules.model, row.groupLevel, row.ruleProgram, row.ruleKey, duration)
                : actions.page.inlineVerdicts.scopeFor(allowPayload),
            rowId: row.rowId, pending: row.pending, header: row.isGroupHeader,
            level: row.groupLevel, program: row.ruleProgram, key: row.ruleKey, domain: row.groupParentKey,
            label: row.isGroupHeader ? row.groupLabel : row.process + " → " + row.host, count: row.groupPending, session: row.sourceSession,
            rowText: actions.rowText(row),
            ruleState: row.levelRuleState, ruleName: row.levelRuleName, ruleReason: row.levelRuleReason };
    }

    // A ConnectionRow's texts: its Labels show these and "Copy row text"
    // copies them all (selectable-text batch 8). Here, not on the row: a
    // reused delegate of the virtualised list pays nothing until a menu opens.
    function hostLine(row) {
        return (row.repeatCount > 1 ? "×" + row.repeatCount + " · last seen " + Qt.formatTime(
            new Date(row.lastSeenMs), "hh:mm:ss") + " · " : "") + row.host + ":" + row.port + "  " + row.protocol;
    }
    function heldBackText(row) {
        return "notice held back " + row.retriedCount + (row.retriedCount === 1 ? " time" : " times") + " in the last hour";
    }
    function verdictText(row) {
        return row.pending ? "pending"
            : row.outcomeText !== "" ? row.outcomeText
            : row.answeredWhilePaused ? "Allowed once (prompting was paused)"
            : row.needsRule ? row.verdict + " once, needs a rule"
            : row.verdict;
    }
    function totalText(row) {
        return row.groupTotal + " connection" + (row.groupTotal === 1 ? "" : "s");
    }
    // The program a domain or host header answers for, as its title says it.
    function groupProgramText(row) {
        return row.groupProgram + (row.groupProgramTail === "" ? "" : " " + row.groupProgramTail);
    }
    // An answer button's name: what it says, for which program file, and where,
    // unless the answer covers every destination.
    function answerName(row, text, anywhere) {
        const sub = row.isGroupHeader && row.groupLevel > 0;
        const program = sub ? row.groupProgram : row.programLabel + (row.programLabelUnverified ? " ?" : "");
        const path = sub ? row.groupProgramPath : row.programPathFull;
        return text + " for " + program + (path === "" ? "" : " (" + path + ")")
            + (sub ? " to " + row.programLabel : row.isGroupHeader || anywhere ? "" : " to " + row.host);
    }
    // Every text the row shows, in order and full length (the host line is
    // elided on screen), and the program's whole path.
    function rowText(row) {
        const label = row.programLabel + (row.programLabelUnverified ? " ?" : "");
        // The fuller path first, then the tail exactly as shown (the full path
        // is capped, so it can lack the tail's trailing components).
        const path = [row.programPathFull].concat(
            row.programPathTail === row.programPathFull ? [] : [row.programPathTail]);
        const lines = row.isGroupHeader
            ? [label].concat(path,
                row.groupLevel > 0 && row.groupPending > 0 ? [actions.groupProgramText(row), row.groupProgramPath] : [],
                [actions.totalText(row)],
                row.groupPending > 0 ? [row.groupPending + " pending"] : [], [row.verdictCountsItem.summary])
            : [actions.page.verdictGlyph(row.verdict, row.pending) + " " + label].concat(path,
                [actions.hostLine(row)], row.pending && row.retriedCount > 0 ? [actions.heldBackText(row)] : [],
                [actions.verdictText(row)]);
        return lines.filter(line => line !== "").join("\n");
    }

    function show(target, anchor, x, y, rulesOnly) {
        menu.close();
        actions.target = target;
        actions.rulesOnly = rulesOnly;
        actions.submitted = false;
        // Anchor to the page, never the delegate: model resets destroy rows.
        const point = anchor.mapToItem(actions.page, x, y);
        menu.popup(actions.page, point.x, point.y);
    }

    function open(row, x, y) {
        actions.show(actions.snapshot(row), row, x, y, false);
    }

    function openRule(row, anchor) {
        actions.show(actions.snapshot(row), anchor, 0, anchor.height, true);
    }

    function close() {
        menu.close();
        actions.target = null;
    }

    function research() {
        if (!actions.valid() || actions.rulesOnly || actions.target.header
                || !actions.target.research || !actions.target.research.eligible) return;
        researchDialog.showTarget(actions.target);
    }

    function valid() {
        const n = actions.target;
        return !!n && actions.connected && actions.page.model
            && n.session === actions.page.model.currentSourceSession()
            && (n.header || actions.page.model.rowDetailsJson(n.rowId) !== "{}");
    }

    function recheck() {
        const n = actions.target;
        if (n && (!actions.valid() || (!n.header && n.pending
                && !actions.page.model.isPendingRow(n.rowId)))) actions.close();
    }

    function pendingGroupScope() {
        const n = actions.target;
        if (!n || !n.header) return "";
        const destination = n.level === 0 ? "all destination groups"
            : n.level === 1 ? "domain group " + n.key
            : "host group " + n.key + (n.domain ? " under domain " + n.domain : "");
        return "Pending requests for app group " + n.program + "; " + destination + ". ";
    }

    function pendingLabel(choice) {
        const n = actions.target;
        if (!n) return "";
        const verb = choice === "deny" ? "Deny" : "Allow";
        if (n.header) {
            const duration = choice === "deny" ? "until_restart" : n.decisionDefault;
            return verb + " each request in this " + actions.scope + " group: its recorded host/IP; "
                + Durations.labelFor(duration) + " when its executable and service support app-bound rules; otherwise Once.";
        }
        const payload = choice === "deny" ? n.denyPayload : n.allowPayload;
        return verb + " this connection (" + Durations.labelFor(payload.duration) + ")"
            + (payload.duration === "this_time" ? "; this request only, no remembered rule" : "");
    }

    // Whether `choice` would still answer what the menu opened on.
    function decisionUnchanged(n, choice) {
        if (n.header) return (choice === "deny" || n.decisionDefault === Durations.defaultToken)
            && (choice === "deny" ? n.denyDrawn : n.allowDrawn) === actions.page.inlineVerdicts.drawnGroup(
                n.program, n.level, n.key, n.domain, choice, n.session);
        const captured = choice === "deny" ? n.denyPayload : n.allowPayload;
        return JSON.stringify(captured) === JSON.stringify(actions.page.inlineVerdicts.payloadFor(n.rowId, choice));
    }

    function decide(choice) {
        const n = actions.target;
        if (!actions.valid() || actions.submitted || actions.rulesOnly) return;
        // Flush grouped updates only on dispatch, never from model callbacks.
        actions.page.model.pendingRowIdsForProcess("");
        if (!n.header && (!actions.valid() || !actions.page.model.isPendingRow(n.rowId))) return;
        if (!actions.decisionUnchanged(n, choice)) {
            actions.close();
            actions.page.showPassiveNotice("The decision details changed. Open the menu again to review them.");
            return;
        }
        actions.submitted = true;
        if (n.header) {
            actions.page.inlineVerdicts.submitGroupBatch(n.program, n.level, n.key,
                n.domain, choice, n.session, true);
        } else {
            actions.page.inlineVerdicts.submit(n.rowId, choice, true);
        }
    }

    function create(choice) {
        const n = actions.target;
        if (actions.valid() && n.session !== "") actions.page.levelRules.create(n.level, n.program, n.key, n.label, choice, n.session, n.durationToken);
    }

    Connections {
        target: actions.page.model
        function onModelReset() { actions.recheck(); }
        function onDataChanged() { actions.recheck(); }
        function onRowsRemoved() { actions.recheck(); }
    }
    Connections {
        target: actions.page
        function onBridgeFeedChanged() { actions.close(); researchDialog.close(); }
        function onModelChanged() {
            actions.close();
            researchDialog.close();
            researchModel.attachConnections(actions.page.model);
        }
    }
    onConnectedChanged: if (!connected) actions.close()

    Controls.Menu {
        id: menu
        popupType: Controls.Popup.Item
        Controls.MenuItem {
            enabled: false
            text: actions.target ? actions.target.label || actions.target.rowId : ""
            contentItem: Controls.Label { text: parent.text; textFormat: Text.PlainText; elide: Text.ElideMiddle }
        }
        Controls.MenuItem {
            enabled: false
            objectName: "connectionScopePreview"
            text: !actions.target ? "" : !actions.target.header ? actions.target.scopeText
                : (actions.target.ruleState === "none" ? "New rule: " + actions.target.scopeText
                   : actions.target.ruleName ? "Existing rule: " + actions.target.ruleName + ". Removal deletes this captured rule."
                   : "Captured " + actions.scope + " group.")
                  + " " + actions.pendingGroupScope() + "Pending actions answer the requests shown when this menu opened. Each request uses its own recorded host/IP, any port and any protocol; remembered rules bind to that request's executable."
            contentItem: Controls.Label { text: parent.text; textFormat: Text.PlainText; wrapMode: Text.WrapAnywhere }
        }
        Repeater {
            model: [
                { name: "copyExecutable", label: "Copy executable path", key: "processPath" },
                { name: "copyHost", label: "Copy host", key: "dstHost" },
                { name: "copyIp", label: "Copy destination IP", key: "dstIp" },
                { name: "copyPort", label: "Copy port", key: "dstPort" }
            ]
            Controls.MenuItem {
                required property var modelData
                readonly property var value: actions.target && actions.target.details ? actions.target.details[modelData.key] : undefined
                objectName: modelData.name
                text: modelData.label
                visible: !actions.rulesOnly && !!actions.target && !actions.target.header
                height: visible ? implicitHeight : 0
                enabled: visible && actions.valid() && value !== undefined && value !== null && String(value) !== "" && (modelData.key !== "dstPort" || String(value) !== "0")
                onTriggered: if (actions.valid()) clipboard.copy(String(value))
            }
        }
        GuardedMenuItem {
            objectName: "researchConnection"
            text: "Research…"
            Accessible.name: "Research this connection's IP"
            visible: !actions.rulesOnly && !!actions.target && !actions.target.header
                && !!actions.target.research && actions.target.research.eligible
            height: visible ? implicitHeight : 0
            enabled: visible && actions.valid()
            onTriggered: actions.research()
        }
        Controls.MenuItem {
            objectName: "researchUnavailable"
            visible: !actions.rulesOnly && !!actions.target
                && (!actions.target.research || !actions.target.research.eligible)
            height: visible ? implicitHeight : 0
            enabled: false
            text: actions.target && actions.target.research ? actions.target.research.reason : "Research unavailable"
            Accessible.name: text
            contentItem: Controls.Label { text: parent.text; textFormat: Text.PlainText; wrapMode: Text.WrapAnywhere }
        }
        // Every text of the row, captured when the menu opened (batch 8).
        GuardedMenuItem {
            objectName: "copyRowText"
            text: "Copy row text"
            icon.name: "edit-copy"
            visible: !actions.rulesOnly && !!actions.target
            height: visible ? implicitHeight : 0
            enabled: visible && actions.valid() && actions.target.rowText !== ""
            onTriggered: if (actions.valid()) clipboard.copy(actions.target.rowText)
        }
        GuardedMenuItem {
            objectName: "allowPendingAction"
            visible: !actions.rulesOnly && !!actions.target && (actions.target.header ? actions.target.count > 0 : actions.target.pending)
            height: visible ? implicitHeight : 0
            enabled: visible && actions.connected && !actions.submitted
            text: actions.pendingLabel("allow")
            contentItem: Controls.Label { objectName: "allowPendingPreview"; text: parent.text; textFormat: Text.PlainText; wrapMode: Text.WrapAnywhere }
            onTriggered: actions.decide("allow")
        }
        GuardedMenuItem {
            objectName: "denyPendingAction"
            visible: !actions.rulesOnly && !!actions.target && (actions.target.header ? actions.target.count > 0 : actions.target.pending)
            height: visible ? implicitHeight : 0
            enabled: visible && actions.connected && !actions.submitted
            text: actions.pendingLabel("deny")
            contentItem: Controls.Label { objectName: "denyPendingPreview"; text: parent.text; textFormat: Text.PlainText; wrapMode: Text.WrapAnywhere }
            onTriggered: actions.decide("deny")
        }
        Controls.MenuSeparator {
            visible: !actions.rulesOnly && !!actions.target && actions.target.header && actions.target.count > 0
            height: visible ? implicitHeight : 0
        }
        GuardedMenuItem {
            objectName: "allowGroupRuleAction"
            visible: !!actions.target && actions.target.header && actions.target.ruleState === "none"
            height: visible ? implicitHeight : 0
            enabled: visible && actions.connected
            text: actions.scope === "app" ? "Allow this app to all hosts…"
                : "Allow this " + actions.scope + " for this app"
            onTriggered: actions.create("allow")
        }
        GuardedMenuItem {
            objectName: "denyGroupRuleAction"
            visible: !!actions.target && actions.target.header && actions.target.ruleState === "none"
            height: visible ? implicitHeight : 0
            enabled: visible && actions.connected
            text: actions.scope === "app" ? "Deny this app to all hosts…"
                : "Deny this " + actions.scope + " for this app"
            onTriggered: actions.create("deny")
        }
        GuardedMenuItem {
            objectName: "removeGroupRuleAction"
            visible: !!actions.target && actions.target.header
                && (actions.target.ruleState === "allow" || actions.target.ruleState === "deny")
            height: visible ? implicitHeight : 0
            enabled: visible && actions.connected
            text: "Remove rule for this " + actions.scope
            onTriggered: {
                const n = actions.target;
                if (actions.valid() && n.session !== "") actions.page.levelRules.remove(n.level, n.program, n.key, n.label, n.session, n.ruleName, n.ruleState);
            }
        }
        Controls.MenuItem {
            visible: !!actions.target && actions.target.header
                && ["partial", "pending", "unavailable"].indexOf(actions.target.ruleState) >= 0
            height: visible ? implicitHeight : 0
            enabled: false
            text: !actions.target ? "" : actions.target.ruleState === "partial"
                ? "Mixed rules — manage on the Rules page"
                : actions.target.ruleState === "pending" ? "Waiting for the firewall"
                : actions.target.ruleReason || "A rule cannot be added for this group"
        }
        Controls.MenuItem {
            visible: !actions.connected
            height: visible ? implicitHeight : 0
            enabled: false
            text: "Background service disconnected"
        }
        // Reverse pivot: the apps that connected to this destination. Acts on
        // the key captured when the menu opened, never on a delegate.
        Controls.MenuItem {
            objectName: "pivotDestinationAction"
            visible: !actions.rulesOnly && !!actions.target && actions.target.destKind !== ""
            height: visible ? implicitHeight : 0
            enabled: visible && actions.valid()
            text: !actions.target ? "" : "Show apps that connected to " + actions.target.destKey
            contentItem: Controls.Label { text: parent.text; textFormat: Text.PlainText; elide: Text.ElideMiddle }
            onTriggered: {
                const n = actions.target;
                if (actions.valid() && n.destKind !== "") actions.page.model.setDestinationPivot(n.destKind, n.destKey);
            }
        }
        Controls.MenuItem {
            objectName: "groupConnectionsAction"
            visible: !actions.rulesOnly
            height: visible ? implicitHeight : 0
            enabled: visible
            text: actions.target && actions.target.header ? "Expand / collapse group" : "Group connections by app"
            onTriggered: {
                const n = actions.target;
                if (!actions.valid()) return;
                if (!n.header) actions.page.model.setGroupedMode(true);
                else if (n.level === 0) actions.page.model.toggleProcessGroup(n.program);
                else if (n.level === 1) actions.page.model.toggleDomainGroup(n.program, n.key);
                else actions.page.model.toggleHostGroup(n.program, n.domain, n.key);
            }
        }
    }
}
