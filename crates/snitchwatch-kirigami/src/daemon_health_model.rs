//! Live daemon/kernel readiness status, driven by
//! `ServerMessage::DiagnosticsReport`. Mirrors `tray_controller.rs`'s
//! bridge-feed wiring pattern (confirmed scalar-`qproperty`-based QObject
//! shape — not `rules_model.rs`'s `QAbstractListModel` shape), since this is
//! a fixed four-check summary, not a growing collection.

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt::Threading;
use cxx_qt_lib::QString;
use snitchwatch_bridge::ws_messages::{CheckKind, CheckStatus, DiagnosticCheck, ServerMessage};

/// True if any check in the report is `Failed`.
fn has_problem(checks: &[DiagnosticCheck]) -> bool {
    checks
        .iter()
        .any(|c| matches!(c.status, CheckStatus::Failed { .. }))
}

/// True only when the report says opensnitchd is unreachable (a `Failed`
/// `DaemonReachable` check). Absent or `Unknown` is NOT down: an older bridge
/// that sends no such check keeps showing what the statistics feed reports.
/// The bridge's watchdog pushes a fresh report the moment opensnitchd drops,
/// so this goes true while the bridge link itself stays up.
fn daemon_down(checks: &[DiagnosticCheck]) -> bool {
    checks.iter().any(|c| {
        c.kind == CheckKind::DaemonReachable && matches!(c.status, CheckStatus::Failed { .. })
    })
}

/// Joins every failed check's troubleshooting detail, one per line. Empty
/// string when nothing has failed.
fn troubleshooting_text(checks: &[DiagnosticCheck]) -> String {
    checks
        .iter()
        .filter_map(|c| match &c.status {
            CheckStatus::Failed { detail } => Some(detail.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Fixed sentences returned by [`status_summary`]. The summary goes into
/// `main.qml`'s `Kirigami.InlineMessage`, which renders its text as markup
/// (issue #51), so it must never carry a check's detail: that text comes from
/// the bridge's daemon and kernel probes and belongs in the PlainText
/// troubleshooting label.
const SUMMARY_HEALTHY: &str = "Daemon reachable; firewall checks passed";
const SUMMARY_PENDING: &str = "Waiting for complete daemon health information";
const SUMMARY_PROBLEM: &str = "Daemon or firewall issue reported — see Daemon Health for details";

fn status_summary(checks: &[DiagnosticCheck]) -> String {
    if has_problem(checks) {
        SUMMARY_PROBLEM.to_string()
    } else if [
        CheckKind::DaemonReachable,
        CheckKind::FirewallRunning,
        CheckKind::NftablesSupport,
    ]
    .iter()
    .all(|kind| {
        let mut matching = checks.iter().filter(|c| c.kind == *kind);
        matches!(matching.next(), Some(check) if check.status == CheckStatus::Ok)
            && matching.next().is_none()
    }) {
        SUMMARY_HEALTHY.to_string()
    } else {
        SUMMARY_PENDING.to_string()
    }
}

fn list_load_warning(failures: Option<snitchwatch_bridge::ws_messages::ListFailures>) -> String {
    failures
        .filter(|failure| failure.budget != 0 || failure.other != 0)
        .map_or_else(String::new, |failure| {
            format!(
                "Blocklist files the daemon could not load. Memory budget exceeded: {}. Other load failures: {}. Previous entries may still be active. Check the daemon log for affected lists.",
                failure.budget, failure.other
            )
        })
}

fn report_status(checks: &[DiagnosticCheck], list_warning: &str) -> (bool, String, String) {
    let mut detail = troubleshooting_text(checks);
    if !list_warning.is_empty() {
        if !detail.is_empty() {
            detail.push_str("\n\n");
        }
        detail.push_str(list_warning);
        return (true, SUMMARY_PROBLEM.to_string(), detail);
    }
    (has_problem(checks), status_summary(checks), detail)
}

/// Milliseconds since the first health report was handled: a monotonic stamp
/// for the `snitchwatch_kirigami::health` log lines, so an owner can send log
/// lines instead of catching a few-ms flash by eye.
fn monotonic_ms() -> u128 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis()
}

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        /// Daemon/kernel readiness summary, bound by `DaemonHealthPage.qml`
        /// and the `main.qml` banner.
        #[qobject]
        #[qml_element]
        /// True if any check in the latest report failed.
        #[qproperty(bool, has_problem, cxx_name = "hasProblem")]
        /// True only while the latest report explicitly says opensnitchd is
        /// unreachable; false when reachable, unknown or not yet reported.
        #[qproperty(bool, daemon_down, cxx_name = "daemonDown")]
        /// One-line human-readable summary of overall health.
        #[qproperty(QString, status_summary, cxx_name = "statusSummary")]
        /// Joined troubleshooting detail for every failed check, empty when
        /// healthy.
        #[qproperty(QString, troubleshooting_text, cxx_name = "troubleshootingText")]
        /// Aggregate confined-list load warning, empty without current failures.
        #[qproperty(QString, list_load_warning, cxx_name = "listLoadWarning")]
        /// Q04: `tray_health::MONITOR_NOT_REPORTED`, unless the report
        /// carries opensnitchd's own fallback-to-/proc alert (E3,
        /// `tray_health::monitor_line`).
        #[qproperty(QString, monitor_status, cxx_name = "monitorStatus")]
        type DaemonHealthModel = super::DaemonHealthModelRust;

        /// Apply a JSON-encoded `ServerMessage` — only `DiagnosticsReport`
        /// updates the properties; anything else is ignored.
        #[qinvokable]
        #[cxx_name = "applyServerMessageJson"]
        fn apply_server_message_json(self: Pin<&mut DaemonHealthModel>, json: &QString);

        /// Start the live feed: subscribe to the bridge's outbound stream and
        /// update properties on every `DiagnosticsReport`. No-op when the
        /// bridge isn't running. Called from QML's `Component.onCompleted`.
        #[qinvokable]
        #[cxx_name = "startBridgeFeed"]
        fn start_bridge_feed(self: Pin<&mut DaemonHealthModel>);

        /// Ask the bridge to re-run its diagnostics checks now.
        #[qinvokable]
        fn recheck(self: Pin<&mut DaemonHealthModel>);
    }

    impl cxx_qt::Threading for DaemonHealthModel {}
}

/// Rust-side state for [`qobject::DaemonHealthModel`].
pub struct DaemonHealthModelRust {
    checks: Vec<DiagnosticCheck>,
    has_problem: bool,
    daemon_down: bool,
    status_summary: QString,
    troubleshooting_text: QString,
    list_load_warning: QString,
    monitor_status: QString,
}

impl Default for DaemonHealthModelRust {
    fn default() -> Self {
        Self {
            checks: Vec::new(),
            has_problem: false,
            daemon_down: false,
            status_summary: QString::from(SUMMARY_PENDING),
            troubleshooting_text: QString::default(),
            list_load_warning: QString::default(),
            monitor_status: QString::from(crate::tray_health::MONITOR_NOT_REPORTED),
        }
    }
}

/// Whether the monitor line shown came from a bridge session other than the
/// live one (or none is live): then it must not outlive the switch, even if a
/// new session connected before the queued reset ran.
fn monitor_line_is_stale(live_session: Option<u64>, shown_from: Option<u64>) -> bool {
    match (live_session, shown_from) {
        (None, _) => true,
        (Some(live), Some(shown)) => live != shown,
        (Some(_), None) => false,
    }
}

impl qobject::DaemonHealthModel {
    fn apply_server_message_json(self: Pin<&mut Self>, json: &QString) {
        let text = json.to_string();
        let Ok(ServerMessage::DiagnosticsReport {
            checks,
            process_monitor,
            list_failures,
        }) = serde_json::from_str::<ServerMessage>(&text)
        else {
            return;
        };
        let mut this = self;
        this.as_mut().rust_mut().checks = checks;
        let list_warning = list_load_warning(list_failures);
        this.as_mut().apply_health_status(&list_warning);
        let monitor = crate::tray_health::monitor_line(
            process_monitor.as_ref(),
            crate::tray_controller::local_hh_mm_secs_ago,
        );
        this.set_monitor_status(QString::from(&monitor));
    }

    fn apply_health_status(mut self: Pin<&mut Self>, list_warning: &str) {
        let (problem, summary, detail) = report_status(&self.checks, list_warning);
        let down = daemon_down(&self.checks);
        // Summary strings are fixed sentences (never check detail), so this
        // is safe to log.
        if *self.has_problem() != problem
            || *self.daemon_down() != down
            || self.status_summary().to_string() != summary
        {
            tracing::debug!(
                target: "snitchwatch_kirigami::health",
                t_ms = %monotonic_ms(),
                "health changed: hasProblem {} -> {problem}, daemonDown {} -> {down}, summary {:?} -> {summary:?}",
                self.has_problem(),
                self.daemon_down(),
                self.status_summary().to_string(),
            );
        }
        self.as_mut().set_has_problem(problem);
        self.as_mut().set_daemon_down(down);
        self.as_mut().set_status_summary(QString::from(&summary));
        self.as_mut()
            .set_troubleshooting_text(QString::from(&detail));
        self.set_list_load_warning(QString::from(list_warning));
    }

    fn start_bridge_feed(self: Pin<&mut Self>) {
        let Some(handles) = crate::bridge_runtime::handles() else {
            tracing::warn!("DaemonHealthModel: bridge not running; live feed disabled");
            return;
        };
        let qt_thread = self.qt_thread();
        let session_handles = handles.clone();
        // Which bridge session supplied the current monitor and list evidence.
        let shown_from: std::sync::Arc<std::sync::Mutex<Option<u64>>> = Default::default();
        let feed_shown_from = shown_from.clone();
        crate::bridge_dispatch::spawn_feed_until(
            &handles,
            crate::result_feed::gone(&qt_thread),
            "DaemonHealthModel",
            crate::bridge_dispatch::interests_diagnostics,
            move |connection_id, _msg, json| {
                let session_handles = session_handles.clone();
                let shown_from = feed_shown_from.clone();
                let _ = qt_thread.queue(move |qobject| {
                    if !session_handles.is_current_session(connection_id) {
                        return;
                    }
                    *shown_from.lock().unwrap_or_else(|p| p.into_inner()) = Some(connection_id);
                    qobject.apply_server_message_json(&QString::from(&json));
                });
            },
        );
        // E3 review: a reported /proc fallback belongs to the bridge session
        // that sent it. Once no session is live, show the unreported line
        // again; the next session's snapshot re-sets it. `live_session` is
        // read on the Qt thread, so a reset queued during a disconnect never
        // wipes a line the next session already sent.
        let link_thread = self.qt_thread();
        let link_handles = handles.clone();
        let mut link_rx = crate::bridge_runtime::link_wake::subscribe();
        handles.runtime().spawn(async move {
            while link_rx.changed().await.is_ok() {
                let handles = link_handles.clone();
                let shown_from = shown_from.clone();
                let queued = link_thread.queue(move |mut qobject| {
                    let mut shown = shown_from.lock().unwrap_or_else(|p| p.into_inner());
                    if monitor_line_is_stale(handles.live_session(), *shown) {
                        *shown = None;
                        qobject.as_mut().apply_health_status("");
                        qobject.as_mut().set_monitor_status(QString::from(
                            crate::tray_health::MONITOR_NOT_REPORTED,
                        ));
                    }
                });
                if queued.is_err() {
                    break;
                }
            }
        });
        // The current report arrives in the snapshot the feed asks for.
        // No automatic `RecheckDiagnostics`: the bridge clears its stored
        // daemon alerts before answering one, so opening the GUI would erase
        // a reported firewall or monitor failure. Only "Recheck" sends it.
    }

    fn recheck(self: Pin<&mut Self>) {
        let Some(handles) = crate::bridge_runtime::handles() else {
            tracing::warn!("DaemonHealthModel: bridge not running; recheck ignored");
            return;
        };
        if let Err(error) =
            handles.try_send(snitchwatch_bridge::ws_messages::ClientMessage::RecheckDiagnostics)
        {
            tracing::warn!(error = %error, "DaemonHealthModel: diagnostics recheck ignored");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_load_failures_raise_health_warning_without_claiming_daemon_loss() {
        let failures = snitchwatch_bridge::ws_messages::ListFailures {
            budget: 2,
            other: 1,
        };
        let warning = list_load_warning(Some(failures));
        let (problem, summary, detail) = report_status(&[], &warning);
        assert!(problem);
        assert_eq!(summary, SUMMARY_PROBLEM);
        assert!(detail.contains("budget exceeded: 2"));
        assert!(detail.contains("Other load failures: 1"));
        assert!(!daemon_down(&[]));
        assert_eq!(
            report_status(&[], &list_load_warning(None)),
            (false, SUMMARY_PENDING.to_string(), String::new())
        );
    }

    #[test]
    fn a_monitor_line_from_a_past_session_is_stale() {
        // Not connected: always reset.
        assert!(monitor_line_is_stale(None, Some(1)));
        assert!(monitor_line_is_stale(None, None));
        // A rapid reconnect: session 2 is live but the line came from 1.
        assert!(monitor_line_is_stale(Some(2), Some(1)));
        // The live session supplied the line, or nothing was shown yet.
        assert!(!monitor_line_is_stale(Some(2), Some(2)));
        assert!(!monitor_line_is_stale(Some(2), None));
    }

    fn reachable_check(status: CheckStatus) -> DiagnosticCheck {
        DiagnosticCheck {
            kind: CheckKind::DaemonReachable,
            status,
        }
    }

    #[test]
    fn daemon_down_only_on_an_explicit_failed_daemon_check() {
        assert!(daemon_down(&[reachable_check(CheckStatus::Failed {
            detail: "down".to_string()
        })]));
        assert!(!daemon_down(&[reachable_check(CheckStatus::Ok)]));
        assert!(!daemon_down(&[reachable_check(CheckStatus::Unknown)]));
        assert!(!daemon_down(&[]), "no report is unknown, not down");
        assert!(!daemon_down(&[DiagnosticCheck {
            kind: CheckKind::FirewallRunning,
            status: CheckStatus::Failed {
                detail: "x".to_string()
            },
        }]));
    }

    #[test]
    fn derive_status_summary_ok_when_all_checks_pass() {
        let checks = vec![
            DiagnosticCheck {
                kind: CheckKind::DaemonReachable,
                status: CheckStatus::Ok,
            },
            DiagnosticCheck {
                kind: CheckKind::FirewallRunning,
                status: CheckStatus::Ok,
            },
            DiagnosticCheck {
                kind: CheckKind::EbpfSupport,
                status: CheckStatus::Ok,
            },
            DiagnosticCheck {
                kind: CheckKind::NftablesSupport,
                status: CheckStatus::Ok,
            },
        ];
        assert!(!has_problem(&checks));
        assert_eq!(troubleshooting_text(&checks), "");
        assert_eq!(status_summary(&checks), SUMMARY_HEALTHY);
    }

    #[test]
    fn unreported_monitor_method_allows_healthy_proc_or_ebpf() {
        let checks = [
            (CheckKind::DaemonReachable, CheckStatus::Ok),
            (CheckKind::FirewallRunning, CheckStatus::Ok),
            (CheckKind::NftablesSupport, CheckStatus::Ok),
            (CheckKind::EbpfSupport, CheckStatus::Unknown),
        ]
        .map(|(kind, status)| DiagnosticCheck { kind, status });
        assert!(!has_problem(&checks));
        assert_eq!(status_summary(&checks), SUMMARY_HEALTHY);
        assert!(troubleshooting_text(&checks).is_empty());
    }

    #[test]
    fn incomplete_required_health_stays_pending() {
        assert_eq!(status_summary(&[]), SUMMARY_PENDING);
        for missing in [
            CheckKind::DaemonReachable,
            CheckKind::FirewallRunning,
            CheckKind::NftablesSupport,
        ] {
            let checks = [
                CheckKind::DaemonReachable,
                CheckKind::FirewallRunning,
                CheckKind::NftablesSupport,
            ]
            .map(|kind| DiagnosticCheck {
                kind,
                status: if kind == missing {
                    CheckStatus::Unknown
                } else {
                    CheckStatus::Ok
                },
            });
            assert_eq!(status_summary(&checks), SUMMARY_PENDING);
            assert!(!has_problem(&checks));
        }
    }

    #[test]
    fn duplicate_required_checks_never_report_healthy() {
        for duplicate_kind in [
            CheckKind::DaemonReachable,
            CheckKind::FirewallRunning,
            CheckKind::NftablesSupport,
        ] {
            for duplicate_status in [
                CheckStatus::Unknown,
                CheckStatus::Ok,
                CheckStatus::Failed {
                    detail: "duplicate failed".to_string(),
                },
            ] {
                for insert_first in [false, true] {
                    let expected = if matches!(duplicate_status, CheckStatus::Failed { .. }) {
                        SUMMARY_PROBLEM
                    } else {
                        SUMMARY_PENDING
                    };
                    let mut checks = [
                        CheckKind::DaemonReachable,
                        CheckKind::FirewallRunning,
                        CheckKind::NftablesSupport,
                    ]
                    .map(|kind| DiagnosticCheck {
                        kind,
                        status: CheckStatus::Ok,
                    })
                    .to_vec();
                    let duplicate = DiagnosticCheck {
                        kind: duplicate_kind,
                        status: duplicate_status.clone(),
                    };
                    if insert_first {
                        checks.insert(0, duplicate);
                    } else {
                        checks.push(duplicate);
                    }
                    assert_eq!(status_summary(&checks), expected);
                }
            }
        }
    }

    #[test]
    fn derive_status_summary_flags_failed_check_with_its_detail() {
        let checks = vec![DiagnosticCheck {
            kind: CheckKind::EbpfSupport,
            status: CheckStatus::Failed {
                detail: "process monitor failed".to_string(),
            },
        }];
        assert!(has_problem(&checks));
        assert!(troubleshooting_text(&checks).contains("process monitor failed"));
    }

    #[test]
    fn the_summary_uses_fixed_sentences_whatever_the_details_say() {
        let markup = "<b>bold</b> <img src='https://example.invalid/x.png'> &amp;";
        let failed = |kind| DiagnosticCheck {
            kind,
            status: CheckStatus::Failed {
                detail: markup.to_string(),
            },
        };
        let reports = [
            vec![],
            vec![DiagnosticCheck {
                kind: CheckKind::DaemonReachable,
                status: CheckStatus::Unknown,
            }],
            vec![failed(CheckKind::EbpfSupport)],
            vec![
                failed(CheckKind::DaemonReachable),
                failed(CheckKind::FirewallRunning),
                failed(CheckKind::EbpfSupport),
                failed(CheckKind::NftablesSupport),
            ],
        ];
        for checks in reports {
            let summary = status_summary(&checks);
            assert!(
                summary == SUMMARY_HEALTHY
                    || summary == SUMMARY_PROBLEM
                    || summary == SUMMARY_PENDING,
                "{summary}"
            );
            assert!(
                !summary.contains('<') && !summary.contains("example.invalid"),
                "the summary carries check text: {summary}"
            );
        }
        // The detail still reaches the troubleshooting text.
        assert!(troubleshooting_text(&[failed(CheckKind::EbpfSupport)]).contains(markup));
    }
}
