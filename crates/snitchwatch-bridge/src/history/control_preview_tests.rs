//! PR 10: preview counts and changes nothing.

use std::fs;
use std::time::Duration;

use super::control::{Limits, Refused};
use super::control_preview::{Checksum, Leftover, Token};
use super::control_support::count;
use super::control_tests::{feed, gate_rig, wait_for};
use super::reader_registry::MAX_READERS;

fn rows(rig: &super::control_tests::GateRig) -> i64 {
    count(&rig.location, "SELECT COUNT(*) FROM events")
}

#[test]
fn a_preview_changes_nothing() {
    let rig = gate_rig(Limits::default());
    feed(&rig, 3);
    wait_for("rows", || rows(&rig) == 3);
    let capture = rig.gate.slot().get().unwrap();
    let db = fs::read(rig.location.db_path()).unwrap();
    let settings = fs::read(rig.location.settings_path()).unwrap();
    let generation = rig.gate.generation().current();
    let queued = capture.queued_for_test();
    let preview = rig.gate.preview().unwrap();
    assert_eq!(
        (preview.count, preview.from_ms, preview.to_ms),
        (3, Some(20), Some(22))
    );
    assert!(preview.approx_bytes > 0);
    assert_eq!(fs::read(rig.location.db_path()).unwrap(), db);
    assert_eq!(fs::read(rig.location.settings_path()).unwrap(), settings);
    assert_eq!(rig.gate.generation().current(), generation);
    assert_eq!(capture.queued_for_test(), queued);
    assert!(std::sync::Arc::ptr_eq(
        &capture,
        &rig.gate.slot().get().unwrap()
    ));
    assert_eq!(rig.gate.readers().in_use(), 0, "the slot is returned");
}

#[test]
fn a_different_connection_cannot_spend_a_token() {
    let rig = gate_rig(Limits::default());
    feed(&rig, 1);
    wait_for("the row", || rows(&rig) == 1);

    let other = rig.gate.open_preview_session();
    let token = rig.gate.preview().unwrap().token;
    assert_eq!(other.handle().clear(token), Err(Refused::StaleToken));
    assert_eq!(other.handle().delete(token), Err(Refused::StaleToken));
    assert_eq!(rows(&rig), 1);

    rig.gate.preview_client().clear(token).unwrap();
    assert_eq!(rows(&rig), 0);
}

#[test]
fn capacity_limits_refuse_previews_without_evicting_live_tokens() {
    let rig = gate_rig(Limits::default());
    let first = rig.gate.preview_client();
    let first_tokens = [
        first.preview().unwrap().token,
        first.preview().unwrap().token,
    ];
    assert_eq!(first.preview(), Err(Refused::Busy));

    let second_connection = rig.gate.open_preview_session();
    let second = second_connection.handle();
    let second_tokens = [
        second.preview().unwrap().token,
        second.preview().unwrap().token,
    ];
    let third_connection = rig.gate.open_preview_session();
    let third = third_connection.handle();
    assert_eq!(third.preview(), Err(Refused::Busy));

    for (owner, tokens) in [(&first, first_tokens), (&second, second_tokens)] {
        for id in tokens {
            assert!(owner.take_token(id).is_ok(), "a live token was evicted");
        }
    }
    assert!(third.preview().is_ok());
}

#[test]
fn disconnect_frees_capacity_and_a_reconnection_cannot_spend_old_tokens() {
    let rig = gate_rig(Limits::default());
    let first = rig.gate.preview_client();
    let first_tokens = [
        first.preview().unwrap().token,
        first.preview().unwrap().token,
    ];
    let disconnecting = rig.gate.open_preview_session();
    let disconnected_handle = disconnecting.handle();
    let old_token = disconnected_handle.preview().unwrap().token;
    disconnected_handle.preview().unwrap();
    drop(disconnecting);

    let reconnected = rig.gate.open_preview_session();
    let fresh_handle = reconnected.handle();
    assert_eq!(fresh_handle.clear(old_token), Err(Refused::StaleToken));
    assert_eq!(
        disconnected_handle.clear(old_token),
        Err(Refused::StaleToken)
    );
    assert!(fresh_handle.preview().is_ok());
    assert!(fresh_handle.preview().is_ok());
    for id in first_tokens {
        assert!(
            first.take_token(id).is_ok(),
            "another owner's token was purged"
        );
    }
}

#[test]
fn a_disconnected_worker_cannot_issue_tokens_queued_before_disconnect() {
    let rig = gate_rig(Limits::default());
    let connection = rig.gate.open_preview_session();
    let worker = connection.handle();
    let scanned = token_draft(rig.gate.generation().current());
    let (resume, paused) = std::sync::mpsc::channel();
    let job = std::thread::spawn(move || {
        paused.recv().unwrap();
        (worker.preview(), worker.issue_token(scanned))
    });

    drop(connection);
    resume.send(()).unwrap();
    assert_eq!(
        job.join().unwrap(),
        (Err(Refused::StaleToken), Err(Refused::StaleToken))
    );
}

#[test]
fn expired_tokens_release_preview_capacity() {
    let ttl = Duration::from_millis(50);
    let rig = gate_rig(Limits {
        token_ttl: ttl,
        ..Limits::default()
    });
    let client = rig.gate.preview_client();
    let generation = rig.gate.generation().current();
    let expired = client.issue_token(token_draft(generation)).unwrap();
    client.issue_token(token_draft(generation)).unwrap();
    std::thread::sleep(ttl);
    assert!(client.issue_token(token_draft(generation)).is_ok());
    assert!(client.issue_token(token_draft(generation)).is_ok());
    assert_eq!(client.clear(expired), Err(Refused::StaleToken));
}

#[test]
fn a_new_generation_releases_old_preview_capacity() {
    let rig = gate_rig(Limits::default());
    let client = rig.gate.preview_client();
    let stale = client.preview().unwrap().token;
    client.preview().unwrap();

    rig.gate.disable().unwrap();

    assert!(client.preview().is_ok());
    assert!(client.preview().is_ok());
    assert_eq!(client.clear(stale), Err(Refused::StaleToken));
}

fn token_draft(generation: u64) -> Token {
    Token {
        scope: super::control_preview::TokenScope::All,
        generation,
        max_id: 0,
        checksum: Checksum::default(),
        leftover: Leftover::Absent,
    }
}

#[test]
fn a_preview_needs_a_reader_slot_and_an_open_registry() {
    let rig = gate_rig(Limits::default());
    let held: Vec<_> = (0..MAX_READERS)
        .map(|_| rig.gate.readers().try_acquire().unwrap())
        .collect();
    assert_eq!(rig.gate.preview().err(), Some(Refused::Busy));
    drop(held);
    let closed = rig
        .gate
        .readers()
        .quiesce(std::time::Duration::from_secs(1));
    assert_eq!(rig.gate.preview().err(), Some(Refused::InProgress));
    drop(closed);
    assert!(rig.gate.preview().is_ok());
}

#[test]
fn a_preview_counts_across_every_scan_window() {
    let rig = gate_rig(Limits::default());
    let capture = rig.gate.slot().get().unwrap();
    capture.quiesce_writer_for_test();
    let db = rusqlite::Connection::open(rig.location.db_path()).unwrap();
    db.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 45001) \
         INSERT INTO events (ts_ms, action, answered_by, repeat_count) \
         SELECT i, 'allow', 'rule', 1 + (i % 3) FROM n;",
    )
    .unwrap();
    drop(db);
    let preview = rig.gate.preview().unwrap();
    let expected = count(&rig.location, "SELECT SUM(repeat_count) FROM events");
    assert_eq!(preview.count as i64, expected);
    assert_eq!((preview.from_ms, preview.to_ms), (Some(1), Some(45_001)));
}
