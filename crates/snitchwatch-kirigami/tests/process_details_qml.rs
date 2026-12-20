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
fn process_details_show_plain_text_and_require_consent() {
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
        engine.as_mut().unwrap().load_data(
            &QByteArray::from(include_str!("probes/process_details_probe.qml")),
            &QUrl::from("qrc:/process_details_probe.qml"),
        );
        if loaded.load(Ordering::SeqCst) {
            app.as_mut().unwrap().exec();
        }
    });
    drop(guard);
    assert!(loaded.load(Ordering::SeqCst), "{captured}");
    assert!(captured.contains("PROCESS_DETAILS_COMPLETE"), "{captured}");
    for unexpected in [
        "PROCESS_DETAILS_FAILED",
        "TypeError",
        "ReferenceError",
        "Binding loop detected",
        "Unable to assign",
    ] {
        assert!(!captured.contains(unexpected), "{captured}");
    }
}
