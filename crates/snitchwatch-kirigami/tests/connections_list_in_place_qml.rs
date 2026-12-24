//! Live flushes leave the production Connections list where the user has it.
use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;

const PROBE_URL: &str = "qrc:/connections_list_in_place_probe.qml";

#[test]
fn live_flushes_keep_the_reader_in_place() {
    common::init_headless_qt_env();
    std::env::remove_var("SNITCHWATCH_DEMO");
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let qml = include_str!("qml/connections_list_in_place.qml");
    let captured = common::capture_stderr(|| {
        engine
            .pin_mut()
            .load_data(&QByteArray::from(qml), &QUrl::from(PROBE_URL));
        app.as_mut().expect("QGuiApplication").exec();
    });
    println!("{captured}");
    let bad: Vec<_> = captured
        .lines()
        .filter(|line| {
            line.contains("IN_PLACE_FAILURE")
                || line.contains("TypeError")
                || line.contains("ReferenceError")
        })
        .collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert!(
        captured.contains("IN_PLACE_DONE"),
        "probe did not finish: {captured}"
    );
}
