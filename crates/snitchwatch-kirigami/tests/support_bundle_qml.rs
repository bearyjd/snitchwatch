//! Real QML and controller. The bridge stays disconnected and saving is
//! traced through to the exact preview bytes in an isolated data directory.
mod common;

use cxx_qt_lib::{QByteArray, QQmlApplicationEngine, QUrl};
use std::{
    os::unix::fs::PermissionsExt,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

const QML: &str = r#"
import QtQuick
import QtQuick.Window
import com.snitchwatch.shell

Window {
    id: root
    width: 900
    height: 850
    visible: true
    property int step: 0

    SupportBundleController { id: ctl }
    SupportBundleSheet { id: sheet; controller: ctl; parent: root.contentItem }

    function find(item, name) {
        if (!item) return null;
        if (item.objectName === name) return item;
        for (const child of item.children || []) {
            const result = find(child, name);
            if (result) return result;
        }
        return null;
    }

    Component.onCompleted: sheet.open()

    Timer {
        interval: 40
        repeat: true
        running: true
        onTriggered: {
            if (!sheet.opened) return;
            try {
                const crash = root.find(sheet.contentItem, "supportBundleCrashLog");
                const gui = root.find(sheet.contentItem, "supportBundleGuiLog");
                const warning = root.find(sheet.contentItem, "supportBundleTailWarning");
                const save = root.find(sheet.contentItem, "supportBundleSave");
                const request = root.find(sheet.contentItem, "supportBundleRequest");
                const preview = root.find(sheet.contentItem, "supportBundlePreview");
                if (root.step === 0) {
                    if (crash.checked || gui.checked || warning.visible || save.enabled || ctl.busy)
                        throw new Error("consent, send, or save must default off");
                    gui.checked = true;
                    gui.toggled();
                    if (!warning.visible) throw new Error("missing tail warning");
                    gui.checked = false;
                    gui.toggled();
                    request.clicked();
                    root.step++;
                } else if (root.step === 1 && !ctl.busy) {
                    if (!save.enabled || !preview.visible || preview.textFormat !== Text.PlainText
                        || preview.activeFocusOnTab || preview.selectByMouse === true
                        || preview.selectByKeyboard === true || preview.Accessible.role !== Accessible.StaticText
                        || preview.Accessible.description !== preview.text)
                        throw new Error("preview must be readable and nonselectable");
                    const bundle = JSON.parse(preview.text);
                    if (bundle.tailsIncluded.length || bundle.bridge.unavailable !== "notConnected")
                        throw new Error("unexpected consent or bridge status");
                    console.warn("SUPPORT_PREVIEW " + JSON.stringify(preview.text));
                    save.clicked();
                    root.step++;
                } else if (root.step === 2 && !ctl.saving) {
                    const open = root.find(sheet.contentItem, "supportBundleOpenFolder");
                    if (!open.visible || ctl.savedLocation.length === 0 || save.enabled)
                        throw new Error("saved confirmation or folder action missing");
                    console.warn("SUPPORT_DONE");
                    Qt.quit();
                }
            } catch (error) {
                console.warn("SUPPORT_FAILED " + error);
                Qt.quit();
            }
        }
    }

    Timer {
        interval: 12000
        running: true
        onTriggered: { console.warn("SUPPORT_FAILED timeout"); Qt.quit(); }
    }
}
"#;

#[test]
fn status_support_sheet_previews_and_saves_only_on_explicit_actions() {
    common::init_headless_qt_env();
    let isolated = tempfile::tempdir().unwrap();
    std::env::set_var("XDG_CONFIG_HOME", isolated.path());
    std::env::set_var("XDG_STATE_HOME", isolated.path());
    std::env::set_var("XDG_DATA_HOME", isolated.path());
    let mut app = snitchwatch_kirigami::application::new();
    let mut engine = QQmlApplicationEngine::new();
    let ready = Arc::new(AtomicBool::new(false));
    let guard = engine.as_mut().map(|engine| {
        let ready = ready.clone();
        engine.on_object_created(move |_, object, _| {
            ready.store(!object.is_null(), Ordering::SeqCst);
        })
    });
    let output = common::capture_stderr(|| {
        engine.pin_mut().load_data(
            &QByteArray::from(QML),
            &QUrl::from("qrc:/support_bundle_probe.qml"),
        );
        if ready.load(Ordering::SeqCst) {
            app.pin_mut().exec();
        }
    });
    drop(guard);
    assert!(
        !output.contains("SUPPORT_FAILED") && output.contains("SUPPORT_DONE"),
        "{output}"
    );
    let preview: String = serde_json::from_str(
        output
            .lines()
            .find_map(|line| line.split_once("SUPPORT_PREVIEW ").map(|(_, json)| json))
            .unwrap(),
    )
    .unwrap();
    let directory = isolated.path().join("snitchwatch/support-bundles");
    let files: Vec<_> = std::fs::read_dir(directory)
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(files.len(), 1);
    assert!(files[0]
        .file_name()
        .to_string_lossy()
        .starts_with("support-bundle-"));
    assert_eq!(
        files[0].metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(std::fs::read(files[0].path()).unwrap(), preview.as_bytes());
}
