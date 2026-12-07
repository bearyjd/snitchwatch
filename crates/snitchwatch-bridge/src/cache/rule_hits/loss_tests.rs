//! What a ping says the bridge never received (history PR 7): the lower bound
//! `max(0, Δrule_hits - received)` and whether the daemon's counters reset.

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

#[test]
fn the_first_ping_uses_the_restored_baseline_once() {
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
