//! Read-only policy evidence and weekly preview in the Profiles UI.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;

const PROBE: &str = r#"
import QtQuick
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ApplicationWindow {
    id: root
    visible: true
    width: 500
    height: 650
    property int changes: 0

    RulesModel {
        id: currentRules
        onRuleChangeRequested: root.changes++
    }
    ProfilesModel {
        id: currentProfiles
        onProfileChangeRequested: root.changes++
    }
    pageStack.initialPage: ProfilesPage {
        model: currentProfiles
        scheduleRules: currentRules
    }

    QtObject {
        id: profileFixture
        property string name: "<b>Office</b>"
        property bool hasSnapshot: true
        signal modelReset()
        function profileScheduleJson() {
            if (!hasSnapshot) return "";
            return JSON.stringify({active:{name:name, hasMatchers:true},
                appliesRules:true, choices:[{id:"sample", name:name}]});
        }
    }
    QtObject {
        id: ruleFixture
        property bool hasSnapshot: true
        signal modelReset()
        signal listedChanged()
        signal notShownTextChanged()
        signal countHintTextChanged()
        function ruleScheduleJson() {
            if (!hasSnapshot) return "";
            return JSON.stringify({upcoming:[{atMs:1785744000000,
                display:"<b>Sample rule</b>", duration:"5m"}], count:1,
                uncertain:1, once:0, untilRestart:0, incompleteList:false});
        }
    }
    ScheduleSheet {
        id: fixture
        profileModel: profileFixture
        rulesModel: ruleFixture
        bridgeConnected: true
        bridgeSession: "1"
    }

    function find(item, name) {
        if (!item) return null;
        if (item.objectName === name) return item;
        for (const child of (item.children || [])) {
            const found = find(child, name);
            if (found) return found;
        }
        return null;
    }
    function check(ok, explanation) {
        if (!ok) throw new Error(explanation);
    }
    function safely(action) {
        try {
            action();
        } catch (error) {
            console.warn("SCHEDULES_FAILED: " + error);
            Qt.quit();
        }
    }

    function checkPlanning(sheet) {
        const jan = Date.UTC(2026, 0, 4, 15);
        const overnight = sheet.previewAt(jan, 0, "23:30", "01:00", true);
        check(overnight.transitions.length === 2
            && overnight.transitions[0].atMs === Date.UTC(2026, 0, 4, 23, 30)
            && overnight.transitions[1].atMs === Date.UTC(2026, 0, 5, 1), "UTC overnight window");
        const inside = sheet.previewAt(Date.UTC(2026, 0, 5, 0), 0, "23:30", "01:00", true);
        check(inside.inWindow && !inside.transitions[0].starts, "inside overnight window");
        check(sheet.previewAt(jan, 0, "25:00", "01:00", true) === null, "invalid time accepted");
        check(sheet.previewAt(jan, 0, "01:00", "01:00", true) === null, "identical endpoints accepted");

        const spring = sheet.previewAt(Date.UTC(2026, 2, 8, 0), 0, "02:30", "04:00", false);
        check(spring.skipped === 1 && spring.transitions[0].atMs === Date.UTC(2026, 2, 15, 6, 30),
            "nonexistent local time was not skipped: " + JSON.stringify(spring));
        const fall = sheet.previewAt(Date.UTC(2026, 10, 1, 0), 0, "01:30", "03:00", false);
        check(fall.skipped === 1 && fall.transitions[0].atMs === Date.UTC(2026, 10, 8, 6, 30),
            "ambiguous local time was not skipped: " + JSON.stringify(fall));
    }

    Timer {
        interval: 8000
        running: true
        onTriggered: {
            console.warn("SCHEDULES_FAILED: probe stalled");
            Qt.quit();
        }
    }

    Component.onCompleted: Qt.callLater(() => safely(() => {
        const page = root.pageStack.currentItem;
        const button = root.find(page, "openSchedules");
        check(button && button.visible, "Profiles has no schedule entry");
        button.clicked();
        check(page.scheduleSheet.visible, "entry did not open the schedule sheet");
        check(!page.scheduleSheet.profile && !page.scheduleSheet.rules, "offline evidence looked live");
        checkPlanning(page.scheduleSheet);

        const starts = root.find(page.scheduleSheet.contentItem, "scheduleStart");
        const ends = root.find(page.scheduleSheet.contentItem, "scheduleEnd");
        const preview = root.find(page.scheduleSheet.contentItem, "schedulePreview");
        starts.text = "23:30";
        ends.text = "01:00";
        preview.clicked();
        check(page.scheduleSheet.planned !== null, "weekly preview control did not render a plan");
        check(root.find(page.scheduleSheet.contentItem, "scheduleTransition"), "no transition in the UI");
        check(root.changes === 0, "weekly preview tried to mutate policy");
        page.scheduleSheet.close();

        fixture.open();
        fixture.refreshEvidence();
        const profileLabel = root.find(fixture.contentItem, "scheduleActiveProfile");
        const ruleLabel = root.find(fixture.contentItem, "scheduleExpiry");
        check(profileLabel.text.includes("<b>Office</b>") && profileLabel.textFormat === Text.PlainText,
            "profile name was not shown literally");
        check(ruleLabel.text.includes("<b>Sample rule</b>") && ruleLabel.textFormat === Text.PlainText,
            "rule expiry was not shown literally");
        profileFixture.name = "Home";
        profileFixture.modelReset();
        Qt.callLater(() => safely(() => {
            check(profileLabel.text.includes("Home"), "profile activation did not refresh");
            profileFixture.hasSnapshot = false;
            ruleFixture.hasSnapshot = false;
            fixture.bridgeSession = "2";
            check(fixture.bridgeConnected && !fixture.profile && !fixture.rules,
                "coalesced reconnect kept stale policy evidence");
            Qt.callLater(() => safely(() => {
                check(!fixture.profile && !fixture.rules, "reconnect reloaded a stale snapshot");
                profileFixture.hasSnapshot = true;
                profileFixture.name = "New session";
                profileFixture.modelReset();
                Qt.callLater(() => safely(() => {
                    check(fixture.profile?.active?.name === "New session" && !fixture.rules,
                        "fresh profile snapshot did not repopulate independently");
                    fixture.bridgeConnected = false;
                    check(!fixture.profile && !fixture.rules, "disconnect kept stale policy evidence");
                    console.warn("SCHEDULES_COMPLETE");
                    Qt.quit();
                }));
            }));
        }));
    }))
}
"#;

#[test]
fn schedules_open_and_preview_timezone_transitions_without_changing_policy() {
    // An isolated test binary makes the system-local weekly case deterministic.
    std::env::set_var("TZ", "America/New_York");
    common::init_headless_qt_env();
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let loaded = Arc::new(AtomicBool::new(false));
    let guard = engine.as_mut().map(|engine| {
        let loaded = loaded.clone();
        engine.on_object_created(move |_, root, _| {
            loaded.store(!root.is_null(), Ordering::SeqCst);
        })
    });
    let captured = common::capture_stderr(|| {
        engine.as_mut().unwrap().load_data(
            &QByteArray::from(PROBE),
            &QUrl::from("qrc:/schedules_probe.qml"),
        );
        if loaded.load(Ordering::SeqCst) {
            app.as_mut().unwrap().exec();
        }
    });
    drop(guard);
    assert!(loaded.load(Ordering::SeqCst), "{captured}");
    assert!(captured.contains("SCHEDULES_COMPLETE"), "{captured}");
    assert!(!captured.contains("SCHEDULES_FAILED"), "{captured}");
    assert!(!captured.contains("TypeError"), "{captured}");
}
