//! A header's title at another font, at widths in small steps across the
//! places its layout switches. `SWEEP_FONT`, `SWEEP_PX` and `SWEEP_STEP`
//! sweep other fonts and sizes by hand.
use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QString, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
mod desktop_program;

const PROBE_URL: &str = "qrc:/connections_list_fonts_probe.qml";

fn setting(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

#[test]
fn a_header_never_cuts_the_host_beside_anything() {
    common::init_headless_qt_env();
    std::env::remove_var("SNITCHWATCH_DEMO");
    desktop_program::name_a_program_by_desktop_file();
    let mut app = QGuiApplication::new();
    // A wide face, so the switches fall elsewhere than in the other probes;
    // then one far larger than the grid units.
    for px in setting("SWEEP_PX", "17,30").split(',') {
        sweep(&mut app, px.parse().expect("SWEEP_PX"));
    }
}

fn sweep(app: &mut cxx::UniquePtr<QGuiApplication>, px: i32) {
    let mut font = app.as_ref().expect("QGuiApplication").font();
    font.set_family(&QString::from(&setting("SWEEP_FONT", "monospace")));
    font.set_pixel_size(px);
    app.as_mut()
        .expect("QGuiApplication")
        .set_application_font(&font);
    let mut engine = QQmlApplicationEngine::new();
    let qml = include_str!("qml/connections_list_fonts.qml")
        .replace("SWEEP_STEP", &setting("SWEEP_STEP", "12"))
        .replace("SWEEP_LAST", &setting("SWEEP_LAST", "1240"));
    // A finer sweep than the committed one takes longer: raise SWEEP_LIMIT.
    let limit = setting("SWEEP_LIMIT", "360").parse().expect("SWEEP_LIMIT");
    let captured = common::capture_stderr(|| {
        let _limit = common::hard_limit(std::time::Duration::from_secs(limit));
        engine
            .pin_mut()
            .load_data(&QByteArray::from(qml.as_str()), &QUrl::from(PROBE_URL));
        app.as_mut().expect("QGuiApplication").exec();
    });
    println!("{px} px: {captured}");
    let bad: Vec<_> = captured
        .lines()
        .filter(|line| {
            line.contains("SWEEP_FAILURE")
                || line.contains("Binding loop")
                || line.contains("TypeError")
                || line.contains("ReferenceError")
        })
        .collect();
    assert!(bad.is_empty(), "{px} px\n{}", bad.join("\n"));
    assert!(
        captured.contains("SWEEP_DONE"),
        "probe did not finish: {captured}"
    );
}
