//! Exploratory smoke test with one Qt application on the process main thread.
use cxx_qt_lib::{QByteArray, QQmlApplicationEngine, QUrl};
use snitchwatch_kirigami::{application, gui_lag};
use std::time::Duration;

#[allow(dead_code)]
mod common;

fn main() {
    if std::env::var_os("SNITCHWATCH_TEST_GUI_LAG_SMOKE").as_deref() != Some("1".as_ref()) {
        println!("GUI lag QML smoke skipped (set SNITCHWATCH_TEST_GUI_LAG_SMOKE=1)");
        return;
    }
    common::init_headless_qt_env();
    // Bound the run even when QML fails to load or never reaches Qt.quit().
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(15));
        eprintln!("GUI lag smoke test timed out");
        std::process::exit(1);
    });

    let mut app = application::new();
    let mut engine = QQmlApplicationEngine::new();
    let qml = r#"
import QtQuick

Item {
    Timer {
        interval: 150
        running: true
        onTriggered: {
            const until = Date.now() + 600;
            while (Date.now() < until) {}
            quitTimer.start();
        }
    }
    Timer {
        id: quitTimer
        interval: 200
        onTriggered: Qt.quit()
    }
}
"#;
    engine.as_mut().expect("QML engine").load_data(
        &QByteArray::from(qml),
        &QUrl::from("file:///gui_lag_probe.qml"),
    );

    let mut app = app.as_mut().expect("QApplication");
    application::start_gui_lag_timer(app.as_mut());
    assert_eq!(app.exec(), 0);

    let snapshot = gui_lag::snapshot();
    assert_eq!(snapshot.stall_buckets, [0, 1, 0, 0, 0], "{snapshot:?}");
    assert_eq!(snapshot.stalls_since_start, 1);
    assert_eq!(snapshot.stalls_last_ten_minutes, 1);
    println!("GUI lag QML smoke PASS");
}
