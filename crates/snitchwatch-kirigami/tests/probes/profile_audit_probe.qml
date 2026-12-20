import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ApplicationWindow {
    id: window
    visible: true
    width: 740
    height: 850
    property var requests: []
    property bool opened: false

    QtObject {
        id: stub
        property string auditJson: "{}"
        function setAuditOpen(value) { window.opened = value; }
        function tickAudit() {}
        function requestAudit(action, session) { window.requests.push([action, session]); }
    }

    pageStack.initialPage: Kirigami.ScrollablePage {
        ProfileAuditSection { id: audit; width: parent.width; model: stub }
    }

    function find(item, name) {
        if (item.objectName === name) return item;
        for (let i = 0; i < item.children.length; ++i) {
            const found = find(item.children[i], name);
            if (found) return found;
        }
        return null;
    }

    function check(condition, problem) {
        if (!condition) throw new Error(problem);
    }

    function run() {
        const before = {
            available: true, session: "7", persistent: true, older: true, dropped: true,
            settings: { enabled: true, consent: { acceptedByUid: 42 } },
            rows: [{ seq: 1, atMs: Date.now() - 150000, kind: "activated", trigger: "network",
                from: { name: "Office" }, to: { name: "At Home" }, network: "HomeNet" }]
        };
        check(!audit.visible, "older bridges hide the section");
        stub.auditJson = JSON.stringify(before);
        check(audit.visible && !audit.expanded && !opened, "section starts collapsed");
        const toggle = find(audit, "profileAuditToggle");
        check(toggle.focusPolicy !== Qt.NoFocus, "the expand button accepts keyboard focus");
        toggle.clicked();
        check(audit.expanded && opened, "the section opens through the button");
        check(find(audit, "profileAuditTime").text.includes("minutes ago · "), "relative and absolute timestamp");
        check(find(audit, "profileAuditDropped").visible, "gap disclosure");
        check(find(audit, "profileAuditConsentActor").text.includes("uid 42"), "other session consent attribution");
        find(audit, "profileAuditOlder").clicked();
        check(requests[0][0] === "older", "older page control");
        find(audit, "profileAuditClear").clicked();
        check(requests.length === 1, "Clear waits for confirmation");
        const dialog = audit.confirmationDialog;
        check(dialog && dialog.visible, "confirmation opened");
        check(dialog.parent === window.overlay && dialog.anchors.centerIn === dialog.parent,
            "confirmation is centered in the window overlay");
        dialog.customFooterActions[0].trigger();
        check(requests[1][0] === "clear" && requests[1][1] === "7", "confirmed clear includes session");
        audit.confirm("disable");
        before.session = "8";
        stub.auditJson = JSON.stringify(before);
        check(!dialog.opened, "reconnection closes the stale confirmation");
        before.settings = { enabled: false };
        before.eraseRetry = true;
        before.notice = "Network recording is off. The saved network names couldn't be erased.";
        stub.auditJson = JSON.stringify(before);
        check(find(audit, "profileAuditEraseRetry").visible, "failed erase can be retried");
        check(find(audit, "profileAuditNotice").text.includes("couldn't be erased"), "failed erase reported");
    }

    Component.onCompleted: Qt.callLater(function () {
        try {
            run();
            console.warn("PROFILE_AUDIT_COMPLETE");
        } catch (problem) {
            console.error("PROFILE_AUDIT_FAILED", problem);
        }
        Qt.quit();
    })
}
