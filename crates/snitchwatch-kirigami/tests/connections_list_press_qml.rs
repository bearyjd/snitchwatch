//! A press on the Connections list answers only what was drawn when it began.
use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
#[path = "../src/key_repeat_test.rs"]
mod key_repeat;

const PROBE_URL: &str = "qrc:/connections_list_press_probe.qml";

#[test]
fn a_press_answers_only_what_was_drawn() {
    common::init_headless_qt_env();
    std::env::remove_var("SNITCHWATCH_DEMO");
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    assert!(key_repeat::ffi::install_auto_repeat_keys());
    let qml = include_str!("qml/connections_list_press.qml");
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
            line.contains("PRESS_FAILURE")
                || line.contains("TypeError")
                || line.contains("ReferenceError")
        })
        .collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert!(
        captured.contains("PRESS_DONE"),
        "probe did not finish: {captured}"
    );
}
