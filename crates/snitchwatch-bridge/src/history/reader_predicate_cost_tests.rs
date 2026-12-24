//! H03-1c, test 3b: what the filter's predicate costs in the worst case.
//!
//! VM-step counts cannot see it: one `LIKE` over a 4096-character path is a
//! single VM operation that cannot be interrupted. So these tests measure wall
//! clock and thread CPU time, and gate on **behaviour**, not on a speed: a
//! request that stepped a row and was cut still moves the frontier, to exactly
//! the last row it stepped; one that stepped none is `TooExpensive`; the whole
//! request ends within the deadline plus a margin; and, the property all of it
//! is for, **no statement holds the file long enough to make the capture
//! writer give up**: a cut page ends within the statement budget plus a margin
//! (a reader without its budget runs a whole window, some 1.4 s), and a writer
//! with the production busy timeout commits throughout without ever being
//! refused. The margins are loose on purpose (room for a loaded machine and an
//! unoptimised SQLite), so these are not speed tests.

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
/// How far past the 2 s deadline a request may end: a backstop, not the gate
/// (the statement bound below is). A worst-case request ends in well under a
/// quarter of a second, so this is for a loaded machine only.
const MARGIN: Duration = Duration::from_secs(1);
/// How far past the statement budget a cut request may end. A cut page is one
/// statement (the budget plus up to one progress tick of a few rows) and the
/// work around it: about 0.11 s measured with a 100 ms budget. This is still
/// short of the writer's 250 ms busy timeout plus the budget, and a fifth of
/// what a window run without the budget takes (about 1.4 s), so it catches the
/// budget being off or the tick being coarse and tolerates a loaded machine.
const STATEMENT_MARGIN: Duration = Duration::from_millis(200);
/// The most rows a spent budget may let a statement step: it is cut at the
/// first progress tick, which is a few rows of the worst case (about 2 of
/// them at 100 operations a tick, 23 at a thousand).
const TICK_ROWS_MAX: i64 = 10;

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
/// 253-character host and a 39-character address, all `a` except the path's
/// last character. `tied`: one instant for every row, so only the id orders
/// them; else each has its own.
fn heavy_rows(fx: &Fx, tied: bool) {
    fx.conn()
        .execute(
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < ?1) \
             INSERT INTO events (ts_ms, process_path, dst_host, dst_ip, dst_port, action, answered_by) \
             SELECT CASE WHEN ?2 THEN 5 ELSE 1000 + x END, \
                    substr(replace(hex(zeroblob(2048)), '0', 'a'), 1, 4095) || 'b', \
                    substr(replace(hex(zeroblob(127)), '0', 'a'), 1, 253), \
                    substr(replace(hex(zeroblob(20)), '0', 'a'), 1, 39), \
                    443, 'allow', 'rule' FROM c",
            rusqlite::params![ROWS, tied],
        )
        .unwrap();
    // The longest values the writer keeps, not half of them.
    let (path, host, ip, rows): (i64, i64, i64, i64) = fx
        .conn()
        .query_row(
            "SELECT min(length(process_path)), min(length(dst_host)), min(length(dst_ip)), count(*) \
             FROM events",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (path, host, ip),
        (4096, 253, 39),
        "the fixture is the worst case"
    );
    assert_eq!(rows, i64::from(ROWS));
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
            if page.partial == Some(Partial::Time) {
                // Only the statement budget ends a worst-case request this
                // soon: the deadline is two seconds away and a whole window
                // (`scan_window` rows) is some 1.4 s of rows.
                assert!(
                    scan.examined < Limits::default().scan_window,
                    "a cut page stepped {} rows, a whole window: the budget did not cut",
                    scan.examined
                );
                assert!(
                    m.wall <= Limits::default().statement_budget + STATEMENT_MARGIN,
                    "a page cut by the statement budget took {:?}",
                    m.wall
                );
            }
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
    // Cut at the first tick: the overrun past the budget is a few rows, not a
    // fraction of a window, whatever the machine.
    assert!(
        i64::from(rows) <= TICK_ROWS_MAX,
        "a spent budget still stepped {rows} rows before its first tick"
    );
    assert!(m.wall < fx.limits.query_deadline / 4, "{:?}", m.wall);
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

/// Sets the flag when dropped, so a panicking reader still ends the writer and
/// the test fails instead of waiting for it.
struct StopOnDrop<'a>(&'a std::sync::atomic::AtomicBool);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Commits of a writer with the capture writer's busy timeout (250 ms) while
/// worst-case reads run: counts the commits and the times it was refused.
fn contending_writer(
    path: &std::path::Path,
    stop: &std::sync::atomic::AtomicBool,
    commits: &std::sync::atomic::AtomicU32,
) -> u32 {
    use std::sync::atomic::Ordering::SeqCst;
    let db = rusqlite::Connection::open(path).unwrap();
    db.busy_timeout(Duration::from_millis(250)).unwrap();
    // No fsync: the locks are what is tested, and a loaded disk must not
    // stretch the loop. The commit still needs the exclusive lock.
    db.execute_batch("PRAGMA synchronous = OFF").unwrap();
    let mut refused = 0;
    while !stop.load(SeqCst) {
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        db.execute(
            "INSERT INTO events (ts_ms, process_path, action, answered_by) \
             VALUES (1, '/w', 'allow', 'rule')",
            [],
        )
        .unwrap();
        match db.execute_batch("COMMIT") {
            Ok(()) => {
                commits.fetch_add(1, SeqCst);
            }
            Err(rusqlite::Error::SqliteFailure(f, _))
                if f.code == rusqlite::ErrorCode::DatabaseBusy =>
            {
                refused += 1;
                db.execute_batch("ROLLBACK").unwrap();
            }
            Err(e) => panic!("{e}"),
        }
        std::thread::yield_now();
    }
    refused
}

#[test]
fn no_statement_of_a_worst_case_read_makes_the_capture_writer_give_up() {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
    let mut fx = Fx::with_budget(STORE_BYTES);
    heavy_rows(&fx, false);
    // Production limits but for a shorter deadline: a request is many
    // statements, each one a chance to hold the file too long.
    fx.limits.query_deadline = Duration::from_millis(600);
    let scope = worst_filter();
    let (stop, commits) = (AtomicBool::new(false), AtomicU32::new(0));
    let (pages, refused) = std::thread::scope(|s| {
        let writer = s.spawn(|| contending_writer(&fx.db, &stop, &commits));
        let stopper = StopOnDrop(&stop);
        let mut cursor = None;
        let mut pages = 0;
        // The writer commits in a loop the whole time, so every statement of
        // these reads is one it must wait out.
        for _ in 0..4 {
            if let Outcome::Page(page) = fx.read_scoped(&scope, cursor, 50) {
                pages += 1;
                cursor = page.next_cursor;
            }
        }
        drop(stopper);
        (pages, writer.join().unwrap())
    });
    assert!(
        pages > 0,
        "no read got through the writer: nothing was held"
    );
    assert!(commits.load(SeqCst) > 0, "the writer never committed");
    assert_eq!(
        refused,
        0,
        "a read held the file past the writer's busy timeout {refused} times in {} commits",
        commits.load(SeqCst)
    );
}
