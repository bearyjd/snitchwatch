use snitchwatch_bridge::log_ring::LogRing;
use tracing::{Event, Subscriber};
use tracing_subscriber::{layer::Context, Layer};

struct Capture(LogRing);

impl<S: Subscriber> Layer<S> for Capture {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        self.0.record(event);
    }
}

#[test]
fn bounded_ring_records_only_marked_events_and_safe_values() {
    use tracing::{info, warn};
    use tracing_subscriber::prelude::*;

    let buffer = LogRing::new();
    let subscriber = tracing_subscriber::registry().with(Capture(buffer.clone()));
    tracing::subscriber::with_default(subscriber, || {
        warn!(target: "snitchwatch_bridge_cli::log_ring_test", "unmarked {}", "CANARY");
        info!(target: "snitchwatch_bridge_cli::log_ring_test", ring = false, "disabled");
        info!(target: "snitchwatch_bridge_cli::log_ring_test", ring = true, corr = "b-3-1", conn = 3u64, notif = -5i64,
            ok = true, row = "alice", kind = "/home/CANARYUSER/x",
            error_kind = "canary.example.invalid", extra = "secret",
            missed = ?7, "safe message");
        tracing::event!(target: "snitchwatch_bridge_cli::log_ring_test", tracing::Level::INFO, ring = true,
            message = "The bridge reviewed a daemon reply. The bridge reviewed a daemon reply. The bridge reviewed a daemon reply. The bridge reviewed a daemon reply. The bridge reviewed a daemon reply. The bridge reviewed a daemon reply. The notification had expired.");
    });
    let entries = buffer.snapshot();
    assert_eq!(entries.len(), 2);
    let first = &entries[0];
    assert_eq!(first.message, "safe message");
    assert_eq!(
        serde_json::to_value(&first.fields).unwrap(),
        serde_json::json!({
            "corr": "b-3-1", "conn": 3, "notif": -5, "ok": true, "row": "alice",
        })
    );
    assert!(first.file.ends_with("tests/log_ring.rs"));
    assert!(first.line > 0);
    assert_eq!(entries[1].message.chars().count(), 200);

    let subscriber = tracing_subscriber::registry().with(Capture(buffer.clone()));
    tracing::subscriber::with_default(subscriber, || {
        for notif in 0..501 {
            info!(target: "snitchwatch_bridge_cli::log_ring_test", ring = true, notif, "bounded");
        }
    });
    let entries = buffer.snapshot();
    assert_eq!(entries.len(), 500);
    assert_eq!(entries[0].fields["notif"], 1);
    assert_eq!(entries[499].fields["notif"], 500);
}

#[test]
fn init_records_marked_events_even_when_stderr_is_off() {
    const CHILD: &str = "SNITCHWATCH_RING_LAYER_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        snitchwatch_bridge_cli::logging::init();
        tracing::info!(target: "snitchwatch_bridge_cli::log_ring_test", ring = true,
            notif = 42u64, "marked startup test");
        let entries = LogRing::global().snapshot();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].fields["notif"], 42);
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "init_records_marked_events_even_when_stderr_is_off",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(!stdout.contains("marked startup test") && !stderr.contains("marked startup test"));
}
