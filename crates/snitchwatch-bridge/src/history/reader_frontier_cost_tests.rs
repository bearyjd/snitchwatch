//! What the filtered window costs: streamed, in order, and the same at every
//! depth. Counted in SQLite virtual machine operations through a progress
//! handler, never in wall-clock time.

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;

use rusqlite::{Connection, OpenFlags};

use super::reader_filter::Scope;
use super::reader_filter_tests::strs;
use super::reader_fixture::Fx;
use super::reader_frontier_tests::{host_filter, scope_with};
use super::reader_sql::{window_chunk, window_statement, Control, Seek};

const TICK: i32 = 100;

fn reader(fx: &Fx) -> Connection {
    Connection::open_with_flags(&fx.db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
}

fn ties(fx: &Fx, n: u32) {
    fx.conn()
        .execute(
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < ?1) \
             INSERT INTO events (ts_ms, dst_host, action, answered_by) \
             SELECT 5, 'miss.org', 'allow', 'rule' FROM c",
            [n],
        )
        .unwrap();
}

/// Operations (in ticks of [`TICK`]) the reader's own window chain spends on
/// `n` rows below `after`.
fn ticks(fx: &Fx, scope: &Scope, after: Option<(i64, i64)>, n: usize) -> i32 {
    let mut conn = reader(fx);
    let count = Arc::new(AtomicI32::new(0));
    let seen = Arc::clone(&count);
    let _ = conn.progress_handler(
        TICK,
        Some(move || {
            seen.fetch_add(1, Ordering::Relaxed);
            false
        }),
    );
    let ctl = Control::new(&fx.cancel, &fx.limits);
    let got = window_chunk(&conn, &ctl, after, n, scope);
    assert!(got.stop.is_none());
    assert_eq!(got.rows.len(), n);
    count.load(Ordering::Relaxed)
}

#[test]
fn fifty_thousand_ties_cost_the_same_at_every_depth_with_a_filter_and_a_range() {
    let fx = Fx::new();
    ties(&fx, 50_000);
    for range in [None, Some((0, 10))] {
        let scope = scope_with(host_filter(&["hit"]), range);
        let head = ticks(&fx, &scope, None, 512);
        let deep = ticks(&fx, &scope, Some((5, 40_000)), 512);
        let deepest = ticks(&fx, &scope, Some((5, 600)), 512);
        assert!(head > 0, "the handler never ran: nothing is measured");
        // A seek that walked the ties above the cursor would cost thousands
        // of ticks more at depth.
        assert!(
            deep <= head * 2,
            "range {range:?}: head {head}, deep {deep}"
        );
        assert!(
            deepest <= head * 2,
            "range {range:?}: head {head}, deepest {deepest}"
        );
    }
}

#[test]
fn the_window_streams_rows_in_order_so_a_cut_keeps_an_exact_prefix() {
    let fx = Fx::new();
    ties(&fx, 5_000);
    let scope = scope_with(host_filter(&["hit"]), None);
    let st = window_statement(Seek::Head, (0, 0), 5_000, &scope);
    let full: Vec<(i64, i64, i64)> = {
        let conn = reader(&fx);
        let mut stmt = conn.prepare(&st.sql).unwrap();
        let rows: Vec<_> = stmt
            .query_map(rusqlite::params_from_iter(st.params.iter()), |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        rows
    };
    assert_eq!(full.len(), 5_000);
    // Interrupt the statement after a few ticks: what it returned is the
    // first rows of the full answer, in order, and not all of them.
    let mut conn = reader(&fx);
    let count = Arc::new(AtomicI32::new(0));
    let seen = Arc::clone(&count);
    let _ = conn.progress_handler(
        TICK,
        Some(move || seen.fetch_add(1, Ordering::Relaxed) >= 40),
    );
    let mut stmt = conn.prepare(&st.sql).unwrap();
    let mut rows = stmt
        .query(rusqlite::params_from_iter(st.params.iter()))
        .unwrap();
    let mut got = Vec::new();
    let end = loop {
        match rows.next() {
            Ok(Some(r)) => got.push((
                r.get::<_, i64>(0).unwrap(),
                r.get::<_, i64>(1).unwrap(),
                r.get::<_, Option<i64>>(2).unwrap().unwrap_or(0),
            )),
            Ok(None) => break None,
            Err(e) => break Some(e),
        }
    };
    assert!(end.is_some(), "the interruption never landed");
    assert!(
        !got.is_empty(),
        "no row came out before the cut: not streamed"
    );
    assert!(got.len() < full.len());
    assert_eq!(got[..], full[..got.len()], "a prefix, in order");
}

#[test]
fn a_sparse_filter_over_the_window_costs_about_the_same_as_a_dense_one() {
    // The predicate is evaluated per stepped row, never over the whole table:
    // a window of 512 costs the same whether the rows match or not.
    let fx = Fx::new();
    ties(&fx, 2_000);
    let none = scope_with(host_filter(&["hit"]), None);
    let all = scope_with(
        crate::history::reader_filter::Filter {
            hosts: strs(&["miss"]),
            ..Default::default()
        },
        None,
    );
    let a = ticks(&fx, &none, None, 512);
    let b = ticks(&fx, &all, None, 512);
    assert!(a.max(b) <= a.min(b) * 2 + 2, "{a} against {b}");
}
