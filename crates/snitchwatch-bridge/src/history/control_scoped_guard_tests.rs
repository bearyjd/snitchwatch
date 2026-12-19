//! PR 10b review: a locked store is `busy`, a stopped reduction does not
//! outlive the store it stopped on, and a confirm cannot be fooled by a
//! reused id.

use std::time::Duration;

use rusqlite::Connection;

use super::control::{Limits, Refused};
use super::control_scoped::survivor_after;
use super::control_scoped_tests::{old_and_new, rows, saved, seed};
use super::control_tests::gate_rig;
use super::control_wire::now_ms;
use super::record::{insert_event, Action};
use super::retention_support::event;

const DAY_MS: i64 = 86_400_000;

/// Holds the store's write lock (journal mode DELETE: readers wait for it).
fn lock(rig: &super::control_tests::GateRig) -> Connection {
    let conn = Connection::open(rig.location.db_path()).unwrap();
    conn.execute_batch("BEGIN EXCLUSIVE").unwrap();
    conn
}

#[test]
fn a_preview_that_meets_the_writers_lock_is_busy_not_unavailable() {
    let rig = gate_rig(Limits::default());
    old_and_new(&rig);
    rig.gate.slot().get().unwrap().quiesce_writer_for_test();
    let client = rig.gate.preview_client();
    let held = lock(&rig);
    assert_eq!(client.preview_range(0, i64::MAX).err(), Some(Refused::Busy));
    assert_eq!(client.preview_retention(7).err(), Some(Refused::Busy));
    assert_eq!(survivor_after(&rig.location, 0), Err(Refused::Busy));
    held.execute_batch("ROLLBACK").unwrap();
    assert!(client.preview_range(0, i64::MAX).is_ok());
}

#[test]
fn a_stopped_reduction_does_not_outlive_the_generation_it_left() {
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
    // Anything else that closes the store (a clear, a delete, disabling)
    // advances the generation: the frozen cutoff is no longer the store's.
    rig.gate.generation().advance_for_test().unwrap();
    seed(&rig, &[("later-old", now_ms() - 20 * DAY_MS)]);
    assert!(matches!(
        client.preview_retention(7),
        Err(Refused::Unavailable(_))
    ));
    assert_eq!(saved(&rig).retention_days, 7);
}

#[test]
fn a_continued_reduction_that_would_remove_every_event_is_refused() {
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
    // The survivors go (the writer's own eviction, say): what is left is all
    // older than the frozen cutoff, and one confirm would empty the store.
    let db = Connection::open(rig.location.db_path()).unwrap();
    db.busy_timeout(Duration::from_secs(10)).unwrap();
    db.execute("DELETE FROM events WHERE dst_host LIKE 'new%'", [])
        .unwrap();
    drop(db);
    assert_eq!(rows(&rig), 8);
    let Err(Refused::Unavailable(reason)) = client.preview_retention(7) else {
        panic!("every stored event would go");
    };
    assert!(reason.contains("clear"), "{reason}");
    assert_eq!(rows(&rig), 8);
}

#[test]
fn a_reused_id_does_not_make_a_changed_set_look_unchanged() {
    let rig = gate_rig(Limits::default());
    rig.gate.slot().get().unwrap().quiesce_writer_for_test();
    let db = Connection::open(rig.location.db_path()).unwrap();
    db.busy_timeout(Duration::from_secs(10)).unwrap();
    let add = |ts| insert_event(&db, &event(ts, "/usr/bin/p", Action::Allow)).unwrap();
    // ids 1, 2, 3: only 2 is in the range, 3 is the newest row.
    assert_eq!([add(9_000), add(150), add(5_000)], [1, 2, 3]);
    let client = rig.gate.preview_client();
    let preview = client.preview_range(100, 1_000).unwrap();
    assert_eq!(preview.count, 1);
    // The newest rows go and a new event takes id 2 back: same count, same
    // sum of ids, same repeats, a row the user never previewed.
    db.execute("DELETE FROM events WHERE id IN (2, 3)", [])
        .unwrap();
    assert_eq!(add(160), 2);
    drop(db);
    assert_eq!(client.delete_range(preview.token), Err(Refused::Changed));
    assert_eq!(rows(&rig), 2, "nothing was removed");
}
