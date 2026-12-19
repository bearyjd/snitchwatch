//! R06: "Analyze rules" marks a rule identical to another ("Same as ...") and
//! an allow rule that matches any destination and takes precedence over
//! narrower ones ("Over-broad: ..."): each row names the rules and the link
//! opens the first one named; unrelated rows stay clear; the summary counts
//! them in a separate sentence; every label is PlainText and none says
//! anything was or will be removed or changed.
//!
//! Same probe shape as `rules_insights_qml.rs`; the analysis runs on a worker
//! thread, so the probe continues from `analysisJsonChanged`. Run headless
//! with `QT_QPA_PLATFORM=offscreen`.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};

#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

const PROBE_URL: &str = "qrc:/rules_overlap_probe.qml";

#[test]
fn duplicate_and_over_broad_findings_are_shown_honestly() {
    init_headless_qt_env();

    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let root_ok = Arc::new(AtomicBool::new(false));

    let qml = r#"
import QtQuick
import QtQuick.Window
import com.snitchwatch.shell

Window {
    id: probeWindow
    visible: true
    width: 1000
    height: 800

    property var failures: []
    property int stage: 0

    function check(ok, what) {
        if (!ok) {
            probeWindow.failures.push(what);
        }
    }
    function leaf(operand, data) {
        return { type: "simple", operand: operand, data: data, sensitive: false };
    }
    function all(members) {
        return { type: "list", operand: "list", list: members };
    }
    function rule(name, operator) {
        return { name: name, displayName: name, enabled: true, action: "allow",
                 duration: "always", description: "", operator: operator,
                 precedence: false, nolog: false, readOnlyReason: null,
                 created: Math.floor(Date.now() / 1000) };
    }
    function setRules(rules) {
        rulesModel.applyServerMessageJson(JSON.stringify({ action: "setRules", rules: rules }));
    }
    function findChild(item, name) {
        if (!item) {
            return null;
        }
        if (item.objectName === name) {
            return item;
        }
        const kids = item.children || [];
        for (let i = 0; i < kids.length; i++) {
            const found = probeWindow.findChild(kids[i], name);
            if (found) {
                return found;
            }
        }
        return item.contentItem ? probeWindow.findChild(item.contentItem, name) : null;
    }
    function row(index) {
        page.rulesList.forceLayout();
        return page.rulesList.itemAtIndex(index);
    }
    function text(index, name) {
        const label = probeWindow.findChild(probeWindow.row(index), name);
        return label && label.visible ? label.text : "";
    }
    function header(name) {
        const label = probeWindow.findChild(page.header, name);
        return label && label.visible ? label.text : "";
    }

    RulesPage {
        id: page
        anchors.fill: parent
        model: RulesModel { id: rulesModel }
    }

    Connections {
        target: rulesModel
        function onAnalysisJsonChanged() {
            probeWindow.advance();
        }
    }

    function advance() {
        try {
            const info = JSON.parse(rulesModel.analysisJson);
            if (probeWindow.stage === 1 && info.state === "done") {
                probeWindow.stage = 2;
                probeWindow.afterAnalysis(info);
            }
        } catch (e) {
            probeWindow.failures.push("exception: " + e);
            probeWindow.finish();
        }
    }

    function finish() {
        try {
            if (probeWindow.failures.length > 0) {
                throw new Error("overlap probe: " + probeWindow.failures.join("; "));
            }
        } finally {
            Qt.quit();
        }
    }

    function start() {
        probeWindow.setRules([
            probeWindow.rule("100-twin", probeWindow.leaf("dest.host", "twin.example")),
            probeWindow.rule("200-twin", probeWindow.leaf("dest.host", "twin.example")),
            probeWindow.rule("300-narrow", probeWindow.all([
                probeWindow.leaf("process.path", "/opt/bin/curl"),
                probeWindow.leaf("dest.host", "a.example")])),
            probeWindow.rule("400-any", probeWindow.leaf("process.path", "/opt/bin/curl")),
            probeWindow.rule("500-solo", probeWindow.leaf("dest.host", "solo.example")),
            // Differs from 100-twin in direction only: not a duplicate.
            probeWindow.rule("600-port", probeWindow.leaf("dest.port", "53")),
            probeWindow.rule("700-port", probeWindow.leaf("source.port", "53"))
        ]);
        for (let i = 0; i < 7; i++) {
            probeWindow.check(probeWindow.text(i, "overlapLabel") === "",
                              "a finding before anyone asked on row " + i);
        }
        probeWindow.stage = 1;
        rulesModel.analyze();
    }

    function afterAnalysis(info) {
        probeWindow.check(info.duplicates === 1 && info.overBroad === 1,
                          "counts: " + JSON.stringify(info));
        const twin = probeWindow.text(0, "overlapLabel");
        probeWindow.check(twin === "Same as 200-twin: identical conditions, action, duration, "
                                   + "precedence and logging; among them, 200-twin is the one "
                                   + "that can decide.",
                          "twin: '" + twin + "'");
        const broad = probeWindow.text(3, "overlapLabel");
        probeWindow.check(broad === "Over-broad: allows any destination and takes precedence "
                                    + "over 1 narrower rule, so it never decides: 300-narrow.",
                          "broad: '" + broad + "'");
        for (const index of [1, 2, 4, 5, 6]) {
            probeWindow.check(probeWindow.text(index, "overlapLabel") === "",
                              "row " + index + " flagged: '"
                              + probeWindow.text(index, "overlapLabel") + "'");
        }
        // The shadow finding is its own, unchanged.
        probeWindow.check(probeWindow.text(2, "shadowLabel").startsWith("Never decides: 400-any"),
                          "shadow: '" + probeWindow.text(2, "shadowLabel") + "'");

        const summary = probeWindow.header("analysisSummary");
        probeWindow.check(summary.indexOf("1 rule is the same as another rule (marked below).") > 0
                          && summary.indexOf("1 rule allows any destination and takes "
                                             + "precedence over narrower rules") > 0
                          && summary.startsWith("2 rules may never decide a connection"),
                          "summary: '" + summary + "'");

        const label = probeWindow.findChild(probeWindow.row(3), "overlapLabel");
        probeWindow.check(!!label && label.textFormat === Text.PlainText,
                          "an overlap label is not PlainText");
        for (const t of [twin, broad, summary]) {
            for (const word of ["removed", "deleted", "disabled", "changed by", "fixed",
                                 "same way", "redundant", "delete", "should"]) {
                probeWindow.check(t.toLowerCase().indexOf(word) < 0, "'" + t + "' says " + word);
            }
        }

        // The link opens the first rule the finding names.
        const show = probeWindow.findChild(probeWindow.row(3), "overlapShow");
        probeWindow.check(show !== null && show.visible, "no link to the narrower rule");
        if (show) {
            show.clicked();
        }
        probeWindow.check(page.inspectName === "300-narrow",
                          "the link opened '" + page.inspectName + "'");
        page.inspectorSheet.close();
        const none = probeWindow.findChild(probeWindow.row(4), "overlapShow");
        probeWindow.check(none === null || !none.visible, "a link on a row without a finding");

        // A changed list takes the findings away at once.
        probeWindow.setRules([probeWindow.rule("500-solo", probeWindow.leaf("dest.host", "x"))]);
        probeWindow.check(probeWindow.text(0, "overlapLabel") === "", "a finding survived a change");
        probeWindow.finish();
    }

    Timer {
        interval: 150
        running: true
        repeat: false
        onTriggered: {
            try {
                probeWindow.start();
            } catch (e) {
                probeWindow.failures.push("exception: " + e);
                probeWindow.finish();
            }
        }
    }

    Timer {
        interval: 20000
        running: true
        repeat: false
        onTriggered: {
            probeWindow.failures.push("the analysis never finished (stage "
                                      + probeWindow.stage + ")");
            probeWindow.finish();
        }
    }
}
"#;

    let guard = engine.as_mut().map(|engine| {
        let root_ok = root_ok.clone();
        engine.on_object_created(move |_engine, obj, _url| {
            // SAFETY: pointer only tested for null, never dereferenced.
            root_ok.store(!obj.is_null(), Ordering::SeqCst);
        })
    });

    let captured = capture_stderr(|| {
        if let Some(engine) = engine.as_mut() {
            engine.load_data(&QByteArray::from(qml), &QUrl::from(PROBE_URL));
        }
        if root_ok.load(Ordering::SeqCst) {
            if let Some(app) = app.as_mut() {
                app.exec();
            }
        }
    });
    drop(guard);

    assert!(
        root_ok.load(Ordering::SeqCst),
        "RulesPage overlap probe failed to load (QML parse error)"
    );
    let bad_lines: Vec<&str> = captured
        .lines()
        .filter(|line| line.contains(PROBE_URL))
        .collect();
    assert!(
        bad_lines.is_empty(),
        "RulesPage overlap probe reported errors:\n{}",
        bad_lines.join("\n")
    );
}
