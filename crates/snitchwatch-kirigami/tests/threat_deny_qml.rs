//! "Deny this address" from a threat finding opens the existing rule editor,
//! prefilled, and does nothing else: a rule is saved only by the editor's own
//! Save, never from the Threat Feeds page.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

const PROBE_URL: &str = "qrc:/threat_deny_probe.qml";

const PROBE: &str = r#"
import QtQuick
import QtQuick.Window
import com.snitchwatch.shell

Window {
    id: probe
    visible: true
    width: 900
    height: 900

    function need(cond, message) { if (!cond) throw new Error(message); }

    RulesPage {
        id: page
        anchors.fill: parent
        model: RulesModel { id: rulesModel }
    }

    Timer {
        interval: 150
        running: true
        onTriggered: {
            try {
                const sheet = page.ruleEditor;
                const controller = sheet.controller;
                sheet.enter = null;
                sheet.exit = null;
                page.inspectorSheet.enter = null;
                page.inspectorSheet.exit = null;
                const curl = { type: "simple", operand: "process.path",
                               data: "/usr/bin/curl", sensitive: true };
                rulesModel.applyServerMessageJson(JSON.stringify({ action: "setRules", rules: [
                    { name: "899-curl", displayName: "899-curl", enabled: true, action: "deny",
                      duration: "always", description: "", operator: curl,
                      precedence: false, nolog: false }] }));

                // An edit of an existing rule is open; the deny must not
                // reuse it: Save would overwrite that rule.
                probe.need(page.openRuleByName("899-curl"), "rule not found");
                page.inspectorEditButton.clicked();
                probe.need(controller.editingName === "899-curl", "not editing: " + controller.editingName);
                sheet.close();

                probe.need(page.openDenyDestination("203.0.113.9", false), "exact deny did not open");
                probe.need(sheet.opened, "the editor is not open");
                probe.need(controller.editingName === "", "Save would overwrite " + controller.editingName);
                probe.need(sheet.title === "New rule", "title " + sheet.title);
                probe.need(sheet.draft.action === "deny" && sheet.draft.duration === "always", "action/duration");
                probe.need(sheet.draft.conditions.length === 1
                    && sheet.draft.conditions[0].operand === "dest.ip"
                    && sheet.draft.conditions[0].value === "203.0.113.9", "conditions " + JSON.stringify(sheet.draft.conditions));
                // Nothing was sent or saved: the editor waits for the user.
                probe.need(!controller.busy && controller.statusText === "", "something was sent: " + controller.statusText);
                sheet.close();

                probe.need(page.openDenyDestination("198.51.100.0/24", true), "range deny did not open");
                probe.need(sheet.draft.conditions.length === 1
                    && sheet.draft.conditions[0].operand === "dest.network"
                    && sheet.draft.conditions[0].value === "198.51.100.0/24", "range " + JSON.stringify(sheet.draft.conditions));
                probe.need(!controller.busy && controller.statusText === "", "range deny sent something");
                sheet.close();

                // Text that is not an address opens nothing and says so.
                probe.need(!page.openDenyDestination("1.2.3.4 or x", false), "free text opened the editor");
                probe.need(!sheet.opened, "editor opened on free text");
                probe.need(controller.statusText.length > 0, "no reason given");
                probe.need(!page.openDenyDestination("198.51.100.7/24", true), "a range with host bits opened");
                console.warn("THREAT_DENY_COMPLETE");
            } catch (error) {
                console.warn("THREAT_DENY_FAILED " + error);
            } finally { Qt.quit(); }
        }
    }
}
"#;

#[test]
fn deny_this_destination_opens_a_prefilled_editor_and_sends_nothing() {
    init_headless_qt_env();
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let loaded = Arc::new(AtomicBool::new(false));
    let guard = engine.as_mut().map(|engine| {
        let loaded = loaded.clone();
        engine.on_object_created(move |_, object, _| {
            loaded.store(!object.is_null(), Ordering::SeqCst);
        })
    });
    let captured = capture_stderr(|| {
        if let Some(engine) = engine.as_mut() {
            engine.load_data(&QByteArray::from(PROBE), &QUrl::from(PROBE_URL));
        }
        if loaded.load(Ordering::SeqCst) {
            if let Some(app) = app.as_mut() {
                app.exec();
            }
        }
    });
    drop(guard);
    assert!(loaded.load(Ordering::SeqCst), "{captured}");
    assert!(captured.contains("THREAT_DENY_COMPLETE"), "{captured}");
    assert!(!captured.contains("THREAT_DENY_FAILED"), "{captured}");
    assert!(!captured.contains("TypeError"), "{captured}");
}

/// The page never saves a rule: it can only ask for the editor.
#[test]
fn the_threat_page_cannot_save_a_rule_and_shows_every_label_as_plain_text() {
    let page = include_str!("../qml/ThreatFeedsPage.qml");
    for forbidden in ["submit(", "addRule", "RuleEditorController", "AddRule"] {
        assert!(
            !page.contains(forbidden),
            "the page must not use {forbidden}"
        );
    }
    for rich in ["RichText", "StyledText", "AutoText", "MarkdownText"] {
        assert!(!page.contains(rich), "the page must not use {rich}");
    }
    let labels = page.matches("Controls.Label {").count();
    let plain = page.matches("textFormat: Text.PlainText").count();
    assert!(
        labels > 0 && labels == plain,
        "{labels} labels, {plain} PlainText"
    );
    assert!(page.contains("signal denyDestinationRequested"));
}
