//! PR 10b review fixes: what a stepped wall clock, a leftover copy of the
//! store, a slow recheck and a failed first chunk may and may not do.

use std::fs;
use std::time::Duration;

use super::control::{Limits, Refused};
use super::control_recheck_tests::grow;
use super::control_scoped_tests::{hosts, old_and_new, rows, saved, seed};
use super::control_staged_file_tests::{assert_no_staged, plant_all};
use super::control_tests::gate_rig;
use super::control_wire::now_ms;

const DAY_MS: i64 = 86_400_000;
const TOMBSTONE: &str = "history.db.deleting";

#[test]
fn the_current_retention_is_not_previewed_unless_a_reduction_stopped_partway() {
    let rig = gate_rig(Limits::default());
    old_and_new(&rig);
    // The limit is on disk as 7 with nothing removed (the running writer
    // still holds 30): no reduction of this process left it so, and "7 days"
    // must not be a way to erase what a stepped clock calls old.
    let lowered = super::Settings {
        retention_days: 7,
        ..saved(&rig)
    };
    super::settings::save(&rig.location, &lowered).unwrap();
    let client = rig.gate.preview_client();
    let generation = rig.gate.generation().current();
    assert!(matches!(
        client.preview_retention(7),
        Err(Refused::Unavailable(_))
    ));
    assert_eq!(rig.gate.generation().current(), generation);
    assert_eq!(rows(&rig), 42);
}

#[test]
fn a_reduction_that_leaves_no_event_is_refused_and_points_to_clear() {
    let rig = gate_rig(Limits::default());
    let old = now_ms() - 10 * DAY_MS;
    seed(&rig, &[("a", old), ("b", old + 1), ("c", old + 2)]);
    let client = rig.gate.preview_client();
    let Err(Refused::Unavailable(reason)) = client.preview_retention(7) else {
        panic!("every stored event is older than 7 days");
    };
    assert!(reason.contains("clear"), "{reason}");
    assert_eq!(rows(&rig), 3);
    assert_eq!(saved(&rig).retention_days, 30);
}

#[test]
fn a_continued_reduction_may_leave_nothing_older_but_only_once() {
    let rig = gate_rig(Limits {
        removal: Duration::ZERO,
        ..Limits::default()
    });
    old_and_new(&rig);
    let client = rig.gate.preview_client();
    let token = client.preview_retention(7).unwrap().token;
    assert!(matches!(
        client.reduce_retention(token),
        Err(Refused::PartiallyRemoved { .. })
    ));
    let again = client.preview_retention(7).unwrap();
    assert_eq!(client.reduce_retention(again.token), Ok(8));
    // Finished: the record of the partial run is gone with it.
    assert!(matches!(
        client.preview_retention(7),
        Err(Refused::Unavailable(_))
    ));
    assert_eq!(hosts(&rig), ["new0", "new1"]);
}

#[test]
fn a_range_delete_finishes_a_leftover_tombstone_and_staged_files_first() {
    let rig = gate_rig(Limits::default());
    seed(
        &rig,
        &[
            ("gone-canary-7731.example", 100),
            ("kept-canary-7731.example", 5_000),
        ],
    );
    let dir = rig.location.dir();
    fs::write(
        dir.join(TOMBSTONE),
        b"gone-canary-7731.example, left by a clear",
    )
    .unwrap();
    plant_all(dir);
    let client = rig.gate.preview_client();
    let token = client.preview_range(0, 1_000).unwrap().token;
    assert_eq!(client.delete_range(token), Ok(1));
    assert!(!dir.join(TOMBSTONE).exists(), "the tombstone was finished");
    assert_no_staged(dir);
    let found: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| fs::read(p).is_ok_and(|b| b.windows(16).any(|w| w == b"gone-canary-7731")))
        .collect();
    assert!(found.is_empty(), "{found:?}");
    assert!(rig.gate.slot().get().is_some(), "recording resumed");
}

#[test]
fn a_recheck_that_outlasts_its_limit_refuses_with_nothing_removed() {
    let rig = gate_rig(Limits {
        recheck: Duration::ZERO,
        ..Limits::default()
    });
    seed(&rig, &[("a", 100)]);
    grow(&rig, 6000);
    let client = rig.gate.preview_client();
    let token = client.preview_range(0, 1_000).unwrap().token;
    // Not `busy`: a retry would cost the other sessions their tokens and
    // write another gap, and a store this size never rechecks in time.
    let Err(Refused::Unavailable(reason)) = client.delete_range(token) else {
        panic!("a recheck past its limit is not a retry");
    };
    assert!(reason.contains("nothing was removed"), "{reason}");
    assert_eq!(rows(&rig), 6001, "nothing was removed");
    assert!(rig.gate.slot().get().is_some(), "recording restarted");
}
