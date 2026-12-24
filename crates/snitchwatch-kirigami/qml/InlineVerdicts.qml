// What the Connections page's inline buttons (a row's Allow/Deny, a process
// header's "Allow all"/"Deny all") send and say. Plan:
// docs/superpowers/plans/2026-10-08-inline-deny-until-restart.md.
//
// Scope is the sheet's default, "This host only". The duration is per row,
// from `ConnectionsModel.inlineDurationFor` (Rust `inline_deny.rs`):
//   * Allow sends the Settings duration (`Durations.defaultToken`, "Forever"
//     unless changed): the daemon stores only "always" rules, so a once-only
//     Allow would ask again next time. Where a Deny couldn't be remembered
//     either (no program file, or a bridge without app-bound rules) it can
//     only send "This time", and says why.
//   * Deny deliberately doesn't. The daemon never stores a once-only rule, so
//     it would drop only the packet that asked, and the SYN the kernel resends
//     a second later would get through or be asked about again. It sends
//     "until_restart" (daemon "until restart"), a rule the bridge binds to the
//     program and this host, when the row's program file is known and its
//     bridge session advertised app-bound rules. Otherwise it can only send
//     "This time", and says why.
//
// `BridgeFeed.submitVerdict` builds and dispatches the typed verdict, so
// `pending_decision`'s Rust mapping stays the single source of the wire shape.
// Every text here is fixed, never built from connection data.
import QtQuick
import com.snitchwatch.shell

QtObject {
    id: verdicts

    property var model: null
    // Null in isolated component tests; nothing is sent then.
    property var bridgeFeed: null

    // UI decisions survive delegate recycling. Keep each accepted pending id
    // latched until the model says it was answered or removed.
    property var submittedIds: ({})
    property Connections submissionWatch: Connections {
        target: verdicts.model
        function onModelReset() { verdicts.pruneSubmitted(); }
        function onDataChanged() { verdicts.pruneSubmitted(); }
        function onRowsRemoved() { verdicts.pruneSubmitted(); }
    }
    function pruneSubmitted() {
        const keep = {};
        for (const id of Object.keys(verdicts.submittedIds)) {
            if (verdicts.model && verdicts.model.isPendingRow(id)) keep[id] = true;
        }
        verdicts.submittedIds = keep;
    }

    function latch(rowId) {
        const submitted = Object.assign({}, verdicts.submittedIds);
        submitted[rowId] = true;
        verdicts.submittedIds = submitted;
    }

    // A once-only Deny's explanation, for the page to show.
    signal explained(string text)

    // Issue #44: why an answer for a row's program applies only to this
    // connection. The bridge's `RuleRefusal::describe` sentence (a test keeps
    // them equal), never the wire `reason`.
    readonly property string notRememberedSentence: "Snitchwatch couldn't identify this program's file, so this answer applies only to this connection."
    // The row's bridge didn't advertise app-bound rules (`rowAppBoundRules`).
    readonly property string bridgeTooOldSentence: "This firewall bridge is too old to block just this program, so Deny applies to this connection only."
    // The same for an Allow that the Settings duration would have remembered.
    readonly property string bridgeTooOldAllowSentence: "This firewall bridge is too old to remember this program's Allow, so it applies to this connection only."
    // The Deny couldn't be queued: the bridge connection is gone (the page's
    // "no longer waiting" banner names the same cause).
    readonly property string notSentSentence: "The connection to the background service was lost, so this Deny wasn't sent."
    readonly property string notSentAllowSentence: "The connection to the background service was lost, so this Allow wasn't sent."
    // The same, before a click, while the feed reports no connection.
    readonly property string disconnectedText: "The connection to the background service was lost, so Deny can't be sent."

    // Whether `rowId`'s bridge session advertised app-bound rules, asked at
    // the time of use. Anything else, including a feed without the check,
    // means no: a bridge before #50/#71 would turn an inline Deny into an
    // all-apps rule.
    function rowAppBoundRules(rowId) {
        return verdicts.bridgeFeed !== null
            && typeof verdicts.bridgeFeed.appBoundRulesFor === "function"
            && verdicts.bridgeFeed.appBoundRulesFor(rowId) === true;
    }

    // Whether `rowId`'s program has a file a rule can be bound to
    // (`rowDetailsJson`'s `bindableProcessPath`). Sent with every verdict:
    // Rust sends a remembered one once-only without it. Anything else,
    // including a missing model or row, means no.
    function rowBindableProcessPath(rowId) {
        if (!verdicts.model) {
            return false;
        }
        try {
            return JSON.parse(verdicts.model.rowDetailsJson(rowId)).bindableProcessPath === true;
        } catch (e) {
            console.warn("InlineVerdicts.rowBindableProcessPath failed:", e);
            return false;
        }
    }

    // Shared by the menu preview and send: these are the actual submitted
    // tokens plus the captured record fields that give this_host its target.
    function payloadFor(rowId, choice) {
        const appBound = verdicts.rowAppBoundRules(rowId);
        let details = ({});
        try { if (verdicts.model) details = JSON.parse(verdicts.model.rowDetailsJson(rowId)); } catch (e) {}
        return { rowId: rowId, choice: choice, scope: "this_host",
            duration: verdicts.model ? verdicts.model.inlineDurationFor(rowId, choice, appBound, Durations.defaultToken) : "this_time",
            bindableProcessPath: verdicts.rowBindableProcessPath(rowId), appBoundRules: appBound,
            processPath: details.processPath || "", host: details.dstHost || "", ip: details.dstIp || "",
            // Drawn but not sent: what a click or menu pick is compared by.
            port: details.dstPort || 0, protocol: details.protocol || "" };
    }

    function scopeFor(payload) {
        // dstHost can be the producer's IP fallback; it carries no DNS provenance.
        const destination = payload.host || payload.ip || "unknown";
        return "Recorded executable: " + (payload.processPath || "unknown")
            + "; recorded destination host/IP: " + destination
            + "; any port; any protocol. "
            + (payload.bindableProcessPath && payload.appBoundRules
                ? "Remembered rules bind to this executable."
                : "Executable binding or app-bound rule support is unavailable; this request only.");
    }

    // Sends `choice` for `rowId`. Returns why a Deny (or an Allow the
    // Settings duration would have remembered) applies to this connection
    // only — "program_unknown" or "bridge_too_old" — or "not_sent" when it
    // could not be queued, else "". Leaves the explanation to the caller, so a batch explains once.
    function send(rowId, choice, once) {
        if (once && verdicts.submittedIds[rowId]) return "already_sent";
        if (verdicts.bridgeFeed === null) {
            // Unreachable in the running app (main.qml always injects the
            // feed) — but the caller has already latched `row.submitted`, so
            // a silent return here would leave a permanently un-decidable
            // row with no trace of why. Never swallow this.
            console.warn("InlineVerdicts.send: no bridgeFeed; verdict dropped for", rowId);
            return "not_sent";
        }
        const payload = verdicts.payloadFor(rowId, choice);
        const appBound = payload.appBoundRules;
        const duration = payload.duration;
        const queued = verdicts.bridgeFeed.submitVerdict(payload.rowId, payload.choice, payload.scope,
                                                         duration, payload.bindableProcessPath);
        if (choice !== "allow" && choice !== "deny") {
            return "";
        }
        if (queued === false) {
            return "not_sent";
        }
        if (once) verdicts.latch(rowId);
        // Once-only although the Settings default remembers: say why. A Deny
        // that is remembered, or an Allow that asked for nothing more, needs
        // no words.
        if (duration !== "this_time" || (choice === "allow" && Durations.defaultToken === "this_time")) {
            return "";
        }
        return verdicts.model ? verdicts.model.inlineDenyFor(rowId, appBound) : "program_unknown";
    }

    // A row's Allow button text: names the duration the click will remember
    // ("Allow (Forever)"), and is plain "Allow" where it can only be once-only
    // (the Settings default is Once, or the program/bridge can't remember).
    // The same duration `send` uses, so the label can't promise more.
    function allowLabel(rowId) {
        if (!verdicts.model) {
            return "Allow";
        }
        const token = verdicts.model.inlineDurationFor(rowId, "allow", verdicts.rowAppBoundRules(rowId),
                                                       Durations.defaultToken);
        return token === "this_time" ? "Allow" : "Allow (" + Durations.labelFor(token) + ")";
    }

    // A row's inline Allow/Deny.
    function submit(rowId, choice, once) {
        const reason = verdicts.send(rowId, choice, once);
        if (reason === "already_sent") return false;
        verdicts.explain(reason, choice);
        return reason !== "not_sent";
    }

    // Prompt-slot plan Part C. "Decide later" is offered only while
    // `rowId`'s bridge session takes it; Rust checks again before sending.
    // Reading `ok` makes bindings follow the connection.
    readonly property string decideLaterNotSentSentence: "The connection to the background service was lost, so Decide later wasn't sent."
    function rowDecideLater(rowId) {
        return verdicts.bridgeFeed !== null && verdicts.bridgeFeed.ok !== false
            && typeof verdicts.bridgeFeed.decideLaterFor === "function"
            && verdicts.bridgeFeed.decideLaterFor(rowId) === true;
    }

    // Whether it was queued. Latched like a verdict, so one row gets one.
    function decideLater(rowId) {
        if (verdicts.submittedIds[rowId]) return false;
        if (verdicts.bridgeFeed === null) {
            console.warn("InlineVerdicts.decideLater: no bridgeFeed; dropped for", rowId);
            return false;
        }
        if (verdicts.bridgeFeed.decideLater(rowId) === false) {
            verdicts.explained(verdicts.decideLaterNotSentSentence);
            return false;
        }
        verdicts.latch(rowId);
        return true;
    }

    // A click or held press answers only what was drawn when it began. These
    // name that, without flushing the buffered traffic: each connection, still
    // pending, with everything its answer would be sent with.
    readonly property string changedSentence: "What this button would answer changed while it was pressed, so nothing was sent."
    function answerText(ids, choice) {
        return JSON.stringify(ids.slice().sort().map(id =>
            [verdicts.model.isPendingRow(id), verdicts.payloadFor(id, choice)]));
    }
    function groupIds(json, sourceSession) {
        return JSON.parse(json).filter(id => !sourceSession || id.startsWith(sourceSession));
    }
    function drawnRow(rowId, choice) {
        return verdicts.model ? verdicts.answerText([rowId], choice) : "";
    }
    function drawnGroup(program, level, key, parentDomain, choice, sourceSession) {
        return verdicts.model ? verdicts.answerText(verdicts.groupIds(
            verdicts.model.drawnPendingRowIdsForGroup(program, level, key, parentDomain), sourceSession), choice) : "";
    }
    // Whether a press's `drawn` answer ("": none) is still what a click sends.
    function stillDrawn(drawn, now) {
        if (!drawn || drawn === now) return true;
        verdicts.explained(verdicts.changedSentence);
        return false;
    }

    // Issue #18 batch actions: the same choice for every pending row under
    // process group `processKey`, each with its own duration. No new WS
    // protocol — this is just N SetVerdict messages.
    function submitBatch(processKey, choice, sourceSession) {
        return verdicts.submitGroupBatch(processKey, 0, "", "", choice, sourceSession);
    }

    function submitGroupBatch(program, level, key, parentDomain, choice, sourceSession, once) {
        if (!verdicts.model) {
            return false;
        }
        let reason = "";
        let sent = false;
        try {
            // Read before the flush below can add rows never drawn.
            const shown = verdicts.drawnGroup(program, level, key, parentDomain, choice, sourceSession);
            // The synchronous model flush may also have installed a replacement
            // service's snapshot since this header was displayed.
            const ids = verdicts.groupIds(
                verdicts.model.pendingRowIdsForGroup(program, level, key, parentDomain), sourceSession);
            if (ids.length > 0 && !verdicts.stillDrawn(shown, verdicts.answerText(ids, choice))) return false;
            for (const id of ids) {
                const why = verdicts.send(id, choice, once);
                if (why === "already_sent") continue;
                sent = sent || why !== "not_sent";
                // A lost connection outranks why a sent Deny was once-only.
                if (why === "not_sent" || reason === "") {
                    reason = why || reason;
                }
            }
        } catch (e) {
            // Malformed JSON from the model would be a Rust-side bug;
            // degrade to a no-op rather than throwing in the delegate, but
            // don't swallow it silently.
            console.warn("InlineVerdicts.submitBatch failed:", e);
        }
        verdicts.explain(reason, choice);
        if (!sent && reason === "") verdicts.explained("No pending connections remain in this group.");
        return sent;
    }

    function onceOnlySentence(reason, choice) {
        switch (reason) {
        case "not_sent": return choice === "allow" ? verdicts.notSentAllowSentence
                                                   : verdicts.notSentSentence;
        case "bridge_too_old": return choice === "allow" ? verdicts.bridgeTooOldAllowSentence
                                                         : verdicts.bridgeTooOldSentence;
        default: return verdicts.notRememberedSentence;
        }
    }

    function explain(reason, choice) {
        if (reason !== "") {
            verdicts.explained(verdicts.onceOnlySentence(reason, choice));
        }
    }

    // What a Deny would do for `rowId` now: "disconnected" while the feed
    // reports no connection, else `inlineDenyFor`'s answer. Reading `ok` here
    // also makes the delegates' text bindings follow it.
    function denyKind(rowId) {
        if (verdicts.bridgeFeed !== null && verdicts.bridgeFeed.ok === false) {
            return "disconnected";
        }
        return verdicts.model
            ? verdicts.model.inlineDenyFor(rowId, verdicts.rowAppBoundRules(rowId))
            : "program_unknown";
    }

    function textFor(kind, untilRestartText) {
        switch (kind) {
        case "until_restart": return untilRestartText;
        case "disconnected": return verdicts.disconnectedText;
        default: return verdicts.onceOnlySentence(kind);
        }
    }

    // A row's Deny: its tooltip and accessible description.
    function denyText(rowId) {
        return verdicts.textFor(verdicts.denyKind(rowId),
                                "Blocks this program from this host until the firewall restarts");
    }

    // A process header's "Deny all". A group is keyed by the program's path,
    // so its first pending row speaks for all of them.
    function denyAllText(processKey) {
        const rowId = verdicts.model ? verdicts.model.firstPendingRowIdForProcess(processKey) : "";
        return verdicts.textFor(verdicts.denyKind(rowId),
                                "Blocks this program from each of these hosts until the firewall restarts");
    }
}
