//! A seeded random run: the model's signals alone must reproduce the model.
use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;

const PROBE_URL: &str = "qrc:/connections_list_random_probe.qml";

#[test]
fn signals_replayed_on_a_shadow_list_match_the_model() {
    common::init_headless_qt_env();
    std::env::remove_var("SNITCHWATCH_DEMO");
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let qml = include_str!("qml/connections_list_random.qml");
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
            line.contains("LIST_RANDOM_FAILURE")
                || line.contains("TypeError")
                || line.contains("ReferenceError")
        })
        .collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert!(
        captured.contains("LIST_RANDOM_DONE"),
        "probe did not finish: {captured}"
    );
}
