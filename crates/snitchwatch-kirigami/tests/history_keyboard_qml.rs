//! Q01: the Connection History page by keyboard and screen reader, with REAL
//! key events (QtTest), never by calling handlers.
//!   * the exact Tab itinerary, as the names a screen reader says, of every
//!     state of the page: no history on this bridge, recording off, recording
//!     on, with recorded events (and with one selected), the consent dialog and
//!     the delete dialog;
//!   * every shown interactive control is named (the shared guard,
//!     `tests/support/a11y_guard.qmlpart`, Qt's accessibility layer on): the
//!     filters and each event row (an icon-less button whose label is its
//!     content item) carry an explicit `Accessible.name`;
//!   * an event row is opened by one fresh Space press and by nothing else (not
//!     a held key's auto-repeat); the consent dialog's Escape returns focus to
//!     where it came from; the disclosure text is named.
//!
//! Nothing here reaches a bridge: the controller has no session, so its
//! requests are dropped. Run headless with
//! `QT_QPA_PLATFORM=offscreen QT_QUICK_CONTROLS_STYLE=Basic`.
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

#[path = "../src/accessibility_test.rs"]
mod accessibility;
mod common;
#[path = "../src/key_repeat_test.rs"]
mod key_repeat;
#[path = "support/probe_runner.rs"]
mod probe_runner;

const PROBE_URL: &str = "qrc:/history_keyboard_probe.qml";
const DONE_MARKER: &str = "HISTORY_KEYBOARD_PROBE_DONE";

const QML: &str = include_str!("probes/history_keyboard_probe.qml");

#[test]
fn the_history_page_works_by_keyboard_and_names_every_control() {
    let config = tempfile::tempdir().unwrap();
    std::env::set_var("XDG_CONFIG_HOME", config.path());
    probe_runner::run(QML, PROBE_URL, DONE_MARKER);
}
