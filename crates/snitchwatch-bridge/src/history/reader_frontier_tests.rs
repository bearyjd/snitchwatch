//! The filtered read (H03-1b): the scan frontier, zero-match pages, the cut
//! rules, the range's ends, and the refusals. The brute-force property test
//! is in `reader_frontier_prop_tests`.

use std::time::Duration;

use rusqlite::params;

use super::reader::*;
use super::reader_filter::{Filter, Range, Scope};
use super::reader_filter_tests::{strs, NOW};
use super::reader_fixture::Fx;

pub(super) fn host_filter(hosts: &[&str]) -> Filter {
    Filter {
        hosts: strs(hosts),
        ..Filter::default()
    }
}

pub(super) fn scope_with(filter: Filter, range: Option<(i64, i64)>) -> Scope {
    let range = range.map(|(from_ms, to_ms)| Range { from_ms, to_ms });
    Scope::new(filter, range, NOW).unwrap()
}

pub(super) fn put(
    fx: &Fx,
    ts: i64,
    path: Option<&str>,
    host: Option<&str>,
    port: Option<i64>,
    action: &str,
) -> i64 {
    fx.conn()
        .execute(
            "INSERT INTO events (ts_ms, process_path, dst_host, dst_port, action, answered_by) \
             VALUES (?1, ?2, ?3, ?4, ?5, 'rule')",
            params![ts, path, host, port, action],
        )
        .unwrap();
    fx.conn().last_insert_rowid()
}

/// One row per timestamp; the host says whether it matches `hosts: ["hit"]`.
pub(super) fn rows(fx: &Fx, stamps: impl IntoIterator<Item = (i64, bool)>) {
    for (ts, hit) in stamps {
        put(
            fx,
            ts,
            None,
            Some(if hit { "hit.org" } else { "miss.org" }),
            None,
            "allow",
        );
    }
}

fn keys(pages: &[Page]) -> Vec<(i64, i64)> {
    pages
        .iter()
        .flat_map(|p| p.events.iter().map(|e| (e.ts_ms, e.id)))
        .collect()
}

fn cursor_key(p: &Page) -> Option<(i64, i64)> {
    p.next_cursor.map(|c| (c.ts_ms, c.id))
}

// --- the frontier -----------------------------------------------------------

#[test]
fn a_page_that_fills_on_a_match_ends_its_cursor_at_that_match_not_at_the_window() {
    let fx = Fx::new();
    rows(&fx, (1..=60).map(|t| (t, t % 10 == 0)));
    let scope = scope_with(host_filter(&["hit"]), None);
    let page = fx.page_scoped(&scope, None, 3);
    let got: Vec<i64> = page.events.iter().map(|e| e.ts_ms).collect();
    assert_eq!(got, [60, 50, 40]);
    assert_eq!(page.end, End::More);
    // The window read all 60 rows; the cursor is the third match, so the next
    // page starts right after it and loses nothing.
    assert_eq!(cursor_key(&page), Some((40, 40)));
    let next = fx.page_scoped(&scope, page.next_cursor, 3);
    let got: Vec<i64> = next.events.iter().map(|e| e.ts_ms).collect();
    assert_eq!(got, [30, 20, 10]);
}

#[test]
fn the_last_page_has_no_cursor_and_the_one_before_it_is_not_an_empty_page() {
    let fx = Fx::new();
    rows(&fx, (1..=30).map(|t| (t, t % 10 == 0)));
    let scope = scope_with(host_filter(&["hit"]), None);
    let pages = fx.all_pages_scoped(&scope, 3);
    // Three matches fit a page of three, and a fourth would have been seen as
    // "more": there is none, so one page ends the read.
    assert_eq!(pages.len(), 1, "{pages:?}");
    assert_eq!(pages[0].end, End::OldestRecorded);
    assert_eq!(pages[0].next_cursor, None);
    assert_eq!(pages[0].events.len(), 3);
}

#[test]
fn a_zero_match_scan_cap_page_is_a_page_with_a_frontier_cursor_not_too_expensive() {
    let mut fx = Fx::new();
    fx.limits.scan_window = 10;
    fx.limits.scan_rows_max = 30;
    rows(&fx, (1..=100).map(|t| (t, false)));
    let scope = scope_with(host_filter(&["hit"]), None);
    let mut at = None;
    let mut frontiers = Vec::new();
    loop {
        let page = fx.page_scoped(&scope, at, 5);
        assert!(page.events.is_empty());
        let scan = page
            .scan
            .as_ref()
            .expect("a filtered page says what it scanned");
        assert_eq!(scan.matched, 0);
        match page.next_cursor {
            Some(c) => {
                assert_eq!(page.partial, Some(Partial::Scan));
                assert_eq!(page.end, End::More);
                assert_eq!(scan.examined, 30);
                frontiers.push(c.ts_ms);
                at = Some(c);
            }
            None => {
                assert_eq!(page.end, End::OldestRecorded);
                break;
            }
        }
    }
    // Each page examined the 30 newest rows below the cursor.
    assert_eq!(frontiers, [71, 41, 11]);
}

#[test]
fn fifty_thousand_rows_that_do_not_match_still_advance_every_page_and_end() {
    let fx = Fx::new();
    fx.conn()
        .execute_batch(
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 50000) \
             INSERT INTO events (ts_ms, dst_host, action, answered_by) \
             SELECT x, 'miss.org', 'allow', 'rule' FROM c;",
        )
        .unwrap();
    let scope = scope_with(host_filter(&["hit"]), None);
    // `all_pages_scoped` fails on a page that does not move the cursor.
    let pages = fx.all_pages_scoped(&scope, 200);
    assert_eq!(pages.len(), 3, "20,000 + 20,000 + 10,000 rows");
    assert!(pages.iter().all(|p| p.events.is_empty()));
    assert_eq!(pages[0].partial, Some(Partial::Scan));
    assert_eq!(pages[1].partial, Some(Partial::Scan));
    assert_eq!(pages[2].partial, None);
    assert_eq!(pages[2].end, End::OldestRecorded);
}

#[test]
fn rows_with_the_same_instant_page_by_id_under_a_filter() {
    let fx = Fx::new();
    rows(&fx, std::iter::repeat_n((7, true), 40));
    rows(&fx, std::iter::repeat_n((7, false), 40));
    let scope = scope_with(host_filter(&["hit"]), None);
    let mut fx2 = fx;
    fx2.limits.scan_window = 7;
    let pages = fx2.all_pages_scoped(&scope, 6);
    let got = keys(&pages);
    assert_eq!(got.len(), 40);
    assert!(
        got.windows(2).all(|w| w[0] > w[1]),
        "newest id first, once each"
    );
}

// --- the range --------------------------------------------------------------

#[test]
fn a_range_includes_from_excludes_to_and_ends_with_range_start_once() {
    let fx = Fx::new();
    rows(&fx, (10..=20).map(|t| (t, true)));
    let scope = scope_with(Filter::default(), Some((12, 18)));
    for limit in [1, 2, 3, 100] {
        let pages = fx.all_pages_scoped(&scope, limit);
        let ts: Vec<i64> = keys(&pages).iter().map(|k| k.0).collect();
        assert_eq!(ts, [17, 16, 15, 14, 13, 12], "limit {limit}");
        let ends = pages.iter().filter(|p| p.end == End::RangeStart).count();
        assert_eq!(ends, 1, "limit {limit}");
        assert_eq!(pages.last().unwrap().end, End::RangeStart);
        assert!(pages.last().unwrap().next_cursor.is_none());
        let scan = pages.last().unwrap().scan.as_ref().unwrap();
        assert_eq!(scan.scanned_from_ms, 12, "the range's own start");
    }
}

#[test]
fn a_range_with_no_event_in_it_is_one_empty_page_that_says_range_start() {
    let fx = Fx::new();
    rows(&fx, (10..=20).map(|t| (t, true)));
    let scope = scope_with(Filter::default(), Some((100, 200)));
    let page = fx.page_scoped(&scope, None, 10);
    assert!(page.events.is_empty());
    assert_eq!(page.end, End::RangeStart);
    assert_eq!(page.next_cursor, None);
}

#[test]
fn a_filter_without_a_range_never_ends_at_a_range_start() {
    let fx = Fx::new();
    rows(&fx, (1..=10).map(|t| (t, t % 2 == 0)));
    let scope = scope_with(host_filter(&["hit"]), None);
    let pages = fx.all_pages_scoped(&scope, 2);
    assert!(pages.iter().all(|p| p.end != End::RangeStart));
    assert_eq!(pages.last().unwrap().end, End::OldestRecorded);
}

#[test]
fn a_cursor_is_refused_when_it_is_outside_the_range() {
    let fx = Fx::new();
    rows(&fx, (10..=20).map(|t| (t, true)));
    let scope = scope_with(Filter::default(), Some((12, 18)));
    let page = fx.page_scoped(&scope, None, 2);
    let inside = page.next_cursor.unwrap();
    for ts in [11, 18, 19, 100] {
        let out = Cursor {
            ts_ms: ts,
            ..inside
        };
        assert!(
            matches!(
                fx.read_scoped(&scope, Some(out), 2),
                Outcome::InvalidRequest
            ),
            "ts {ts}"
        );
    }
    assert!(matches!(
        fx.read_scoped(
            &scope,
            Some(Cursor {
                ts_ms: 12,
                ..inside
            }),
            2
        ),
        Outcome::Page(_)
    ));
}

// --- the cursor's binding to its filter -------------------------------------

fn scoped_read(fx: &Fx, scope: &Scope, cursor: Option<Cursor>, digest: Option<String>) -> Outcome {
    read_page_scoped(
        &Request { cursor, limit: 2 },
        Scoped {
            scope: scope.clone(),
            cursor_digest: digest,
        },
        &fx.ctx(),
    )
}

#[test]
fn a_cursor_is_bound_to_its_filter() {
    let fx = Fx::new();
    rows(&fx, (1..=40).map(|t| (t, true)));
    let a = scope_with(host_filter(&["hit"]), None);
    let b = scope_with(host_filter(&["miss"]), None);
    let cursor = fx.page_scoped(&a, None, 2).next_cursor.unwrap();
    let plain = scope_with(Filter::default(), None);
    let refused = |o: Outcome| matches!(o, Outcome::InvalidRequest);
    // Filter A's cursor under filter B (with A's digest, with B's, with none).
    assert!(refused(scoped_read(
        &fx,
        &b,
        Some(cursor),
        Some(a.digest())
    )));
    // A filtered request carrying a cursor with no digest.
    assert!(refused(scoped_read(&fx, &a, Some(cursor), None)));
    // An unfiltered request whose cursor has one.
    assert!(refused(scoped_read(
        &fx,
        &plain,
        Some(cursor),
        Some(a.digest())
    )));
    // A digest with no cursor at all.
    assert!(refused(scoped_read(&fx, &a, None, Some(a.digest()))));
    // The right pairs are served.
    assert!(matches!(
        scoped_read(&fx, &a, Some(cursor), Some(a.digest())),
        Outcome::Page(_)
    ));
    assert!(matches!(
        scoped_read(&fx, &plain, Some(cursor), None),
        Outcome::Page(_)
    ));
}

#[test]
fn a_range_is_part_of_the_binding() {
    let fx = Fx::new();
    rows(&fx, (1..=40).map(|t| (t, true)));
    let a = scope_with(Filter::default(), Some((1, 40)));
    let b = scope_with(Filter::default(), Some((1, 41)));
    let cursor = fx.page_scoped(&a, None, 2).next_cursor.unwrap();
    assert!(matches!(
        scoped_read(&fx, &b, Some(cursor), Some(a.digest())),
        Outcome::InvalidRequest
    ));
}

// --- unfiltered reads are untouched -------------------------------------------

#[test]
fn an_unfiltered_scope_reads_the_old_path_and_adds_nothing_to_the_page() {
    let fx = Fx::new();
    rows(&fx, (1..=50).map(|t| (t, true)));
    let plain = scope_with(Filter::default(), None);
    let old = fx.all_pages(7);
    let new = fx.all_pages_scoped(&plain, 7);
    assert_eq!(old, new);
    for page in &new {
        assert!(page.scan.is_none());
        let json = serde_json::to_value(page).unwrap();
        for key in [
            "filter",
            "range",
            "examined",
            "matched",
            "scannedFromMs",
            "scannedToMs",
        ] {
            assert!(json.get(key).is_none(), "{key} on an unfiltered page");
        }
    }
}

#[test]
fn a_filtered_page_serialises_what_it_scanned() {
    let fx = Fx::new();
    rows(&fx, (1..=10).map(|t| (t, t > 5)));
    let scope = scope_with(host_filter(&["hit"]), Some((2, 9)));
    let page = fx.page_scoped(&scope, None, 100);
    let json = serde_json::to_value(&page).unwrap();
    assert_eq!(json["filter"], serde_json::json!({"hosts": ["hit"]}));
    assert_eq!(json["range"], serde_json::json!({"fromMs": 2, "toMs": 9}));
    assert_eq!(json["matched"], 3);
    assert_eq!(json["examined"], 7);
    assert_eq!(json["scannedFromMs"], 2);
    assert_eq!(json["scannedToMs"], 9);
    assert_eq!(json["end"], "RangeStart");
}

// --- cuts ----------------------------------------------------------------------

/// Prompts that make every duplicate lookup walk hundreds of entries, so a
/// zero statement budget cuts the fetch but not a small window.
pub(super) fn dense_prompts(fx: &Fx, ts: i64, n: usize) {
    fx.conn()
        .execute(
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < ?1) \
             INSERT INTO events (ts_ms, decided_ts_ms, prompt_outcome, dst_host, action, answered_by) \
             SELECT ?2, ?2, 'replied', 'hit.org', 'allow', 'gui' FROM c",
            params![i64::try_from(n).unwrap(), ts],
        )
        .unwrap();
}

#[test]
fn a_match_whose_own_fetch_is_cut_at_the_first_row_moves_nothing_and_is_too_expensive() {
    let mut fx = Fx::new();
    fx.limits.scan_window = 5;
    fx.limits.statement_budget = Duration::ZERO;
    // Three prompts that match, then 300 rows that do not (they also make the
    // prompts' duplicate lookups long enough to be cut).
    dense_prompts(&fx, 1_000, 3);
    rows(&fx, (0..300).map(|_| (999, false)));
    let scope = scope_with(host_filter(&["hit"]), None);
    // The window is [match, match, match, miss, miss]. The fetch is halved
    // down to the first match alone, which is cut too: nothing was delivered
    // and nothing is behind it, so not a page whose cursor jumped over the
    // matches the window saw. (The unfiltered path says the same of one row.)
    match fx.read_scoped(&scope, None, 8) {
        Outcome::Unavailable(u) => assert_eq!(u.kind, UnavailKind::TooExpensive, "{}", u.reason),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_scan_cap_page_with_matches_ends_at_the_last_row_stepped_not_the_last_match() {
    let mut fx = Fx::new();
    fx.limits.scan_window = 10;
    fx.limits.scan_rows_max = 20;
    rows(&fx, (1..=100).map(|t| (t, t >= 99)));
    let scope = scope_with(host_filter(&["hit"]), None);
    let page = fx.page_scoped(&scope, None, 5);
    let got: Vec<i64> = page.events.iter().map(|e| e.ts_ms).collect();
    assert_eq!(got, [100, 99]);
    assert_eq!(page.partial, Some(Partial::Scan));
    assert_eq!(cursor_key(&page), Some((81, 81)));
}

#[test]
fn a_cut_fetch_keeps_the_rows_before_the_first_undelivered_match() {
    let mut fx = Fx::new();
    fx.limits.scan_window = 3;
    fx.limits.statement_budget = Duration::ZERO;
    dense_prompts(&fx, 1_000, 600);
    // Two newer rows that do not match, then the prompts that do.
    let a = put(&fx, 3_000, None, Some("miss.org"), None, "allow");
    let b = put(&fx, 2_000, None, Some("miss.org"), None, "allow");
    let scope = scope_with(host_filter(&["hit"]), None);
    let page = fx.page_scoped(&scope, None, 5);
    assert!(page.events.is_empty());
    assert_eq!(page.partial, Some(Partial::Time));
    assert_eq!(page.end, End::More);
    // The window was [a, b, first prompt]: the cursor is `b`, so the prompt the
    // fetch could not deliver is read again by the next page.
    assert_eq!(cursor_key(&page), Some((2_000, b)));
    assert!(a > 0);
}

#[test]
fn a_filtered_page_whose_ledger_is_cut_is_kept_with_its_cursor() {
    let mut fx = Fx::new();
    rows(&fx, (1..=40).map(|t| (t, false)));
    fx.limits.query_deadline = Duration::ZERO;
    let scope = scope_with(host_filter(&["hit"]), None);
    let ctx = fx.ctx();
    let scoped = Scoped {
        scope,
        cursor_digest: None,
    };
    let mut read = Read::open_scoped(
        &Request {
            cursor: None,
            limit: 10,
        },
        Some(scoped),
        &ctx,
    )
    .unwrap_or_else(|o| panic!("{o:?}"));
    read.load_events().unwrap_or_else(|o| panic!("{o:?}"));
    read.load_ledger()
        .unwrap_or_else(|o| panic!("the frontier was lost with the ledger: {o:?}"));
    let Outcome::Page(page) = read.finish() else {
        panic!("a page")
    };
    assert!(page.events.is_empty());
    assert_eq!(page.partial, Some(Partial::Time));
    assert_eq!(page.end, End::More);
    assert_eq!(
        cursor_key(&page),
        Some((1, 1)),
        "the oldest row it examined"
    );
}

#[test]
fn a_ranged_read_whose_ledger_is_cut_is_more_not_range_start() {
    let mut fx = Fx::new();
    rows(&fx, (1..=40).map(|t| (t, false)));
    fx.limits.query_deadline = Duration::ZERO;
    let scope = scope_with(host_filter(&["hit"]), Some((0, 100)));
    let ctx = fx.ctx();
    let scoped = Scoped {
        scope,
        cursor_digest: None,
    };
    let mut read = Read::open_scoped(
        &Request {
            cursor: None,
            limit: 10,
        },
        Some(scoped),
        &ctx,
    )
    .unwrap_or_else(|o| panic!("{o:?}"));
    read.load_events().unwrap_or_else(|o| panic!("{o:?}"));
    read.load_ledger().unwrap_or_else(|o| panic!("{o:?}"));
    let Outcome::Page(page) = read.finish() else {
        panic!("a page")
    };
    // The range's start was reached, but the page is not the last word: the
    // ledger for its window is unknown, so a later page says it.
    assert_eq!(page.end, End::More);
    assert!(page.next_cursor.is_some());
}

#[test]
fn a_filtered_read_with_nothing_stepped_and_a_dead_ledger_is_still_unavailable() {
    let mut fx = Fx::new();
    fx.limits.query_deadline = Duration::ZERO;
    let scope = scope_with(host_filter(&["hit"]), None);
    let ctx = fx.ctx();
    let scoped = Scoped {
        scope,
        cursor_digest: None,
    };
    let mut read = Read::open_scoped(
        &Request {
            cursor: None,
            limit: 10,
        },
        Some(scoped),
        &ctx,
    )
    .unwrap_or_else(|o| panic!("{o:?}"));
    read.load_events().unwrap_or_else(|o| panic!("{o:?}"));
    assert!(matches!(read.load_ledger(), Err(Outcome::Unavailable(_))));
    fx.limits.query_deadline = Duration::from_secs(2);
}

#[test]
fn the_byte_bound_cuts_at_the_last_delivered_row_and_loses_nothing() {
    let mut fx = Fx::new();
    let path = "/".to_string() + &"a".repeat(3000);
    for ts in 1..=30 {
        put(&fx, ts, Some(&path), Some("hit.org"), None, "allow");
        put(&fx, ts, Some(&path), Some("miss.org"), None, "allow");
    }
    fx.limits.page_bytes = 12 * 1024;
    let scope = scope_with(host_filter(&["hit"]), None);
    let pages = fx.all_pages_scoped(&scope, 100);
    assert!(pages.len() > 3, "the bound made several pages");
    assert!(pages.iter().any(|p| p.partial == Some(Partial::Bytes)));
    let got = keys(&pages);
    assert_eq!(got.len(), 30, "every match once");
    assert!(got.windows(2).all(|w| w[0] > w[1]));
    for page in &pages {
        assert!(page.bytes <= 12 * 1024, "{}", page.bytes);
    }
}

// --- cancellation ----------------------------------------------------------------

#[test]
fn a_cancel_before_the_first_statement_and_between_open_and_read_is_cancelled() {
    let fx = Fx::new();
    rows(&fx, (1..=40).map(|t| (t, true)));
    let scope = scope_with(host_filter(&["hit"]), None);
    let ctx = fx.ctx();
    let scoped = || Scoped {
        scope: scope.clone(),
        cursor_digest: None,
    };
    let request = Request {
        cursor: None,
        limit: 10,
    };
    let mut read =
        Read::open_scoped(&request, Some(scoped()), &ctx).unwrap_or_else(|o| panic!("{o:?}"));
    fx.cancel.cancel();
    assert!(matches!(read.load_events(), Err(Outcome::Cancelled)));
    assert!(matches!(
        Read::open_scoped(&request, Some(scoped()), &ctx),
        Err(Outcome::Cancelled)
    ));
}

#[test]
fn a_cancel_that_lands_while_the_page_is_assembled_delivers_nothing() {
    let fx = Fx::new();
    rows(&fx, (1..=40).map(|t| (t, true)));
    let scope = scope_with(host_filter(&["hit"]), None);
    let ctx = fx.ctx();
    let scoped = Scoped {
        scope,
        cursor_digest: None,
    };
    let mut read = Read::open_scoped(
        &Request {
            cursor: None,
            limit: 10,
        },
        Some(scoped),
        &ctx,
    )
    .unwrap_or_else(|o| panic!("{o:?}"));
    read.load_events().unwrap_or_else(|o| panic!("{o:?}"));
    read.load_ledger().unwrap_or_else(|o| panic!("{o:?}"));
    let built = read.build().unwrap_or_else(|o| panic!("{o:?}"));
    fx.cancel.cancel();
    assert!(matches!(built.deliver(), Outcome::Cancelled));
}

#[test]
fn a_page_trimmed_to_fit_its_scan_view_ends_at_its_last_kept_event() {
    let mut fx = Fx::new();
    // Values of 125 to 128 characters, all inside every path: the page echoes
    // them back, which is what pushes it over a small byte bound.
    let values: Vec<String> = (125..=128).map(|n| "a".repeat(n)).collect();
    let path = format!("/{}", "a".repeat(1_400));
    for ts in 1..=12 {
        put(&fx, ts, Some(&path), Some("h"), None, "allow");
    }
    fx.limits.page_bytes = 8 * 1024;
    let filter = Filter {
        apps: Some(values),
        ..Filter::default()
    };
    let scope = scope_with(filter, None);
    let pages = fx.all_pages_scoped(&scope, 100);
    let got = keys(&pages);
    assert_eq!(got.len(), 12, "every match once");
    assert!(got.windows(2).all(|w| w[0] > w[1]));
    assert!(pages.iter().any(|p| p.partial == Some(Partial::Bytes)));
    for page in &pages {
        let json = serde_json::to_vec(page).unwrap().len();
        assert!(json <= 8 * 1024, "{json} bytes really");
        assert!(page.bytes <= 8 * 1024, "{}", page.bytes);
    }
}

#[test]
fn the_page_bound_counts_the_scan_view_it_carries() {
    let fx = Fx::new();
    let path = format!("/{}", "a".repeat(600));
    put(&fx, 5, Some(&path), Some("h"), None, "allow");
    let values: Vec<String> = (125..=128).map(|n| "a".repeat(n)).collect();
    let big = Filter {
        apps: Some(values),
        ..Filter::default()
    };
    let small = Filter {
        apps: strs(&["a"]),
        ..Filter::default()
    };
    let big = fx.page_scoped(&scope_with(big, None), None, 10);
    let small = fx.page_scoped(&scope_with(small, None), None, 10);
    assert_eq!(big.events, small.events);
    // The echo of four 128-character values is over 500 bytes wider.
    assert!(
        big.bytes >= small.bytes + 500,
        "big {} against small {}",
        big.bytes,
        small.bytes
    );
    let json = serde_json::to_vec(&big).unwrap().len();
    assert!(
        json <= big.bytes,
        "{json} bytes really, {} counted",
        big.bytes
    );
}
