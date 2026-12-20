//! Profile audit's capability, controls, and accessibility in a headless panel.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

#[test]
fn profile_audit_panel_is_collapsed_and_confirms_mutations() {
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
    let output = capture_stderr(|| {
        if let Some(engine) = engine.as_mut() {
            engine.load_data(
                &QByteArray::from(include_str!("probes/profile_audit_probe.qml")),
                &QUrl::from("qrc:/profile_audit_probe.qml"),
            );
        }
        if loaded.load(Ordering::SeqCst) {
            app.as_mut().unwrap().exec();
        }
    });
    drop(guard);
    assert!(loaded.load(Ordering::SeqCst), "{output}");
    assert!(output.contains("PROFILE_AUDIT_COMPLETE"), "{output}");
    for problem in [
        "PROFILE_AUDIT_FAILED",
        "TypeError",
        "ReferenceError",
        "Binding loop detected",
    ] {
        assert!(!output.contains(problem), "{output}");
    }
}
