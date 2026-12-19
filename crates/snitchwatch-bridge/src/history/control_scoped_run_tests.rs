//! PR 10b: one removal run leaves one marker, however many chunks it takes.
//! A marker per chunk would fill the ledger and collapse older, kept history
//! into an `uncertain` span.

use std::time::Duration;

use super::control::Limits;
use super::control_support::count;
use super::control_tests::gate_rig;
use super::ledger::{record_gap, Gap, GapCause, LedgerLimits};
use super::record::{insert_event, Action};
use super::retention_support::event;

/// More chunks of 32 than the ledger's 2048-row ceiling has rows.
const ROWS: i64 = 2_200 * 32;
const FROM: i64 = 1_000_000;

#[test]
fn a_range_delete_of_thousands_of_chunks_leaves_one_marker_and_touches_nothing_else() {
    let rig = gate_rig(Limits {
        removal: Duration::from_secs(600),
        ..Limits::default()
    });
    // The writer is stopped for the bulk insert: a preview must not race its
    // own test's commit of 70k rows for the store's lock.
    rig.gate.slot().get().unwrap().quiesce_writer_for_test();
    // Older history that is kept, with a gap whose cause must survive.
    let conn = rusqlite::Connection::open(rig.location.db_path()).unwrap();
    conn.busy_timeout(Duration::from_secs(30)).unwrap();
    let limits = LedgerLimits {
        max_rows: 2048,
        max_bytes: u64::MAX,
    };
    record_gap(
        &conn,
        &Gap {
            start_ms: 400,
            end_ms: 500,
            start_exact: true,
            cause: GapCause::Disabled,
            count: 1,
        },
        &limits,
    )
    .unwrap();
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    for ts in [100, 200, 300] {
        insert_event(&conn, &event(ts, "/usr/bin/kept", Action::Allow)).unwrap();
    }
    for i in 0..ROWS {
        insert_event(&conn, &event(FROM + i, "/usr/bin/gone", Action::Allow)).unwrap();
    }
    conn.execute_batch("COMMIT").unwrap();
    drop(conn);

    let client = rig.gate.preview_client();
    let preview = client.preview_range(FROM, FROM + ROWS).unwrap();
    assert_eq!(preview.count, ROWS as u64);
    assert_eq!(client.delete_range(preview.token), Ok(ROWS as u64));

    let q = |sql: &str| count(&rig.location, sql);
    assert_eq!(q("SELECT COUNT(*) FROM events"), 3, "only the range went");
    assert_eq!(
        q("SELECT COUNT(*) FROM gaps WHERE cause = 'evicted'"),
        1,
        "one run, one marker"
    );
    assert_eq!(
        q("SELECT SUM(count) FROM gaps WHERE cause = 'evicted'"),
        ROWS,
        "the markers add up to the rows removed"
    );
    assert_eq!(q("SELECT COUNT(*) FROM gaps WHERE cause = 'uncertain'"), 0);
    assert_eq!(
        q("SELECT COUNT(*) FROM gaps WHERE cause = 'disabled' AND start_ms = 400 AND count = 1"),
        1,
        "an older gap keeps its cause"
    );
}
