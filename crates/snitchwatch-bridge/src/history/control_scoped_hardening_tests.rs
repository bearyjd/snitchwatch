//! PR 10b follow-ups (#479): a failed continuation can be previewed again
//! (M1), the checksum binds each id to its timestamp (L1), a continuation
//! keeps the original id bound (L2) and the survivor check holds at confirm
//! (L3).

use std::time::Duration;

use rusqlite::Connection;

use super::control::{Limits, Refused};
use super::control_files::{with_fault, Fault};
use super::control_scoped_tests::{old_and_new, rows, saved, seed};
use super::control_support::count;
use super::control_tests::{gate_rig, GateRig};
use super::control_wire::now_ms;
use super::record::{insert_event, Action};
use super::retention_support::event;

const DAY_MS: i64 = 86_400_000;
/// The modulus the old checksum reduced timestamps by.
const OLD_MODULUS: i64 = 1_000_000_007;

fn db(rig: &GateRig) -> Connection {
    let db = Connection::open(rig.location.db_path()).unwrap();
    db.busy_timeout(Duration::from_secs(10)).unwrap();
    db
}

/// A retention reduction stopped after its first capped pass (4 of 42 rows),
/// recording resumed; returns the client.
fn partly_reduced(rig: &GateRig) -> super::control_preview::PreviewSession {
    old_and_new(rig);
    let client = rig.gate.preview_client();
    let token = client.preview_retention(7).unwrap().token;
    assert!(matches!(
        client.reduce_retention(token),
        Err(Refused::PartiallyRemoved { events: 4, .. })
    ));
    client
}

#[test]
fn a_continuation_refused_as_changed_can_be_previewed_again() {
    let rig = gate_rig(Limits::default());
    let client = partly_reduced(&rig);
    let token = client.preview_retention(7).unwrap().token;
    // One row of the set goes between the preview and the confirm.
    db(&rig)
        .execute("DELETE FROM events WHERE dst_host = 'old30'", [])
        .unwrap();
    assert_eq!(client.reduce_retention(token), Err(Refused::Changed));
    // Nothing was removed and the reduction is still the stopped one.
    assert_eq!(rows(&rig), 37);
    let again = client.preview_retention(7).expect("preview again");
    assert!(matches!(
        client.reduce_retention(again.token),
        Err(Refused::PartiallyRemoved { .. }) | Ok(_)
    ));
    assert!(rows(&rig) < 37, "and the continuation carries on");
}

#[test]
fn a_continuation_whose_first_chunk_fails_can_be_previewed_again() {
    let rig = gate_rig(Limits::default());
    let client = partly_reduced(&rig);
    let token = client.preview_retention(7).unwrap().token;
    let result = with_fault(Fault::FirstChunk, || client.reduce_retention(token));
    assert!(matches!(result, Err(Refused::Unavailable(_))), "{result:?}");
    assert_eq!(rows(&rig), 38);
    assert!(client.preview_retention(7).is_ok());
}

#[test]
fn a_refusal_does_not_resurrect_a_reduction_another_removal_ended() {
    let rig = gate_rig(Limits::default());
    let client = partly_reduced(&rig);
    // A clear, delete or disable since: the frozen cutoff is no longer the
    // store's.
    rig.gate.generation().advance_for_test().unwrap();
    let token = client
        .preview_range(0, now_ms() - 7 * DAY_MS)
        .unwrap()
        .token;
    db(&rig)
        .execute("DELETE FROM events WHERE dst_host = 'old30'", [])
        .unwrap();
    assert_eq!(client.delete_range(token), Err(Refused::Changed));
    assert!(matches!(
        client.preview_retention(7),
        Err(Refused::Unavailable(_))
    ));
}

/// Previews a range over two rows, lets `change` rewrite them with the writer
/// stopped (same rows, ids, repeats and newest id), and confirms.
fn confirm_after(change: &str) {
    let rig = gate_rig(Limits::default());
    rig.gate.slot().get().unwrap().quiesce_writer_for_test();
    let db = db(&rig);
    let add = |ts| insert_event(&db, &event(ts, "/usr/bin/p", Action::Allow)).unwrap();
    assert_eq!([add(100), add(200), add(2 * OLD_MODULUS)], [1, 2, 3]);
    let client = rig.gate.preview_client();
    let preview = client.preview_range(0, 2 * OLD_MODULUS).unwrap();
    assert_eq!(preview.count, 2);
    db.execute_batch(change).unwrap();
    drop(db);
    assert_eq!(
        client.delete_range(preview.token),
        Err(Refused::Changed),
        "{change}"
    );
    assert_eq!(rows(&rig), 3, "nothing was removed");
}

#[test]
fn swapped_timestamps_are_a_changed_set() {
    confirm_after("UPDATE events SET ts_ms = 300 - ts_ms WHERE id IN (1, 2)");
}

#[test]
fn a_timestamp_shifted_by_the_old_modulus_is_a_changed_set() {
    confirm_after(&format!(
        "UPDATE events SET ts_ms = ts_ms + {OLD_MODULUS} WHERE id = 1"
    ));
}

#[test]
fn a_continuation_keeps_the_original_id_bound() {
    let rig = gate_rig(Limits::default());
    let client = partly_reduced(&rig);
    // The writer is stopped so that its own age expiry does not decide this.
    rig.gate.slot().get().unwrap().quiesce_writer_for_test();
    // Accepted after the original preview, and already older than the cutoff.
    let late = insert_event(
        &db(&rig),
        &event(now_ms() - 20 * DAY_MS, "/usr/bin/late", Action::Allow),
    )
    .unwrap();
    assert_eq!(late, 43);
    let mut passes = 1;
    loop {
        let next = client.preview_retention(7).unwrap();
        match client.reduce_retention(next.token) {
            Ok(_) => break,
            Err(Refused::PartiallyRemoved { .. }) => {
                passes += 1;
                assert!(passes < 20, "the continuation does not end");
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(rows(&rig), 3, "the new two and the late row");
    assert_eq!(
        count(&rig.location, "SELECT COUNT(*) FROM events WHERE id = 43"),
        1,
        "a row outside the original set is kept"
    );
}

#[test]
fn survivors_that_go_before_the_confirm_refuse_it() {
    let rig = gate_rig(Limits::default());
    let now = now_ms();
    // The survivor has the lowest id, so the newest row (an old one) is still
    // there and the reused-id guard is not what refuses.
    seed(&rig, &[("new0", now - DAY_MS)]);
    let old: Vec<(String, i64)> = (0..10)
        .map(|i| (format!("old{i}"), now - 10 * DAY_MS + i))
        .collect();
    let old: Vec<(&str, i64)> = old.iter().map(|(h, t)| (h.as_str(), *t)).collect();
    seed(&rig, &old);
    let client = rig.gate.preview_client();
    let preview = client.preview_retention(7).unwrap();
    assert_eq!(preview.count, 10);
    db(&rig)
        .execute("DELETE FROM events WHERE dst_host = 'new0'", [])
        .unwrap();
    let Err(Refused::Unavailable(reason)) = client.reduce_retention(preview.token) else {
        panic!("every stored event would go");
    };
    assert!(reason.contains("clear"), "{reason}");
    assert_eq!(rows(&rig), 10, "nothing was removed");
    assert_eq!(saved(&rig).retention_days, 30, "the limit is unchanged");
}
