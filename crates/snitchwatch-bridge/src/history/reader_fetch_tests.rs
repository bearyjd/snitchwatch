//! The filtered read's second statement: what a cut or a changed store does
//! to the fetch of a window's matches.

use std::time::Duration;

use rusqlite::{params, Connection, OpenFlags};

use super::reader::*;
use super::reader_fixture::Fx;
use super::reader_frontier_tests::{dense_prompts, host_filter, put, scope_with};
use super::reader_sql::{fetch_events, Control, DUPLICATE_PROBE_CAP};

fn cursor_key(p: &Page) -> Option<(i64, i64)> {
    p.next_cursor.map(|c| (c.ts_ms, c.id))
}

#[test]
fn a_fetch_the_budget_cuts_still_delivers_the_matches_it_can_and_moves_the_cursor() {
    let mut fx = Fx::new();
    fx.limits.scan_window = 10;
    // Every statement past a few hundred operations is cut.
    fx.limits.statement_budget = Duration::ZERO;
    // Three cheap matches, far from the prompts so their duplicate flag costs
    // nothing, then prompts whose lookups walk hundreds of entries each.
    let cheap: Vec<i64> = (0..3)
        .map(|i| put(&fx, 100_000 + i, None, Some("hit.org"), None, "allow"))
        .collect();
    dense_prompts(&fx, 1_000, 600);
    let scope = scope_with(host_filter(&["hit"]), None);
    // The window is the three and seven prompts: one fetch of all ten is cut,
    // and so is every chunk with a prompt in it. A cut that delivered nothing
    // would be TooExpensive, as a single cut statement used to make it.
    let page = fx.page_scoped(&scope, None, 8);
    let got: Vec<i64> = page.events.iter().map(|e| e.id).collect();
    assert_eq!(got, [cheap[2], cheap[1], cheap[0]]);
    assert_eq!(page.partial, Some(Partial::Time));
    assert_eq!(page.end, End::More);
    // Behind the last delivered match: the first prompt is read again.
    assert_eq!(cursor_key(&page), Some((100_000, cheap[0])));
}

#[test]
fn an_event_id_reused_after_an_eviction_is_not_the_row_the_window_stepped() {
    let fx = Fx::new();
    let id = put(&fx, 10, None, Some("hit.org"), None, "allow");
    // The writer evicts it and the next insert takes the same rowid, with
    // another time and another host: no AUTOINCREMENT keeps it from that.
    fx.conn()
        .execute("DELETE FROM events WHERE id = ?1", params![id])
        .unwrap();
    fx.conn()
        .execute(
            "INSERT INTO events (id, ts_ms, dst_host, action, answered_by) \
             VALUES (?1, 500, 'miss.org', 'allow', 'rule')",
            params![id],
        )
        .unwrap();
    let conn = Connection::open_with_flags(&fx.db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let ctl = Control::new(&fx.cancel, &fx.limits);
    let stepped = fetch_events(&conn, &ctl, DUPLICATE_PROBE_CAP, &[(10, id)]).unwrap();
    assert!(stepped.is_empty(), "the substitute row was delivered");
    let same = fetch_events(&conn, &ctl, DUPLICATE_PROBE_CAP, &[(500, id)]).unwrap();
    assert_eq!(same.len(), 1, "a key that is still there is");
}

#[test]
fn a_busy_ledger_keeps_a_filtered_page_that_moved_its_frontier() {
    let mut fx = Fx::new();
    fx.limits.busy_wait = Duration::from_millis(10);
    for ts in 1..=30 {
        put(&fx, ts, None, Some("miss.org"), None, "allow");
    }
    let scope = scope_with(host_filter(&["hit"]), None);
    let ctx = fx.ctx();
    let scoped = Scoped {
        scope,
        cursor_digest: None,
    };
    let mut read = Read::open_scoped(
        &Request {
            cursor: None,
            limit: 5,
        },
        Some(scoped),
        &ctx,
    )
    .unwrap_or_else(|o| panic!("{o:?}"));
    read.load_events().unwrap_or_else(|o| panic!("{o:?}"));
    // A writer holds the file past the ledger's wait.
    let writer = Connection::open(&fx.db).unwrap();
    writer.busy_timeout(Duration::ZERO).unwrap();
    writer.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let loaded = read.load_ledger();
    writer.execute_batch("ROLLBACK").unwrap();
    loaded.unwrap_or_else(|o| panic!("the scan's progress was dropped: {o:?}"));
    let Outcome::Page(page) = read.finish() else {
        panic!("a page")
    };
    assert!(page.events.is_empty());
    assert_eq!(page.partial, Some(Partial::Busy));
    assert_eq!(page.end, End::More);
    assert_eq!(cursor_key(&page), Some((1, 1)));
}

#[test]
fn a_clock_that_went_back_does_not_invert_the_scanned_interval() {
    let mut fx = Fx::new();
    fx.now_ms = 1_000;
    put(&fx, 2_000, None, Some("hit.org"), None, "allow");
    let scope = scope_with(host_filter(&["hit"]), None);
    let page = fx.page_scoped(&scope, None, 5);
    let scan = page.scan.expect("a filtered page");
    assert_eq!(page.events.len(), 1);
    assert!(
        scan.scanned_from_ms <= scan.scanned_to_ms,
        "{} > {}",
        scan.scanned_from_ms,
        scan.scanned_to_ms
    );
}
