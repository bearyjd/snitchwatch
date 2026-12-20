//! H03-1c, test 3b: what the filter's predicate costs in the worst case.
//!
//! VM-step counts cannot see it: one `LIKE` over a 4096-character path is a
//! single VM operation that cannot be interrupted. So these tests measure wall
//! clock and thread CPU time, and gate on **behaviour**, not on a speed: a
//! request that stepped a row and was cut still moves the frontier, to exactly
//! the last row it stepped; one that stepped none is `TooExpensive`; and the
//! whole request ends within the deadline plus a margin. The margin is loose
//! on purpose (it is set from the measurements in the PR, with room for a
//! loaded machine and an unoptimised SQLite), so this is not a timing test.

use std::time::{Duration, Instant};

use super::reader::*;
use super::reader_filter::{Filter, Scope};
use super::reader_filter_tests::strs;
use super::reader_fixture::Fx;
use super::reader_frontier_tests::scope_with;

/// Rows in the store: more than one request can step at the worst cost.
const ROWS: u32 = 3_000;
/// The production default budget: 3,000 rows of 4.4 KB need more than the
/// fixture's usual 16 MiB.
const STORE_BYTES: u64 = 64 * 1024 * 1024;
/// How far past the 2 s deadline a request may end. Measured: a worst-case
/// request ends in about 0.15 s (the 100 ms budget plus up to one tick of a
/// thousand VM operations, some 25 rows), so a second is twenty times what it
/// needs, for a loaded machine and an unoptimised SQLite.
const MARGIN: Duration = Duration::from_secs(1);

/// Thread CPU time: the reader runs on the calling thread.
fn cpu() -> Duration {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid, writable timespec for the call's duration.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    assert_eq!(rc, 0);
    Duration::new(
        u64::try_from(ts.tv_sec).unwrap(),
        u32::try_from(ts.tv_nsec).unwrap(),
    )
}

/// Rows with the longest columns the writer keeps: a 4096-character path, a
/// 253-character host and a 45-character address, all `a` except the path's
/// last character. `tied`: one instant for every row, so only the id orders
/// them; else each has its own.
fn heavy_rows(fx: &Fx, tied: bool) {
    fx.conn()
        .execute(
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < ?1) \
             INSERT INTO events (ts_ms, process_path, dst_host, dst_ip, dst_port, action, answered_by) \
             SELECT CASE WHEN ?2 THEN 5 ELSE 1000 + x END, \
                    substr(replace(hex(zeroblob(2048)), '00', 'a'), 1, 4095) || 'b', \
                    substr(replace(hex(zeroblob(127)), '00', 'a'), 1, 253), \
                    substr(replace(hex(zeroblob(23)), '00', 'a'), 1, 45), \
                    443, 'allow', 'rule' FROM c",
            rusqlite::params![ROWS, tied],
        )
        .unwrap();
}

/// A pattern of 128 characters that is `a` throughout but for one `c`, `from_end`
/// characters before its end: it matches nothing, and the nearer the `c` is to
/// the end the more of the pattern each start of the text compares first.
fn near(from_end: usize) -> String {
    let mut p = "a".repeat(128 - from_end - 1);
    p.push('c');
    p.push_str(&"a".repeat(from_end));
    p
}

/// The largest filter the bounds allow for the two substring fields, matching
/// nothing: four values of 128 characters each, for `apps` and for `hosts`
/// (which tests the host and the address).
fn worst_filter() -> Scope {
    let values: Vec<String> = (0..4).map(near).collect();
    let refs: Vec<&str> = values.iter().map(String::as_str).collect();
    scope_with(
        Filter {
            apps: strs(&refs),
            hosts: strs(&refs),
            ..Filter::default()
        },
        None,
    )
}

struct Measured {
    outcome: Outcome,
    wall: Duration,
    cpu: Duration,
}

fn measure(fx: &Fx, scope: &Scope, cursor: Option<Cursor>) -> Measured {
    let (t, c) = (Instant::now(), cpu());
    let outcome = fx.read_scoped(scope, cursor, 50);
    Measured {
        wall: t.elapsed(),
        cpu: cpu().saturating_sub(c),
        outcome,
    }
}

/// What a request may end as, in the worst case, and the frontier it moved to.
/// `rows_before`: the rows earlier requests stepped (ids count down from
/// `ROWS`, so the last row stepped is known).
fn check(m: &Measured, from: Option<Cursor>, rows_before: u32, deadline: Duration) -> u32 {
    assert!(
        m.wall <= deadline + MARGIN && m.cpu <= deadline + MARGIN,
        "the request took {:?} ({:?} of cpu), past the deadline {deadline:?} and its margin",
        m.wall,
        m.cpu
    );
    match &m.outcome {
        Outcome::Page(page) => {
            let scan = page
                .scan
                .as_ref()
                .expect("a filtered page says what it scanned");
            assert!(
                scan.examined > 0,
                "a page that stepped no row is not a page"
            );
            assert_eq!(scan.matched, 0, "the filter matches nothing");
            assert!(page.events.is_empty());
            let stepped = rows_before + u32::try_from(scan.examined).unwrap();
            let last = i64::from(ROWS - stepped + 1);
            match page.next_cursor {
                Some(c) => {
                    assert_eq!(c.id, last, "the frontier is the last row stepped");
                    assert!(from.is_none_or(|f| (c.ts_ms, c.id) < (f.ts_ms, f.id)));
                }
                None => assert_eq!(stepped, ROWS, "no cursor, so every row was stepped"),
            }
            u32::try_from(scan.examined).unwrap()
        }
        Outcome::Unavailable(u) => {
            assert_eq!(u.kind, UnavailKind::TooExpensive, "{u:?}");
            assert!(!u.retry, "a retry of the same request cannot help");
            0
        }
        other => panic!("a worst-case read ends as a page or too expensive, not {other:?}"),
    }
}

fn report(label: &str, m: &Measured, rows: u32) {
    eprintln!(
        "predicate cost [{label}]: {rows} rows stepped in {:?} wall, {:?} thread cpu ({:?} a row)",
        m.wall,
        m.cpu,
        m.cpu.checked_div(rows.max(1)).unwrap_or_default()
    );
}

#[test]
fn the_worst_case_filter_over_the_longest_rows_moves_the_frontier_and_ends_in_time() {
    for tied in [false, true] {
        let fx = Fx::with_budget(STORE_BYTES);
        heavy_rows(&fx, tied);
        let scope = worst_filter();
        let mut cursor = None;
        let mut stepped = 0;
        // Several requests in a row, as the GUI's auto-continue makes.
        for n in 0..4 {
            let m = measure(&fx, &scope, cursor);
            let rows = check(&m, cursor, stepped, fx.limits.query_deadline);
            report(&format!("tied {tied}, request {n}"), &m, rows);
            assert!(
                rows > 0,
                "the first request of a worst-case store stepped no row"
            );
            stepped += rows;
            let Outcome::Page(page) = m.outcome else {
                unreachable!()
            };
            assert!(
                page.partial.is_some(),
                "{ROWS} worst-case rows are more than a request"
            );
            cursor = page.next_cursor;
        }
    }
}

#[test]
fn a_statement_budget_already_spent_still_steps_a_row_and_moves_the_frontier() {
    // The budget is read at the progress handler's ticks, a thousand VM
    // operations apart, so a statement is never cut before it stepped a row:
    // a spent budget gives a short page, not `TooExpensive`.
    let mut fx = Fx::with_budget(STORE_BYTES);
    heavy_rows(&fx, false);
    fx.limits.statement_budget = Duration::ZERO;
    let m = measure(&fx, &worst_filter(), None);
    let rows = check(&m, None, 0, fx.limits.query_deadline);
    report("budget zero", &m, rows);
    assert!(rows > 0, "a cut window must have stepped at least one row");
    let Outcome::Page(page) = m.outcome else {
        panic!("a page")
    };
    assert_eq!(page.partial, Some(Partial::Time));
}

#[test]
fn a_dense_store_of_ordinary_rows_is_not_slowed_by_the_worst_case_filter_shape() {
    // The same filter over rows of ordinary size: the cost is the rows', so a
    // request finishes its window (no cut) well inside the budget.
    let fx = Fx::new();
    fx.conn()
        .execute(
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 2000) \
             INSERT INTO events (ts_ms, process_path, dst_host, action, answered_by) \
             SELECT 1000 + x, '/usr/bin/curl', 'example.org', 'allow', 'rule' FROM c",
            [],
        )
        .unwrap();
    let m = measure(&fx, &worst_filter(), None);
    report("ordinary rows", &m, 2000);
    let Outcome::Page(page) = m.outcome else {
        panic!("a page")
    };
    assert_eq!(page.partial, None, "{:?}", page.partial);
    assert_eq!(page.end, End::OldestRecorded);
}
