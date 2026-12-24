//! The same, at a large font.
use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
mod desktop_program;

const PROBE_URL: &str = "qrc:/connections_list_narrow_probe.qml";

#[test]
fn a_narrow_list_still_names_the_request() {
    common::init_headless_qt_env();
    std::env::remove_var("SNITCHWATCH_DEMO");
    desktop_program::name_a_program_by_desktop_file();
    let mut app = QGuiApplication::new();
    // Half as large again as usual. Grid units stay as they are offscreen, and
    // cannot be set from a probe.
    let mut font = app.as_ref().expect("QGuiApplication").font();
    font.set_pixel_size(20);
    app.as_mut()
        .expect("QGuiApplication")
        .set_application_font(&font);
    let mut engine = QQmlApplicationEngine::new();
    let qml = include_str!("qml/connections_list_narrow.qml");
    let captured = common::capture_stderr(|| {
        let _limit = common::hard_limit(std::time::Duration::from_secs(360));
        engine
            .pin_mut()
            .load_data(&QByteArray::from(qml), &QUrl::from(PROBE_URL));
        app.as_mut().expect("QGuiApplication").exec();
    });
    println!("{captured}");
    let bad: Vec<_> = captured
        .lines()
        .filter(|line| {
            line.contains("NARROW_FAILURE")
                || line.contains("TypeError")
                || line.contains("ReferenceError")
        })
        .collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert!(
        captured.contains("NARROW_DONE"),
        "probe did not finish: {captured}"
    );
}
