//! What a ping says the bridge never received (history PR 7): the lower bound
//! `max(0, Δrule_hits - received)` and whether the daemon's counters reset.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use crate::history::capture::{Capture, CaptureConfig};
use crate::history::durable::tests::{rig, Rig};
use crate::history::ledger::{read_gaps, Gap, GapCause};

use super::*;
use snitchwatch_proto::protocol::{Event, Rule};

const T1: i64 = 1_800_000_000_000;
const T2: i64 = T1 + 5_000;

fn hit(name: &str) -> Event {
    Event {
        rule: Some(Rule {
            name: name.to_string(),
            ..Default::default()
        }),
        unixnano: 1,
        ..Default::default()
    }
}

fn events(n: usize) -> Vec<Event> {
    (0..n).map(|_| hit("a")).collect()
}

/// A hits state whose baseline is a ping at `T1` with daemon counter `10`.
fn baseline() -> RuleHits {
    let mut hits = RuleHits::default();
    let (_, loss) = hits.record_with_loss(&events(0), 100, 10, T1, |_| true);
    assert_eq!(
        loss,
        UpstreamLoss {
            at_ms: Some(T1),
            observation: Some(1),
            ..UpstreamLoss::default()
        },
        "the first ping has no past"
    );
    hits
}

#[test]
fn the_missing_count_is_the_counter_growth_beyond_the_events_received() {
    let mut hits = baseline();
    let (_, loss) = hits.record_with_loss(&events(3), 105, 17, T2, |_| true);
    assert_eq!(
        loss,
        UpstreamLoss {
            missing: 4,
            restarted: false,
            since_ms: Some(T1),
            at_ms: Some(T2),
            observation: Some(2),
        }
    );
}

#[test]
fn a_ping_that_accounts_for_every_hit_loses_nothing() {
    let mut hits = baseline();
    let (_, loss) = hits.record_with_loss(&events(5), 105, 15, T2, |_| true);
    assert_eq!((loss.missing, loss.restarted), (0, false));
}

#[test]
fn more_events_than_the_counter_grew_is_uncertain_loss() {
    let mut hits = baseline();
    let (_, loss) = hits.record_with_loss(&events(5), 105, 12, T2, |_| true);
    assert_eq!((loss.missing, loss.restarted), (0, true));
}

#[test]
fn a_counter_that_went_down_is_a_restart_with_no_countable_loss() {
    let mut hits = baseline();
    let (_, loss) = hits.record_with_loss(&events(1), 105, 3, T2, |_| true);
    assert_eq!(
        loss,
        UpstreamLoss {
            missing: 0,
            restarted: true,
            since_ms: Some(T1),
            at_ms: Some(T2),
            observation: Some(2),
        }
    );
}

#[test]
fn an_uptime_that_went_down_is_a_restart() {
    let mut hits = baseline();
    let (_, loss) = hits.record_with_loss(&events(2), 4, 12, T2, |_| true);
    assert!(loss.restarted);
}

fn restored() -> RuleHits {
    let mut hits = RuleHits::default();
    hits.trust_daemon_counters(true);
    hits.restore(
        Saved {
            since_unix_ms: T1 - 3_600_000,
            daemon: Some(DaemonBaseline {
                ping_unix_ms: T1,
                uptime: 3_600,
                rule_hits: 100,
            }),
            ..Saved::default()
        },
        T1 + 1_000,
    );
    hits
}

fn persisted_upstream_gaps(losses: &[UpstreamLoss]) -> Vec<Gap> {
    let Rig {
        _root,
        location,
        engine,
        clock,
        registry,
        ..
    } = rig(T1 + 500);
    let mut config = CaptureConfig::for_budget(engine.budget());
    config.heartbeat_every = Duration::from_secs(3600);
    let capture = Capture::spawn(engine, Arc::new(registry), config).unwrap();
    for loss in losses {
        clock.store(loss.at_ms.unwrap(), Ordering::SeqCst);
        capture.observe_upstream_loss(*loss);
    }
    clock.store(T2 + 100, Ordering::SeqCst);
    capture.shutdown();
    let db = rusqlite::Connection::open(location.db_path()).unwrap();
    read_gaps(&db)
        .unwrap()
        .into_iter()
        .filter(|gap| gap.cause == GapCause::UpstreamLoss)
        .collect()
}

#[test]
fn a_fast_daemon_replacement_leaves_one_uncertain_loss_in_history() {
    let mut hits = RuleHits::default();
    let (_, first) = hits.record_with_loss(&events(10), 3, 10, T1 + 500, |_| true);
    let (_, loss) = hits.record_with_loss(&events(20), 4, 20, T2, |_| true);
    assert_eq!((loss.missing, loss.restarted), (0, true));
    let gaps = persisted_upstream_gaps(&[first, loss]);
    assert_eq!(gaps.len(), 1, "{gaps:?}");
    assert_eq!(gaps[0].count, 1);
    assert!(gaps[0].is_uncertain());
}

#[test]
fn the_first_ping_uses_the_restored_baseline_and_persists_the_missing_count() {
    let mut hits = restored();
    let (_, loss) = hits.record_with_loss(&events(3), 3_605, 108, T2, |_| true);
    assert_eq!(
        loss,
        UpstreamLoss {
            missing: 5,
            restarted: false,
            since_ms: Some(T1),
            at_ms: Some(T2),
            observation: Some(1),
        }
    );
    let gaps = persisted_upstream_gaps(&[loss]);
    assert_eq!(gaps.len(), 1, "{gaps:?}");
    assert_eq!(gaps[0].count, 5);
    assert!(gaps[0].end_ms >= T2);
    let (_, next) = hits.record_with_loss(&events(1), 3_606, 109, T2 + 1_000, |_| true);
    assert_eq!(next.missing, 0, "the restored deficit is emitted once");
}

#[test]
fn the_restored_deficit_excludes_missing_events_already_reported_without_uptime() {
    let mut hits = restored();
    let (_, first) = hits.record_with_loss(&events(2), 0, 105, T1 + 2_000, |_| true);
    assert_eq!(first.missing, 0);
    let (_, second) = hits.record_with_loss(&events(1), 0, 108, T1 + 3_000, |_| true);
    assert_eq!(second.missing, 2);
    let (_, resolved) = hits.record_with_loss(&events(1), 3_605, 110, T2, |_| true);
    assert_eq!(resolved.missing, 4, "three restored plus one local");
    assert_eq!(resolved.since_ms, second.at_ms);
}

#[test]
fn record_still_answers_only_whether_anything_changed() {
    let mut hits = RuleHits::default();
    assert!(hits.record(&events(1), 100, 1, T1, |_| true));
}
