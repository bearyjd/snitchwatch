//! Findings stay local: they are in the bridge's memory and the one GUI
//! connection that asks, and in no export, diagnostics or support output.
//!
//! The guard below is structural: it reads the sources of everything that
//! builds an export, a diagnostics snapshot, a crash log or a support text,
//! and fails if any names the threat feed service. (A behavioural test that
//! built an export next to a live finding was removed: it handed the export
//! no route to the service, so it could not fail.)

/// Structural guard: the code that builds exports and diagnostics never
/// names the threat feed service, so no later edit can start including its
/// findings by accident without this failing and being reviewed.
#[test]
fn export_diagnostics_and_support_code_never_reference_threat_feeds() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let roots = [
        manifest.join("src/analysis_export"),
        manifest.join("src/diagnostics"),
        manifest.join("../snitchwatch-bridge-cli/src/analysis_export"),
        manifest.join("../snitchwatch-bridge-cli/src/analysis_export.rs"),
        manifest.join("../snitchwatch-kirigami/src/analysis_export"),
        manifest.join("../snitchwatch-kirigami/src/analysis_export_controller"),
        manifest.join("../snitchwatch-kirigami/src/analysis_export_controller.rs"),
        manifest.join("../snitchwatch-kirigami/qml/AnalysisExportSheet.qml"),
        manifest.join("../snitchwatch-kirigami/qml/DiagnosticsPage.qml"),
        manifest.join("../snitchwatch-kirigami/qml/AboutPage.qml"),
        // What the GUI copies or writes for support: crash logs, the panic
        // hook, the About text, the daemon health text.
        manifest.join("../snitchwatch-kirigami/src/crash_log.rs"),
        manifest.join("../snitchwatch-kirigami/src/panic_hook.rs"),
        manifest.join("../snitchwatch-kirigami/src/about.rs"),
        manifest.join("../snitchwatch-kirigami/src/about_model.rs"),
        manifest.join("../snitchwatch-kirigami/src/daemon_health_model.rs"),
        manifest.join("../snitchwatch-bridge-cli/src/logging.rs"),
        manifest.join("../snitchwatch-bridge-cli/src/logging"),
    ];
    let mut files = Vec::new();
    for root in &roots {
        collect(root, &mut files);
    }
    assert!(
        files.len() >= 16,
        "the guard found too few files: {files:?}"
    );
    for file in files {
        let text = std::fs::read_to_string(&file)
            .unwrap_or_default()
            .to_lowercase();
        for needle in [
            "threat_feeds",
            "threatfeeds",
            "threat feed",
            "threatfinding",
        ] {
            assert!(
                !text.contains(needle),
                "{} mentions {needle}: findings must stay out of exports and support output",
                file.display()
            );
        }
    }
}

fn collect(path: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if meta.is_file() {
        out.push(path.to_owned());
    } else if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            collect(&entry.path(), out);
        }
    }
}
