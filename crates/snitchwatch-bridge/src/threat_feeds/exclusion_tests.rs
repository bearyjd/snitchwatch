//! Findings stay local: they are in the bridge's memory and the one GUI
//! connection that asks, and in no export, diagnostics or support output.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ring::hmac;

use crate::analysis_export::{build, capture, ExportControl, ExportFilters};
use crate::threat_feeds::service::ThreatFeeds;
use crate::threat_feeds::test_support::{row, FakeFetcher};

const CANARY_IP: &str = "50.16.16.211";

fn control() -> ExportControl {
    ExportControl {
        deadline: Instant::now() + Duration::from_secs(30),
        cancelled: Arc::new(AtomicBool::new(false)),
    }
}

/// A live finding for the canary address, and the connection row the same
/// traffic leaves in the cache the export is read from.
#[tokio::test]
async fn the_analysis_export_carries_no_trace_of_a_finding() {
    let threat = ThreatFeeds::new(FakeFetcher::healthy(), None);
    threat.enable().await.unwrap();
    threat.tick().await;
    let mut seen = row(CANARY_IP);
    seen.started_at_ms = 1_700_000_000_000;
    threat.observe(&seen);
    assert_eq!(threat.findings().len(), 1, "the finding exists");

    let snapshot = capture(std::slice::from_ref(&seen), 1_700_000_001_000, &control()).unwrap();
    let key = hmac::Key::new(hmac::HMAC_SHA256, &[7; 32]);
    let document = build(&snapshot, &ExportFilters::default(), &key, &control()).unwrap();
    let text = serde_json::to_string(&document).unwrap().to_lowercase();
    assert!(
        text.contains("\"groups\""),
        "the export has its groups: {text}"
    );
    for needle in [
        CANARY_IP,
        "feodo",
        "spamhaus",
        "abuse.ch",
        "threat",
        "ipblocklist",
        "matchedentry",
        "feedname",
        "listupdated",
    ] {
        assert!(
            !text.contains(&needle.to_lowercase()),
            "the export mentions {needle:?}: {text}"
        );
    }
}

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
    ];
    let mut files = Vec::new();
    for root in &roots {
        collect(root, &mut files);
    }
    assert!(
        files.len() >= 10,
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
