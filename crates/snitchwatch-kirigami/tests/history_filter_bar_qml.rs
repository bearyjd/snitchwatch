//! H03-3c: the History filter bar, range control and status line, driven the
//! way the page does it (properties set on the controller, controls changed,
//! the bar's `searchRequested` / `olderRequested` signals observed). The
//! probe is `probes/history_filter_bar_probe.qml`; it checks, in one window
//! (a process has one QGuiApplication):
//!   * the capability gate: without `historyFilterV1` the page keeps today's
//!     fields and says why the new ones are absent; with it the old fields are
//!     gone and the bar is shown;
//!   * the chips and problem chips as the controller publishes them, the
//!     "contains" and "case-insensitive for A-Z" wording, the status line,
//!     the zero-match "Search older" action and the gap note;
//!   * the Add filter row's quoting and refusals, and Clear filter;
//!   * the range presets and every custom-range problem.
//!
//! No bridge: the controller has no session, so `searchJson` is set by hand to
//! the shape `history_search::Search::to_json` produces. Run headless with
//! `QT_QPA_PLATFORM=offscreen QT_QUICK_CONTROLS_STYLE=Basic`.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

const QML: &str = include_str!("probes/history_filter_bar_probe.qml");

#[test]
fn the_filter_bar_range_and_status_line_follow_the_controller() {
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
        if let Some(engine) = engine.as_mut() {
            engine.load_data(
                &QByteArray::from(QML),
                &QUrl::from("qrc:/history_filter_bar_probe.qml"),
            );
        }
        if loaded.load(Ordering::SeqCst) {
            if let Some(app) = app.as_mut() {
                app.exec();
            }
        }
    });
    drop(guard);

    assert!(loaded.load(Ordering::SeqCst), "{captured}");
    assert!(captured.contains("FILTER_BAR_COMPLETE"), "{captured}");
    assert!(!captured.contains("FILTER_BAR_FAILED"), "{captured}");
    assert!(!captured.contains("TypeError"), "{captured}");
    assert!(!captured.contains("ReferenceError"), "{captured}");
    assert!(!captured.contains("Binding loop detected"), "{captured}");
}
