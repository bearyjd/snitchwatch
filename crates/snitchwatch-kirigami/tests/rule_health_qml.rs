//! The Rules title action runs the real analysis and opens a read-only review.

#[allow(unused_imports)]
use snitchwatch_kirigami::rules_model as _;

#[path = "../src/accessibility_test.rs"]
mod accessibility;
mod common;
#[path = "../src/key_repeat_test.rs"]
mod key_repeat;
#[path = "support/probe_runner.rs"]
mod probe_runner;

#[test]
fn rule_health_runs_filters_jumps_and_invalidates_without_mutations() {
    probe_runner::run(
        PROBE,
        "qrc:/rule_health_probe.qml",
        "RULE_HEALTH_PROBE_DONE",
    );
}

const PROBE: &str = r#"
import QtQuick
import QtQuick.Window
import QtTest
import com.snitchwatch.shell

Window {
    id: probe
    visible: true
    width: 1000
    height: 760
    readonly property string doneMarker: "RULE_HEALTH_PROBE_DONE"
    readonly property string canary: "<b>Review this rule</b>"
    readonly property string rawName: "100-conflict-\u202edeny"
    readonly property string safeName: "100-conflict-deny"
    readonly property real day: 86400000
    property var titleRow
    property var jumpName
    property var sent: []
    property var analysisStates: []
    // @a11y-guard
    // @list-keys

    Item { id: titleHost; width: parent.width; height: 48 }
    RulesPage {
        id: page
        anchors { top: titleHost.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }
        model: RulesModel { id: rules }
    }
    Connections {
        target: rules
        function onRuleChangeRequested(json) { probe.sent.push(JSON.parse(json)); }
        function onAnalysisJsonChanged() { probe.analysisStates.push(probe.analysisState()); }
    }

    function item(root, name) {
        return probe.find(root, child => child.objectName === name);
    }
    function analysisState() {
        return JSON.parse(rules.analysisJson || "{}").state;
    }
    function leaf(operand, data) {
        return { type: "simple", operand, data, sensitive: false };
    }
    function rule(name, action, operator, nolog = false, displayName = name) {
        return { name, displayName, action, operator, nolog, enabled: true,
                 precedence: false, duration: "always", description: "",
                 created: Math.floor((Date.now() - 40 * probe.day) / 1000) };
    }
    function setRules(rows) {
        rules.applyServerMessageJson(JSON.stringify({ action: "setRules", rules: rows }));
    }
    function seed() {
        probe.setRules([
            probe.rule(probe.rawName, "deny", probe.leaf("dest.host", "conflict.example"), false, ""),
            probe.rule("200-conflict-allow", "allow", probe.leaf("dest.host", "conflict.example"), false, "<b>Review this \u200brule</b>"),
            probe.rule("300-twin", "allow", probe.leaf("dest.host", "duplicate.example")),
            probe.rule("400-twin", "allow", probe.leaf("dest.host", "duplicate.example")),
            probe.rule("500-narrow", "allow", { type: "list", operand: "list", list: [
                probe.leaf("process.path", "/opt/bin/example"),
                probe.leaf("dest.host", "narrow.example")] }),
            probe.rule("600-broad", "allow", probe.leaf("process.path", "/opt/bin/example")),
            probe.rule("700-unused", "allow", probe.leaf("dest.host", "unused.example")),
            probe.rule("800-no-log", "allow", probe.leaf("dest.host", "nolog.example"), true)
        ]);
        probe.counts([]);
    }
    function counts(hits) {
        rules.applyServerMessageJson(JSON.stringify({
            action: "ruleHits", hits, sinceUnixMs: Date.now() - 30 * probe.day,
            storage: { persistent: true }, lossy: false, lastGapUnixMs: null
        }));
    }
    function open() {
        const analyze = probe.item(probe.titleRow, "analyzeButton");
        probe.analysisStates = [];
        analyze.forceActiveFocus();
        probe.key(Qt.Key_Space);
        probe.expect(probe.analysisStates.includes("running"), "Analyze did not start the worker");
    }
    function analyzed() {
        return page.healthSheet.opened && page.healthSheet.report && probe.analysisState() === "done"
            ? "" : "the real Rules analysis and sheet";
    }
    function sheetItem(name) {
        return probe.item(page.healthSheet.contentItem, name);
    }

    Component.onCompleted: {
        probe.step("mount Rules and seed records", null, function () {
            probe.requestActivate();
            probe.titleRow = page.titleDelegate.createObject(titleHost, { width: titleHost.width });
            probe.seed();
        });
        probe.step("activate Analyze through the keyboard", function () {
            const button = probe.item(probe.titleRow, "analyzeButton");
            return button && button.enabled ? "" : "Analyze rules";
        }, probe.open);
        probe.step("host path check explains the disconnected state", probe.analyzed, function () {
            const check = probe.sheetItem("healthCheckExecutables");
            probe.expect(check && check.enabled, "host check action is unavailable");
            check.forceActiveFocus();
            probe.key(Qt.Key_Space);
            const status = probe.sheetItem("healthExecutableStatus");
            probe.expect(status.visible && status.text.includes("A connected bridge"),
                         "missing bridge evidence should be explained");
        });
        probe.step("inspect completed findings", probe.analyzed, function () {
            const report = JSON.parse(rules.healthJson());
            const findings = report.findings;
            probe.expect(!report.limited && report.total === findings.length, "small report was incomplete");
            const conflict = findings.find(f => f.kind === "conflict" &&
                f.related.some(r => r.action !== f.action));
            probe.expect(!!conflict, "opposite-action conflict was missing");
            probe.expect(findings.some(f => f.kind === "duplicate"), "duplicate was missing");
            probe.expect(findings.some(f => f.kind === "broad"), "broader rule was missing");
            probe.expect(findings.some(f => f.kind === "unused" && f.name === "700-unused"),
                         "unused rule was missing");
            probe.expect(!findings.some(f => f.kind === "unused" && f.name === "800-no-log"),
                         "no-log rule was called unused");
            probe.analysisStates = [];
            probe.counts([{ name: "700-unused", count: 1, lastHitUnixMs: Date.now() }]);
        });
        probe.step("live counters remove the unused finding", function () {
            const report = page.healthSheet.report;
            return report && !report.findings.some(f => f.kind === "unused" && f.name === "700-unused")
                ? "" : "the sheet to apply the updated hit count";
        }, function () {
            probe.expect(page.healthSheet.opened && probe.analysisState() === "done"
                         && !probe.analysisStates.includes("running"), "live hits reran analysis or closed the sheet");
            const filter = probe.sheetItem("healthFilter");
            const index = filter.indexOfValue("conflict");
            probe.expect(index >= 0, "conflict category was missing");
            filter.currentIndex = index;
            filter.activated(index);
            probe.width = 460;
        });
        probe.step("filter remains readable at a narrow width", function () {
            return probe.sheetItem("healthPrimaryRule") && probe.sheetItem("healthFindingName")
                ? "" : "the filtered finding and controls";
        }, function () {
            const sheet = page.healthSheet;
            const list = probe.sheetItem("healthFindings");
            const name = probe.sheetItem("healthFindingName");
            const reason = probe.sheetItem("healthFindingReason");
            const jump = probe.sheetItem("healthPrimaryRule");
            const findings = sheet.filteredFindings;
            probe.expect(findings.length > 0 && findings.every(f => f.kind === "conflict"),
                         "category did not restrict findings");
            probe.expect(list.count === findings.length, "filtered rows were not rendered");
            probe.expect(name.textFormat === Text.PlainText && name.text.includes(probe.canary),
                         "rule name was not rendered literally");
            probe.expect(reason && reason.textFormat === Text.PlainText, "reason rendered as markup");
            const raw = findings[0].related.find(f => f.name === probe.rawName)
                || findings.find(f => f.name === probe.rawName);
            probe.expect(raw && raw.identity === probe.safeName, "raw identity was not sanitized for display");
            const unsafeLabel = probe.find(sheet.contentItem, child =>
                /[\u202e\u200b]/.test(String(child.text || "") + String(child.Accessible.name || "")));
            probe.expect(!unsafeLabel, "hidden formatting reached a visible or accessible label");
            const fallback = probe.find(sheet.contentItem, child =>
                child.textFormat === Text.PlainText && String(child.text || "").includes(probe.safeName));
            probe.expect(!!fallback, "sanitized fallback name was not shown in plain text");
            const related = probe.sheetItem("healthRelatedRule");
            probe.expect(related && related.Accessible.name.includes(probe.safeName),
                         "related action did not expose the sanitized fallback name");
            const pos = jump.mapToItem(null, 0, 0);
            probe.expect(pos.x >= -1 && pos.x + jump.width <= probe.width + 1,
                         "jump control overflowed the narrow window");
            probe.jumpName = findings[0].name;
            jump.forceActiveFocus();
            probe.key(Qt.Key_Space);
        });
        probe.step("jump opens the selected rule", function () {
            return page.inspectorSheet.opened ? "" : "the rule inspector";
        }, function () {
            probe.expect(page.inspectName === probe.jumpName, "jump opened " + page.inspectName);
            probe.expect(!page.healthSheet.opened, "jump did not close Rule Health");
            probe.expect(probe.sent.length === 0, "jump submitted a rule mutation");
            page.inspectorSheet.close();
            probe.width = 1000;
        });
        probe.step("rerun after the jump", function () {
            return page.inspectorSheet.visible ? "the inspector to close" : "";
        }, probe.open);
        probe.step("jump to the related rule after reopening", probe.analyzed, function () {
            const filter = probe.sheetItem("healthFilter");
            filter.currentIndex = filter.indexOfValue("conflict");
            filter.activated(filter.currentIndex);
        });
        probe.step("activate related jump", function () {
            return probe.sheetItem("healthRelatedRule") ? "" : "related rule action";
        }, function () {
            probe.jumpName = page.healthSheet.filteredFindings[0].related[0].name;
            probe.sheetItem("healthRelatedRule").clicked();
        });
        probe.step("related jump preserves raw navigation identity", function () {
            return page.inspectorSheet.opened ? "" : "the related rule inspector";
        }, function () {
            probe.expect(probe.jumpName === probe.rawName && page.inspectName === probe.rawName,
                         "related jump did not preserve the raw rule name");
            probe.expect(probe.sent.length === 0, "related jump submitted a mutation");
            page.inspectorSheet.close();
        });
        probe.step("reopen before changing the rule list", function () {
            return page.inspectorSheet.visible ? "the related inspector to close" : "";
        }, probe.open);
        probe.step("replace rules and discard stale findings", probe.analyzed, function () {
            probe.setRules([probe.rule("replacement", "allow", probe.leaf("dest.host", "new.example"))]);
            probe.expect(probe.analysisState() === "stale", "changed rules left analysis current");
            probe.expect(page.healthSheet.filteredFindings.length === 0, "old findings remained visible");
            probe.expect(probe.sent.length === 0, "analysis submitted a rule mutation");
            probe.key(Qt.Key_Escape);
        });
        probe.step("Escape closes the stale sheet", function () {
            return page.healthSheet.visible ? "Rule Health to close" : "";
        }, function () {
            probe.expect(probe.sent.length === 0, "closing submitted a rule mutation");
        });
    }
}
"#;
