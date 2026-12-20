//! PR 10b review: a wall clock that stepped since the bridge started cannot
//! choose what a retention reduction removes.

use super::control::{Limits, Refused};
use super::control_clock::{tolerance_ms, ClockAnchor};
use super::control_scoped_tests::{old_and_new, rows, saved};
use super::control_tests::gate_rig;
use super::control_wire::now_ms;

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;

#[test]
fn a_clock_that_agrees_with_the_steady_one_passes_and_a_step_either_way_does_not() {
    let anchor = ClockAnchor::new();
    assert_eq!(anchor.check(now_ms()), Ok(()));
    for step in [3 * HOUR_MS, -3 * HOUR_MS, 2 * 60_000] {
        anchor.step_for_test(step);
        assert!(
            matches!(anchor.check(now_ms()), Err(Refused::Unavailable(_))),
            "{step}"
        );
    }
    anchor.step_for_test(30_000);
    assert_eq!(anchor.check(now_ms()), Ok(()), "a small difference is slew");
    anchor.step_for_test(0);
    assert_eq!(
        anchor.check(now_ms()),
        Ok(()),
        "stepped back, it agrees again"
    );
}

#[test]
fn a_clock_stepped_forward_cannot_make_a_retention_preview_name_history_old() {
    let rig = gate_rig(Limits::default());
    old_and_new(&rig);
    let client = rig.gate.preview_client();
    // The clock moves 25 days: with it, even "new0" (1 day old) is far past 7.
    rig.gate.0.clock.step_for_test(25 * DAY_MS);
    let generation = rig.gate.generation().current();
    let Err(Refused::Unavailable(reason)) = client.preview_retention(7) else {
        panic!("a stepped clock must not name what is old");
    };
    assert!(reason.contains("clock"), "{reason}");
    assert_eq!(rig.gate.generation().current(), generation);
    assert_eq!(rows(&rig), 42);
    assert_eq!(saved(&rig).retention_days, 30);
    // A range names its own bounds: the clock plays no part in it.
    assert!(client.preview_range(0, now_ms() - 7 * DAY_MS).is_ok());
    // Put right, the same preview answers.
    rig.gate.0.clock.step_for_test(0);
    assert_eq!(client.preview_retention(7).unwrap().count, 40);
}

#[test]
fn the_slew_allowance_does_not_grow_with_uptime_past_a_few_minutes() {
    assert_eq!(tolerance_ms(0), 60_000, "the writer's jump threshold");
    for days in [1, 30, 365] {
        let tolerance = tolerance_ms(days * DAY_MS);
        assert!(
            (60_000..=5 * 60_000).contains(&tolerance),
            "{days} days of uptime allow {tolerance} ms"
        );
    }
}
