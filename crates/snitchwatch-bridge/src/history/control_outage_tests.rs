//! PR 10 review: a capture that a control operation puts in the slot during
//! a daemon outage must be told the daemon is already away, or its session
//! starts mid-outage with no `daemon-disconnected` gap.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::daemon_liveness::{DaemonLiveness, Reachability};
use crate::daemon_watchdog::{DAEMON_DOWN_TIMEOUT, WATCHDOG_TICK};

use super::capture::Capture;
use super::control::{CaptureSlot, ControlGate, Limits};
use super::control_support::{config, consent};
use super::control_tests::gate_rig;
use super::pins::PinRegistry;
use super::test_support::{state_dir, tempdir};
use super::Mode;

#[tokio::test(start_paused = true)]
async fn a_capture_swapped_in_during_an_outage_is_told_the_daemon_is_down() {
    let rig = gate_rig(Limits::default());
    let first = rig.gate.slot().get().expect("recording");
    let liveness = crate::daemon_liveness::DaemonLiveness::new();
    liveness.touch();
    let tray_pub = Arc::new(crate::tray_state::TrayStatePublisher::new());
    let cache = Arc::new(tokio::sync::Mutex::new(
        crate::cache::connections::ConnectionCache::with_tray_publisher(64, tray_pub.clone()),
    ));
    let mut rx = tray_pub.subscribe();
    let (broadcast_tx, _) = tokio::sync::broadcast::channel(16);
    let diagnostics_ctx = Arc::new(crate::diagnostics::DiagnosticsCtx::new(
        liveness.clone(),
        Arc::new(Mutex::new(None)),
        Arc::new(crate::diagnostics::kernel_probe::testing::FakeKernelProbe::all_ok()),
        Arc::new(crate::daemon_alerts::DaemonAlertStore::new()),
    ));
    let watchdog = tokio::spawn(crate::daemon_watchdog::run_with_history(
        liveness,
        tray_pub,
        cache,
        diagnostics_ctx,
        broadcast_tx,
        Some(rig.gate.slot()),
    ));
    tokio::time::advance(crate::daemon_watchdog::DAEMON_DOWN_TIMEOUT + Duration::from_secs(1))
        .await;
    rx.changed().await.unwrap();
    assert!(first.daemon_gap_open_for_test(), "the outage reached it");

    // The user disables and enables again while the daemon is still away.
    rig.gate.disable().unwrap();
    rig.gate.enable(consent()).unwrap();
    let second = rig.gate.slot().get().expect("recording again");
    assert!(!Arc::ptr_eq(&first, &second));
    drop(first);

    tokio::time::advance(crate::daemon_watchdog::WATCHDOG_TICK * 2).await;
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert!(
        second.daemon_gap_open_for_test(),
        "the new capture started inside the outage"
    );
    watchdog.abort();
}

#[test]
fn a_completed_ping_invalidates_a_down_sample_and_the_next_down_can_open() {
    let capture = Arc::new(Capture::new_unstarted_for_test(
        Arc::new(PinRegistry::new()),
        config(),
    ));
    let mut history = CaptureSlot::from(capture.clone()).watch_daemon_outages();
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
    let root = tempdir();
    let state = state_dir(&root);
    let gate = ControlGate::start(Mode::User, Some(&state), Limits::default());
    let slot = gate.slot();
    assert!(slot.get().is_none());
    let mut history = slot.clone().watch_daemon_outages();
    history.observe(Reachability::Up, || unreachable!());
    history.observe(Reachability::Down, || unreachable!());

    gate.enable(consent()).unwrap();
    let capture = slot.get().unwrap();
    assert!(!capture.daemon_gap_open_for_test());
    history.observe(Reachability::Down, || true);
    assert!(capture.daemon_gap_open_for_test());
}
