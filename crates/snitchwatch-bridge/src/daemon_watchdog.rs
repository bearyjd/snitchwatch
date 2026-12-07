//! Daemon-down detection off [`DaemonLiveness`]'s reachability signal.
//!
//! opensnitchd's own poller (`vendor/opensnitch/daemon/ui/client.go`'s
//! `poller()` loop) only sends `Ping` when it has new stats events to
//! report (`daemon/statistics/stats.go:266`) — a read-only fact confirmed
//! from the vendored submodule, not something this repo controls. An idle
//! daemon therefore stays connected but silent, so `grpc_server.rs`'s
//! `DaemonLiveness` tracks *any* inbound gRPC activity plus the long-lived
//! `Notifications` stream's open/closed state; this module polls that for
//! staleness and records it in the cache, whose derived tray state then shows
//! `TrayState::DaemonDown` through every resync until recovery (issue #58),
//! and then whatever the pending rows and the pause call for.

use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use tokio::sync::{broadcast, Mutex as TokioMutex};

use crate::cache::connections::ConnectionCache;
use crate::daemon_liveness::{DaemonLiveness, Reachability};
use crate::history::{capture::Capture, control::CaptureSlot};
use crate::tray_state::TrayStatePublisher;

/// 10x the ~1s ping cadence observed in `vendor/opensnitch/daemon/ui/client.go`
/// — generous enough to absorb a dropped ping or scheduling jitter without
/// false-positiving, tight enough to notice a real outage quickly. An
/// assumption documented here, not a measured SLA.
pub const DAEMON_DOWN_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) const WATCHDOG_TICK: Duration = Duration::from_secs(2);

/// Poll `liveness` every [`WATCHDOG_TICK`] and keep the tray's `DaemonDown`
/// state in sync with it. Runs until the task is dropped/aborted by its
/// caller (mirrors `ws_server`/`grpc` serve tasks' own lifetime — owned by
/// `snitchwatch-bridge-cli::run`'s `RunningBridge`, not self-terminating).
pub async fn run(
    liveness: DaemonLiveness,
    tray_pub: Arc<TrayStatePublisher>,
    cache: Arc<TokioMutex<ConnectionCache>>,
    diagnostics_ctx: Arc<crate::diagnostics::DiagnosticsCtx>,
    broadcast_tx: broadcast::Sender<crate::ws_messages::ServerMessage>,
) {
    run_with_history(
        liveness,
        tray_pub,
        cache,
        diagnostics_ctx,
        broadcast_tx,
        None::<crate::history::control::CaptureSlot>,
    )
    .await;
}

/// [`run`], also telling connection history about each down and up edge
/// (its `daemon-disconnected` gaps).
pub async fn run_with_history(
    liveness: DaemonLiveness,
    tray_pub: Arc<TrayStatePublisher>,
    cache: Arc<TokioMutex<ConnectionCache>>,
    diagnostics_ctx: Arc<crate::diagnostics::DiagnosticsCtx>,
    broadcast_tx: broadcast::Sender<crate::ws_messages::ServerMessage>,
    recorder: Option<impl Into<crate::history::control::CaptureSlot>>,
) {
    run_with_history_timing(
        liveness,
        tray_pub,
        cache,
        diagnostics_ctx,
        broadcast_tx,
        recorder,
        (WATCHDOG_TICK, DAEMON_DOWN_TIMEOUT),
    )
    .await;
}

/// [`run_with_history`] with its poll interval and down timeout given, for
/// tests that need a real clock to run out quickly.
pub(crate) async fn run_with_history_timing(
    liveness: DaemonLiveness,
    tray_pub: Arc<TrayStatePublisher>,
    cache: Arc<TokioMutex<ConnectionCache>>,
    diagnostics_ctx: Arc<crate::diagnostics::DiagnosticsCtx>,
    broadcast_tx: broadcast::Sender<crate::ws_messages::ServerMessage>,
    recorder: Option<impl Into<crate::history::control::CaptureSlot>>,
    (tick, timeout): (Duration, Duration),
) {
    let mut history = recorder.map(|slot| HistoryWatchdog::new(slot.into()));
    let mut interval = tokio::time::interval(tick);
    let mut was_down = false;
    loop {
        interval.tick().await;

        let sampled_at = Instant::now();
        let reachability = liveness.reachability(sampled_at, timeout);
        let down_now = reachability == Reachability::Down;

        // Connection history's `daemon-disconnected` gap: open at the down
        // edge, closed at recovery. In memory only; the writer commits it.
        if let Some(history) = &mut history {
            history.observe(reachability, || liveness.is_down(sampled_at, timeout));
        }
        if down_now && !was_down {
            {
                let mut cache = cache.lock().await;
                cache.set_daemon_down(true);
                tray_pub.set(cache.tray_state());
            }
            // The last-known firewall status came from opensnitchd itself;
            // now that the daemon is unreachable it's stale, not current —
            // clear it so `report()` doesn't claim the firewall is still
            // running while the daemon is down.
            diagnostics_ctx.reset_firewall_status_unknown();
            // Same for a reported eBPF-to-/proc fallback (E3): the next
            // daemon start re-alerts if it is still true. Scoped to the
            // sampled outage: a replacement daemon's alert that landed while
            // this task awaited the cache lock is kept.
            diagnostics_ctx.clear_monitor_fallback_recorded_before(sampled_at);
            let _ = diagnostics_ctx.publish(&broadcast_tx);
        } else if !down_now && was_down {
            // Recovered — show what the cache actually holds, not a
            // hardcoded Idle (there may be pending rows queued up from
            // before the outage, or new ones that arrived while "down").
            {
                let mut cache = cache.lock().await;
                cache.set_daemon_down(false);
                tray_pub.set(cache.tray_state());
            }
            let _ = diagnostics_ctx.publish(&broadcast_tx);
        }
        was_down = down_now;
    }
}

struct HistoryWatchdog {
    slot: CaptureSlot,
    /// An outage can open a gap after the watchdog has seen real activity.
    seen_up: bool,
    /// The capture that accepted the down edge for the current outage.
    down_capture: Weak<Capture>,
}

impl HistoryWatchdog {
    fn new(slot: CaptureSlot) -> Self {
        Self {
            slot,
            seen_up: false,
            down_capture: Weak::new(),
        }
    }

    fn observe(&mut self, reachability: Reachability, still_down: impl FnOnce() -> bool) {
        if reachability != Reachability::Down {
            self.seen_up |= reachability == Reachability::Up;
            let previous = std::mem::take(&mut self.down_capture);
            if let Some(capture) = previous.upgrade() {
                if self
                    .slot
                    .get()
                    .is_some_and(|current| Arc::ptr_eq(&capture, &current))
                {
                    capture.daemon_up();
                }
            }
        } else if self.seen_up {
            let Some(capture) = self.slot.get() else {
                return;
            };
            let current = Arc::downgrade(&capture);
            if !current.ptr_eq(&self.down_capture) && capture.daemon_down_if(still_down) {
                self.down_capture = current;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::pins::PinRegistry;
    use crate::tray_state::TrayState;
    use std::sync::Mutex as StdMutex;

    #[test]
    fn a_completed_ping_invalidates_a_down_sample_and_the_next_down_can_open() {
        let capture = Arc::new(Capture::new_unstarted_for_test(
            Arc::new(PinRegistry::new()),
            crate::history::control_support::config(),
        ));
        let mut history = HistoryWatchdog::new(capture.clone().into());
        let sampled_at = Instant::now();
        let timeout = DAEMON_DOWN_TIMEOUT;
        let liveness = DaemonLiveness::new_stale_for_test(sampled_at, timeout + WATCHDOG_TICK);
        let up_at = sampled_at - WATCHDOG_TICK * 2;
        history.observe(liveness.reachability(up_at, timeout), || unreachable!());
        let sampled = liveness.reachability(sampled_at, timeout);
        assert!(sampled == Reachability::Down);

        liveness.touch();
        capture.begin_ping(Default::default(), 0).finish();
        history.observe(sampled, || liveness.is_down(sampled_at, timeout));
        assert!(!capture.daemon_gap_open_for_test());

        let next_down_at = Instant::now() + timeout + WATCHDOG_TICK;
        history.observe(liveness.reachability(next_down_at, timeout), || {
            liveness.is_down(next_down_at, timeout)
        });
        assert!(capture.daemon_gap_open_for_test());
    }

    #[test]
    fn enabling_history_during_an_observed_outage_signals_the_new_capture() {
        use crate::history::control::{ControlGate, Limits};
        use crate::history::test_support::{state_dir, tempdir};

        let root = tempdir();
        let state = state_dir(&root);
        let gate = ControlGate::start(crate::history::Mode::User, Some(&state), Limits::default());
        let slot = gate.slot();
        assert!(slot.get().is_none());
        let mut history = HistoryWatchdog::new(slot.clone());
        history.observe(Reachability::Up, || unreachable!());
        history.observe(Reachability::Down, || unreachable!());

        gate.enable(crate::history::control_support::consent())
            .unwrap();
        let capture = slot.get().unwrap();
        assert!(!capture.daemon_gap_open_for_test());
        history.observe(Reachability::Down, || true);
        assert!(capture.daemon_gap_open_for_test());
    }

    #[tokio::test(start_paused = true)]
    async fn watchdog_reports_down_then_recovers_to_cache_state() {
        let liveness = DaemonLiveness::new();
        let tray_pub = Arc::new(TrayStatePublisher::new());
        let cache = Arc::new(TokioMutex::new(ConnectionCache::with_tray_publisher(
            64,
            tray_pub.clone(),
        )));
        let mut rx = tray_pub.subscribe();

        let (broadcast_tx, _) = tokio::sync::broadcast::channel(16);
        let firewall_status = Arc::new(StdMutex::new(None));
        let probe: Arc<dyn crate::diagnostics::kernel_probe::KernelProbe> =
            Arc::new(crate::diagnostics::kernel_probe::testing::FakeKernelProbe::all_ok());
        let diagnostics_ctx = Arc::new(crate::diagnostics::DiagnosticsCtx::new(
            liveness.clone(),
            firewall_status,
            probe,
            Arc::new(crate::daemon_alerts::DaemonAlertStore::new()),
        ));

        let watchdog = tokio::spawn(run(
            liveness.clone(),
            tray_pub.clone(),
            cache.clone(),
            diagnostics_ctx,
            broadcast_tx,
        ));

        // No activity arrives; advance past the timeout.
        tokio::time::advance(DAEMON_DOWN_TIMEOUT + Duration::from_secs(1)).await;
        rx.changed().await.unwrap();
        assert_eq!(*rx.borrow(), TrayState::DaemonDown);

        // Activity resumes.
        liveness.touch();
        tokio::time::advance(WATCHDOG_TICK * 2).await;
        rx.changed().await.unwrap();
        assert_eq!(*rx.borrow(), TrayState::Idle);

        watchdog.abort();
    }

    /// E3 review: a fallback reported by the daemon before it went down is
    /// forgotten, so a restarted daemon is never described by the old alert.
    #[tokio::test(start_paused = true)]
    async fn daemon_down_forgets_the_monitor_fallback() {
        let liveness = DaemonLiveness::new();
        let tray_pub = Arc::new(TrayStatePublisher::new());
        let cache = Arc::new(TokioMutex::new(ConnectionCache::with_tray_publisher(
            64,
            tray_pub.clone(),
        )));
        let (broadcast_tx, mut reports) = tokio::sync::broadcast::channel(16);
        let store = Arc::new(crate::daemon_alerts::DaemonAlertStore::new());
        store.record(
            snitchwatch_proto::protocol::alert::What::Generic,
            snitchwatch_proto::protocol::alert::Type::Warning as i32,
            "[eBPF] Error loading opensnitch.o: x".to_string(),
        );
        let diagnostics_ctx = Arc::new(crate::diagnostics::DiagnosticsCtx::new(
            liveness.clone(),
            Arc::new(StdMutex::new(None)),
            Arc::new(crate::diagnostics::kernel_probe::testing::FakeKernelProbe::all_ok()),
            store,
        ));
        assert!(diagnostics_ctx.process_monitor().is_some());
        let watchdog = tokio::spawn(run(
            liveness.clone(),
            tray_pub,
            cache,
            diagnostics_ctx.clone(),
            broadcast_tx,
        ));

        tokio::time::advance(DAEMON_DOWN_TIMEOUT + Duration::from_secs(1)).await;
        let down = reports.recv().await.unwrap();
        let crate::ws_messages::ServerMessage::DiagnosticsReport {
            process_monitor, ..
        } = down
        else {
            panic!("expected DiagnosticsReport");
        };
        assert_eq!(process_monitor, None);

        liveness.touch();
        tokio::time::advance(WATCHDOG_TICK * 2).await;
        let up = reports.recv().await.unwrap();
        let crate::ws_messages::ServerMessage::DiagnosticsReport {
            process_monitor, ..
        } = up
        else {
            panic!("expected DiagnosticsReport");
        };
        assert_eq!(
            process_monitor, None,
            "the old fallback came back after recovery"
        );
        watchdog.abort();
    }

    /// E3 round 4: the watchdog samples the outage, then awaits the cache
    /// lock; a fallback a replacement daemon records in that gap survives.
    #[tokio::test]
    async fn down_transition_keeps_a_fallback_recorded_after_the_sample() {
        let liveness = DaemonLiveness::new_stale_for_test(
            Instant::now(),
            DAEMON_DOWN_TIMEOUT + Duration::from_secs(1),
        );
        let tray_pub = Arc::new(TrayStatePublisher::new());
        let cache = Arc::new(TokioMutex::new(ConnectionCache::new(64)));
        let (broadcast_tx, mut reports) = tokio::sync::broadcast::channel(16);
        let store = Arc::new(crate::daemon_alerts::DaemonAlertStore::new());
        let diagnostics_ctx = Arc::new(crate::diagnostics::DiagnosticsCtx::new(
            liveness.clone(),
            Arc::new(StdMutex::new(None)),
            Arc::new(crate::diagnostics::kernel_probe::testing::FakeKernelProbe::all_ok()),
            store.clone(),
        ));
        let guard = cache.lock().await;
        let watchdog = tokio::spawn(run(
            liveness,
            tray_pub,
            cache.clone(),
            diagnostics_ctx,
            broadcast_tx,
        ));
        // The watchdog has sampled `down_now` and is parked on the cache lock.
        tokio::time::sleep(Duration::from_millis(200)).await;
        store.record(
            snitchwatch_proto::protocol::alert::What::Generic,
            snitchwatch_proto::protocol::alert::Type::Warning as i32,
            "[eBPF] Error loading opensnitch.o: x".to_string(),
        );
        drop(guard);
        tokio::time::timeout(Duration::from_secs(3), reports.recv())
            .await
            .expect("timed out waiting for DiagnosticsReport")
            .unwrap();
        assert!(store
            .generic(crate::daemon_alerts::GenericTopic::MonitorFallback)
            .is_some());
        watchdog.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn watchdog_recovers_to_pending_when_rows_are_queued() {
        let liveness = DaemonLiveness::new();
        let tray_pub = Arc::new(TrayStatePublisher::new());
        let cache = Arc::new(TokioMutex::new(ConnectionCache::with_tray_publisher(
            64,
            tray_pub.clone(),
        )));
        let mut rx = tray_pub.subscribe();

        // Queue a pending row before the daemon "goes down".
        let row = crate::ws_messages::ConnectionRow {
            id: "1".to_string(),
            process: "firefox".to_string(),
            process_path: None,
            dst_host: "example.com".to_string(),
            dst_ip: "1.1.1.1".to_string(),
            dst_port: 443,
            protocol: "tcp".to_string(),
            src_ip: None,
            src_port: None,
            direction: "outgoing".to_string(),
            action: None,
            bytes_sent: 0,
            bytes_received: 0,
            started_at_ms: 0,
            matched_rule: None,
            auto_answer: None,
            answer_deadline_ms: None,
            deferred: false,
            decided_by_default: false,
        };
        let _verdict_rx = cache.lock().await.insert_pending(row);
        rx.changed().await.unwrap();
        assert_eq!(*rx.borrow(), TrayState::Pending(1));

        let (broadcast_tx, _) = tokio::sync::broadcast::channel(16);
        let firewall_status = Arc::new(StdMutex::new(None));
        let probe: Arc<dyn crate::diagnostics::kernel_probe::KernelProbe> =
            Arc::new(crate::diagnostics::kernel_probe::testing::FakeKernelProbe::all_ok());
        let diagnostics_ctx = Arc::new(crate::diagnostics::DiagnosticsCtx::new(
            liveness.clone(),
            firewall_status,
            probe,
            Arc::new(crate::daemon_alerts::DaemonAlertStore::new()),
        ));

        let watchdog = tokio::spawn(run(
            liveness.clone(),
            tray_pub.clone(),
            cache.clone(),
            diagnostics_ctx,
            broadcast_tx,
        ));

        tokio::time::advance(DAEMON_DOWN_TIMEOUT + Duration::from_secs(1)).await;
        rx.changed().await.unwrap();
        assert_eq!(*rx.borrow(), TrayState::DaemonDown);

        liveness.touch();
        tokio::time::advance(WATCHDOG_TICK * 2).await;
        rx.changed().await.unwrap();
        assert_eq!(*rx.borrow(), TrayState::Pending(1));

        watchdog.abort();
    }

    /// Issue #58: once the watchdog has reported the daemon down, a resync
    /// (a new prompt here) can't put the tray back to `Pending`.
    #[tokio::test(start_paused = true)]
    async fn a_resync_during_an_outage_keeps_the_tray_on_daemon_down() {
        let liveness = DaemonLiveness::new_stale_for_test(
            Instant::now(),
            DAEMON_DOWN_TIMEOUT + Duration::from_secs(1),
        );
        let tray_pub = Arc::new(TrayStatePublisher::new());
        let cache = Arc::new(TokioMutex::new(ConnectionCache::with_tray_publisher(
            64,
            tray_pub.clone(),
        )));
        let mut rx = tray_pub.subscribe();
        let (broadcast_tx, _) = tokio::sync::broadcast::channel(16);
        let probe: Arc<dyn crate::diagnostics::kernel_probe::KernelProbe> =
            Arc::new(crate::diagnostics::kernel_probe::testing::FakeKernelProbe::all_ok());
        let diagnostics_ctx = Arc::new(crate::diagnostics::DiagnosticsCtx::new(
            liveness.clone(),
            Arc::new(StdMutex::new(None)),
            probe,
            Arc::new(crate::daemon_alerts::DaemonAlertStore::new()),
        ));
        let watchdog = tokio::spawn(run(
            liveness.clone(),
            tray_pub.clone(),
            cache.clone(),
            diagnostics_ctx,
            broadcast_tx,
        ));
        rx.changed().await.unwrap();
        assert_eq!(*rx.borrow(), TrayState::DaemonDown);

        let row = crate::ws_messages::ConnectionRow {
            id: "1".to_string(),
            process: "firefox".to_string(),
            process_path: None,
            dst_host: "example.com".to_string(),
            dst_ip: "1.1.1.1".to_string(),
            dst_port: 443,
            protocol: "tcp".to_string(),
            src_ip: None,
            src_port: None,
            direction: "outgoing".to_string(),
            action: None,
            bytes_sent: 0,
            bytes_received: 0,
            started_at_ms: 0,
            matched_rule: None,
            auto_answer: None,
            answer_deadline_ms: None,
            deferred: false,
            decided_by_default: false,
        };
        let _verdict_rx = cache.lock().await.insert_pending(row);
        // The insert republished; mark that version seen before waiting.
        assert_eq!(*rx.borrow_and_update(), TrayState::DaemonDown);

        liveness.touch();
        rx.changed().await.unwrap();
        assert_eq!(*rx.borrow(), TrayState::Pending(1));
        watchdog.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn watchdog_recovery_keeps_an_active_pause_on_filter_off() {
        // Issue #47: recovering from DaemonDown must not reset the tray to
        // Idle while filtering is paused.
        let liveness = DaemonLiveness::new_stale_for_test(
            Instant::now(),
            DAEMON_DOWN_TIMEOUT + Duration::from_secs(1),
        );
        let tray_pub = Arc::new(TrayStatePublisher::new());
        let filter_pause = Arc::new(crate::filter_pause::FilterPause::new());
        filter_pause.pause(Duration::from_secs(300), 0).unwrap();
        let cache = Arc::new(TokioMutex::new(
            ConnectionCache::with_tray_publisher(64, tray_pub.clone())
                .with_filter_pause(filter_pause),
        ));
        let mut rx = tray_pub.subscribe();
        let (broadcast_tx, _) = tokio::sync::broadcast::channel(16);
        let probe: Arc<dyn crate::diagnostics::kernel_probe::KernelProbe> =
            Arc::new(crate::diagnostics::kernel_probe::testing::FakeKernelProbe::all_ok());
        let diagnostics_ctx = Arc::new(crate::diagnostics::DiagnosticsCtx::new(
            liveness.clone(),
            Arc::new(StdMutex::new(None)),
            probe,
            Arc::new(crate::daemon_alerts::DaemonAlertStore::new()),
        ));
        let watchdog = tokio::spawn(run(
            liveness.clone(),
            tray_pub.clone(),
            cache,
            diagnostics_ctx,
            broadcast_tx,
        ));

        rx.changed().await.unwrap();
        assert_eq!(*rx.borrow(), TrayState::DaemonDown);
        liveness.touch();
        rx.changed().await.unwrap();
        assert_eq!(*rx.borrow(), TrayState::FilterOff);
        watchdog.abort();
    }

    #[tokio::test]
    async fn watchdog_broadcasts_diagnostics_report_on_down_transition() {
        let liveness = DaemonLiveness::new_stale_for_test(
            Instant::now(),
            DAEMON_DOWN_TIMEOUT + Duration::from_secs(1),
        );
        let tray_pub = Arc::new(TrayStatePublisher::new());
        let cache = Arc::new(TokioMutex::new(ConnectionCache::new(64)));
        let (broadcast_tx, mut broadcast_rx) = tokio::sync::broadcast::channel(16);
        let firewall_status = Arc::new(StdMutex::new(None));
        let probe: Arc<dyn crate::diagnostics::kernel_probe::KernelProbe> =
            Arc::new(crate::diagnostics::kernel_probe::testing::FakeKernelProbe::all_ok());
        let diagnostics_ctx = Arc::new(crate::diagnostics::DiagnosticsCtx::new(
            liveness.clone(),
            firewall_status,
            probe,
            Arc::new(crate::daemon_alerts::DaemonAlertStore::new()),
        ));

        let handle = tokio::spawn(run(
            liveness,
            tray_pub,
            cache,
            diagnostics_ctx,
            broadcast_tx,
        ));

        let msg = tokio::time::timeout(Duration::from_secs(3), broadcast_rx.recv())
            .await
            .expect("timed out waiting for DiagnosticsReport")
            .unwrap();
        assert!(matches!(
            msg,
            crate::ws_messages::ServerMessage::DiagnosticsReport { .. }
        ));

        handle.abort();
    }

    #[tokio::test]
    async fn watchdog_resets_firewall_status_to_unknown_on_down_transition() {
        let liveness = DaemonLiveness::new_stale_for_test(
            Instant::now(),
            DAEMON_DOWN_TIMEOUT + Duration::from_secs(1),
        );
        let tray_pub = Arc::new(TrayStatePublisher::new());
        let cache = Arc::new(TokioMutex::new(ConnectionCache::new(64)));
        let (broadcast_tx, mut broadcast_rx) = tokio::sync::broadcast::channel(16);
        // Daemon previously reported the firewall as running.
        let firewall_status = Arc::new(StdMutex::new(Some(true)));
        let probe: Arc<dyn crate::diagnostics::kernel_probe::KernelProbe> =
            Arc::new(crate::diagnostics::kernel_probe::testing::FakeKernelProbe::all_ok());
        let diagnostics_ctx = Arc::new(crate::diagnostics::DiagnosticsCtx::new(
            liveness.clone(),
            firewall_status,
            probe,
            Arc::new(crate::daemon_alerts::DaemonAlertStore::new()),
        ));

        let handle = tokio::spawn(run(
            liveness,
            tray_pub,
            cache,
            diagnostics_ctx.clone(),
            broadcast_tx,
        ));

        let msg = tokio::time::timeout(Duration::from_secs(3), broadcast_rx.recv())
            .await
            .expect("timed out waiting for DiagnosticsReport")
            .unwrap();
        let crate::ws_messages::ServerMessage::DiagnosticsReport { checks, .. } = msg else {
            panic!("expected DiagnosticsReport");
        };
        let firewall = checks
            .iter()
            .find(|c| c.kind == crate::ws_messages::CheckKind::FirewallRunning)
            .unwrap();
        assert_eq!(firewall.status, crate::ws_messages::CheckStatus::Unknown);

        // The ctx's own state also reflects the reset (not just the one
        // broadcast report).
        let after = diagnostics_ctx.report();
        let firewall_after = after
            .iter()
            .find(|c| c.kind == crate::ws_messages::CheckKind::FirewallRunning)
            .unwrap();
        assert_eq!(
            firewall_after.status,
            crate::ws_messages::CheckStatus::Unknown
        );

        handle.abort();
    }
}
