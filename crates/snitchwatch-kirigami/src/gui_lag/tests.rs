use super::*;
use std::time::Duration;

#[test]
fn records_one_stall_in_each_bucket_and_ignores_smaller_delays() {
    let now = Instant::now();
    let mut lag = Counters::default();
    for ms in [249, 250, 499, 500, 999, 1000, 1999, 2000, 5000, 5001] {
        lag.record_timeout(now, Duration::from_millis(ms));
    }
    let snapshot = lag.snapshot(now);
    assert_eq!(snapshot.stall_buckets, [2, 2, 2, 2, 1]);
    assert_eq!(snapshot.stalls_since_start, 9);
    assert_eq!(snapshot.stalls_last_ten_minutes, 9);
    assert_eq!(snapshot.max_stall_ms, 5001);
}

#[test]
fn recent_stalls_expire_without_losing_lifetime_stats() {
    let start = Instant::now();
    let mut lag = Counters::default();
    lag.record_timeout(start, Duration::from_millis(600));
    lag.record_timeout(start + Duration::from_secs(60), Duration::from_millis(251));
    assert_eq!(
        lag.snapshot(start + Duration::from_secs(599))
            .stalls_last_ten_minutes,
        2
    );
    let snapshot = lag.snapshot(start + Duration::from_secs(600));
    assert_eq!(snapshot.stalls_last_ten_minutes, 1);
    assert_eq!(snapshot.stalls_since_start, 2);
    assert_eq!(snapshot.max_stall_ms, 600);
    assert_eq!(
        lag.snapshot(start + Duration::from_secs(660))
            .stalls_last_ten_minutes,
        0
    );
    assert!(lag.recent_stalls.is_empty());
}

#[test]
fn feed_lag_reports_events_and_messages_independently() {
    let mut lag = Counters::default();
    lag.record_feed_lag(3);
    lag.record_feed_lag(47);
    let snapshot = lag.snapshot(Instant::now());
    assert_eq!(snapshot.feed_lag_events, 2);
    assert_eq!(snapshot.feed_missed_messages, 50);
    assert_eq!(snapshot.stalls_since_start, 0);
}
