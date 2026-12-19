//! Q01: the Host Firewall page by keyboard and screen reader, with REAL key
//! events (QtTest), never by calling handlers.
//!   * the exact Tab itinerary, as the names a screen reader says, of every
//!     state of the page: no data yet, Live with zones, Saved, and the review
//!     dialog of a change;
//!   * every shown interactive control is named (the shared guard,
//!     `tests/support/a11y_guard.qmlpart`, Qt's accessibility layer on): the
//!     zone cards, the scope choice, the editor's combo boxes and its field;
//!   * a zone card is chosen by a fresh Space press;
//!   * the review dialog traps Tab, closes on Escape and gives focus back.
//!
//! Nothing here contacts firewalld: the controller has no bridge session.
//! Run headless with `QT_QPA_PLATFORM=offscreen QT_QUICK_CONTROLS_STYLE=Basic`.
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

#[path = "../src/accessibility_test.rs"]
mod accessibility;
mod common;
#[path = "../src/key_repeat_test.rs"]
mod key_repeat;
#[path = "support/probe_runner.rs"]
mod probe_runner;

const PROBE_URL: &str = "qrc:/host_firewall_keyboard_probe.qml";
const DONE_MARKER: &str = "HOST_FIREWALL_KEYBOARD_PROBE_DONE";

const QML: &str = include_str!("probes/host_firewall_keyboard_probe.qml");

#[test]
fn the_host_firewall_page_works_by_keyboard_and_names_every_control() {
    probe_runner::run(QML, PROBE_URL, DONE_MARKER);
}
