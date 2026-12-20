//! Research writes must publish the entire settings transaction, without a
//! learning tick rescuing stale controller properties.
use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
use snitchwatch_kirigami::settings::{
    read_settings, write_settings, Learning, Settings, SilentMode,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod common;

#[test]
fn research_mutation_publishes_expired_learning_and_write_failure() {
    common::init_headless_qt_env();
    std::env::remove_var("SNITCHWATCH_DEMO");
    let config = tempfile::tempdir().unwrap();
    std::env::set_var("XDG_CONFIG_HOME", config.path());
    let path = snitchwatch_kirigami::paths::settings_path();
    assert!(path.starts_with(config.path()));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut app = QGuiApplication::new();

    for fail_write in [false, true] {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        write_settings(
            &path,
            &Settings {
                silent_mode: Some(SilentMode::Allow),
                learning: Some(Learning::begin(now, 60_000, Some(SilentMode::Deny))),
                ..Settings::default()
            },
        )
        .unwrap();
        let worker_path = path.clone();
        let worker = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(15);
            // The marker is written only after the QML properties show the
            // live learning window, so startup cannot perform the restore.
            while !read_settings(&worker_path)
                .ip_research
                .enabled_provider_ids
                .contains(&"abuseipdb".into())
            {
                assert!(Instant::now() < deadline, "live window was never shown");
                std::thread::sleep(Duration::from_millis(5));
            }
            let mut expired = read_settings(&worker_path);
            expired.learning = Some(Learning::begin(1_000, 60_000, Some(SilentMode::Deny)));
            expired
                .ip_research
                .enabled_provider_ids
                .push("rdap-org".into());
            if fail_write {
                let real = worker_path.with_file_name("readonly-target.json");
                write_settings(&real, &expired).unwrap();
                std::fs::remove_file(&worker_path).unwrap();
                // Keep the settings readable while the writer rejects the link count.
                std::fs::hard_link(real, &worker_path).unwrap();
            } else {
                write_settings(&worker_path, &expired).unwrap();
            }
        });
        let qml = r#"
import QtQuick
import com.snitchwatch.shell
QtObject {
    id: root
    property SettingsController sc: SettingsController {}
    property IpResearchModel research: IpResearchModel {}
    property int phase: 0
    property Timer deadline: Timer {
        interval: 20000; running: true
        onTriggered: { console.error("RESEARCH_SETTINGS_TIMEOUT phase=" + root.phase); Qt.quit(); }
    }
    property Timer poll: Timer {
        interval: 10; running: true; repeat: true
        onTriggered: {
            if (root.phase === 0 && sc.preferencesLoaded) {
                if (sc.silentMode !== "allow" || !sc.learningActive || sc.settingsWriteFailed)
                    throw new Error("expected live learning before mutation");
                const enabled = JSON.parse(research.setProviderEnabled("abuseipdb", true));
                if (!enabled.ok) throw new Error("marker write failed");
                root.phase = 1;
            } else if (root.phase === 1) {
                const providers = JSON.parse(research.providersFor(""));
                if (!providers.some(p => p.id === "rdap-org" && p.enabled)) return;
                const result = JSON.parse(research.setProviderEnabled("abuseipdb", false));
                if (result.ok === EXPECT_FAILURE) throw new Error("wrong write outcome");
                root.phase = 2;
            } else if (root.phase === 2 && !sc.learningActive) {
                if (sc.silentMode !== "deny" || sc.settingsWriteFailed !== EXPECT_FAILURE
                        || sc.learningEndsMs !== 0)
                    throw new Error("transaction properties were not published");
                stop(); deadline.stop();
                console.warn("RESEARCH_SETTINGS_DONE"); Qt.quit();
            }
        }
    }
    Component.onCompleted: sc.refreshPreferences()
}
"#
        .replace("EXPECT_FAILURE", if fail_write { "true" } else { "false" });
        let mut engine = QQmlApplicationEngine::new();
        let root_ok = Arc::new(AtomicBool::new(false));
        let seen = root_ok.clone();
        let guard = engine.pin_mut().on_object_created(move |_, object, _| {
            seen.store(!object.is_null(), Ordering::SeqCst);
        });
        let captured = common::capture_stderr(|| {
            engine.pin_mut().load_data(
                &QByteArray::from(qml.as_str()),
                &QUrl::from("qrc:/ip_research_settings_probe.qml"),
            );
            app.pin_mut().exec();
        });
        drop(guard);
        worker.join().unwrap();
        assert!(root_ok.load(Ordering::SeqCst), "{captured}");
        assert!(
            captured.contains("RESEARCH_SETTINGS_DONE"),
            "fail_write={fail_write}: {captured}"
        );
        assert!(!captured.contains("Error:"), "{captured}");
        assert!(
            !captured.contains("RESEARCH_SETTINGS_TIMEOUT"),
            "{captured}"
        );
        let persisted = read_settings(&path);
        assert_eq!(persisted.learning.is_some(), fail_write);
        assert_eq!(
            persisted.silent_mode,
            Some(if fail_write {
                SilentMode::Allow
            } else {
                SilentMode::Deny
            })
        );
    }
}
