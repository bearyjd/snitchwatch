//! PR 10b review: a locked store is `busy`, a stopped reduction does not
//! outlive the store it stopped on, and a confirm cannot be fooled by a
//! reused id.

use std::time::Duration;

use rusqlite::Connection;

use super::control::{Limits, Refused};
use super::control_files::{with_fault, Fault};
use super::control_scoped::survivor_after;
use super::control_scoped_tests::{hosts, old_and_new, rows, saved, seed};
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
    assert_eq!(
        client.preview_range(0, now_ms() - 7 * DAY_MS).err(),
        Some(Refused::Busy)
    );
    assert_eq!(client.preview_retention(7).err(), Some(Refused::Busy));
    assert_eq!(survivor_after(&rig.location, 0), Err(Refused::Busy));
    held.execute_batch("ROLLBACK").unwrap();
    assert!(client.preview_range(0, now_ms() - 7 * DAY_MS).is_ok());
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
    assert_eq!(rows(&rig), 36);
    let Err(Refused::Unavailable(reason)) = client.preview_retention(7) else {
        panic!("every stored event would go");
    };
    assert!(reason.contains("clear"), "{reason}");
    assert_eq!(rows(&rig), 36);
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

#[test]
fn two_reused_ids_with_new_timestamps_in_the_range_are_changed() {
    let rig = gate_rig(Limits::default());
    rig.gate.slot().get().unwrap().quiesce_writer_for_test();
    let db = Connection::open(rig.location.db_path()).unwrap();
    db.busy_timeout(Duration::from_secs(10)).unwrap();
    let add = |ts| insert_event(&db, &event(ts, "/usr/bin/p", Action::Allow)).unwrap();
    // ids 1, 2, 3: only 2 is in the range, 3 is out of it and the newest.
    assert_eq!([add(9_000), add(150), add(5_000)], [1, 2, 3]);
    let client = rig.gate.preview_client();
    let preview = client.preview_range(100, 1_000).unwrap();
    assert_eq!(preview.count, 1);
    // Both go and two new events take ids 2 and 3 back: the newest id, the
    // row count, the sum of ids and of repeats are all as they were, and the
    // one row in the range is not the row the user previewed.
    db.execute("DELETE FROM events WHERE id IN (2, 3)", [])
        .unwrap();
    assert_eq!([add(160), add(9_500)], [2, 3]);
    drop(db);
    assert_eq!(client.delete_range(preview.token), Err(Refused::Changed));
    assert_eq!(rows(&rig), 3, "nothing was removed");
}

#[test]
fn a_confirmed_reduction_obeys_the_one_tenth_pass_cap_and_continues_to_the_end() {
    let rig = gate_rig(Limits::default());
    old_and_new(&rig);
    assert_eq!(rows(&rig), 42);
    let client = rig.gate.preview_client();
    let preview = client.preview_retention(7).unwrap();
    assert_eq!(preview.count, 40, "the preview counts the whole set");
    // One tenth of the 42 stored rows, as the writer's own age expiry: a
    // clock far ahead cannot erase history in one confirmed pass either.
    let Err(Refused::PartiallyRemoved { events, .. }) = client.reduce_retention(preview.token)
    else {
        panic!("a pass is capped at one tenth of the stored rows");
    };
    assert_eq!(events, 4);
    assert_eq!(rows(&rig), 38);
    assert_eq!(saved(&rig).retention_days, 7, "the limit is saved");
    // The continuation (the same days, the frozen cutoff) finishes the job.
    let mut passes = 1;
    loop {
        let next = client.preview_retention(7).unwrap();
        match client.reduce_retention(next.token) {
            Ok(_) => break,
            Err(Refused::PartiallyRemoved { events, .. }) => {
                assert!(events > 0);
                passes += 1;
                assert!(passes < 20, "the continuation does not end");
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(passes > 1);
    assert_eq!(hosts(&rig), ["new0", "new1"]);
    assert!(rig.gate.slot().get().is_some(), "recording resumed");
}

#[test]
fn reducing_retention_on_an_empty_store_saves_the_limit() {
    let rig = gate_rig(Limits::default());
    assert_eq!(rows(&rig), 0);
    let client = rig.gate.preview_client();
    let preview = client.preview_retention(7).unwrap();
    assert_eq!(preview.count, 0);
    assert_eq!(client.reduce_retention(preview.token), Ok(0));
    assert_eq!(saved(&rig).retention_days, 7);
    assert!(rig.gate.slot().get().is_some(), "recording resumed");
}

#[test]
fn reducing_retention_after_a_clear_saves_the_limit() {
    let rig = gate_rig(Limits::default());
    old_and_new(&rig);
    let token = rig.gate.preview().unwrap().token;
    rig.gate.clear(token).unwrap();
    assert_eq!(rows(&rig), 0);
    let client = rig.gate.preview_client();
    let preview = client.preview_retention(7).unwrap();
    assert_eq!(preview.count, 0);
    assert_eq!(client.reduce_retention(preview.token), Ok(0));
    assert_eq!(saved(&rig).retention_days, 7);
}

#[test]
fn a_generation_that_moves_before_the_reader_ticket_is_refused() {
    let rig = gate_rig(Limits::default());
    old_and_new(&rig);
    let client = rig.gate.preview_client();
    // What the preview read (settings, a stopped run's cutoff) is as of the
    // generation it started at: a clear, delete or removal that closes the
    // store before it has a ticket makes that stale.
    let result = with_fault(Fault::AdvanceBeforeTicket, || {
        client.preview_range(0, now_ms() - 7 * DAY_MS)
    });
    assert_eq!(result.err(), Some(Refused::Changed));
    assert!(client.preview_range(0, now_ms() - 7 * DAY_MS).is_ok());
}

#[test]
fn a_confirm_starts_recording_when_the_slot_was_empty() {
    let rig = gate_rig(Limits::default());
    seed(&rig, &[("a", 100), ("b", 200)]);
    // An earlier removal that could not resume leaves history on and the
    // slot empty; a later removal must not leave it so.
    rig.gate.slot().get().unwrap().quiesce_writer_for_test();
    rig.gate.slot().set(None);
    let client = rig.gate.preview_client();
    let token = client.preview_range(0, 150).unwrap().token;
    assert_eq!(client.delete_range(token), Ok(1));
    assert!(rig.gate.slot().get().is_some(), "recording is back");
}
