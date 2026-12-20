//! H03-1c: the ledger window of a filtered or ranged page is the span the scan
//! covered (test 8), whatever the page's events say. Gaps are not filtered.

use std::time::Duration;

use super::ledger::GapCause;
use super::reader::*;
use super::reader_filter::Scope;
use super::reader_fixture::Fx;
use super::reader_frontier_tests::{host_filter, rows, scope_with};
use super::timeline::Kind;

/// Forty rows that never match, a recording session across them and an outage
/// in the middle of the stretch a short scan reaches.
fn outage_store(fx: &mut Fx) {
    fx.now_ms = 100;
    fx.live_session_start_ms = Some(1);
    fx.session(1);
    rows(fx, (1..=40).map(|t| (t, false)));
    fx.gap(10, 20, GapCause::UpstreamLoss, 3);
}

fn miss_scope() -> Scope {
    scope_with(host_filter(&["hit"]), None)
}

#[test]
fn a_zero_match_page_across_an_outage_carries_its_gap_rows_for_the_scanned_window() {
    let mut fx = Fx::new();
    outage_store(&mut fx);
    // The scan stops after 32 rows: ts 40 down to 9, the outage inside.
    fx.limits.scan_rows_max = 32;
    let page = fx.page_scoped(&miss_scope(), None, 10);
    assert!(page.events.is_empty());
    assert_eq!(page.partial, Some(Partial::Scan));
    assert_eq!(
        (page.window_lo_ms, page.window_hi_ms),
        (9, 100),
        "the scanned span, from the frontier to the clock"
    );
    assert_eq!(page.gaps.len(), 1, "{:?}", page.gaps);
    assert_eq!((page.gaps[0].start_ms, page.gaps[0].end_ms), (10, 20));
    let json = serde_json::to_value(&page).unwrap();
    assert_eq!(json["gapsScope"], "window");
    // The tiling covers the window, and the stretch under the outage says so.
    let c = &page.coverage;
    assert_eq!(c.first().unwrap().start_ms, 9);
    assert_eq!(c.last().unwrap().end_ms, 100);
    assert!(c.windows(2).all(|w| w[0].end_ms == w[1].start_ms), "{c:?}");
    assert!(c.iter().all(|s| s.kind != Kind::Unexplained), "{c:?}");
    let under: Vec<_> = c
        .iter()
        .filter(|s| s.start_ms >= 10 && s.end_ms <= 20)
        .collect();
    assert!(!under.is_empty());
    assert!(
        under.iter().all(|s| s.kind == Kind::Gap && s.session),
        "{under:?}"
    );
}

#[test]
fn gaps_are_not_filtered_a_filter_that_matches_nothing_still_sees_the_outage() {
    let mut fx = Fx::new();
    outage_store(&mut fx);
    fx.limits.scan_rows_max = 32;
    // Same outage, a filter that matches every row: the same rows come back.
    let all = scope_with(host_filter(&["miss"]), None);
    let none = fx.page_scoped(&miss_scope(), None, 100);
    let some = fx.page_scoped(&all, None, 100);
    assert_eq!(some.events.len(), 32, "every row it scanned matched");
    assert_eq!(none.gaps.len(), 1);
    assert_eq!(some.gaps.len(), 1);
    assert_eq!(none.gaps[0].count_min, some.gaps[0].count_min);
}

#[test]
fn a_page_whose_ledger_is_unknown_never_calls_the_scanned_window_recorded() {
    let mut fx = Fx::new();
    outage_store(&mut fx);
    // The deadline is spent after the first window: the ledger is not read.
    fx.limits.query_deadline = Duration::ZERO;
    let page = fx.page_scoped(&miss_scope(), None, 10);
    assert_eq!(page.partial, Some(Partial::Time));
    assert!(page.window_lo_ms < page.window_hi_ms, "a window of width");
    assert!(page.gaps.is_empty() && page.sessions.is_empty());
    assert!(
        page.coverage.iter().all(|s| s.kind == Kind::Unexplained),
        "{:?}",
        page.coverage
    );
}

#[test]
fn a_zero_match_page_has_a_window_of_width() {
    let mut fx = Fx::new();
    rows(&fx, (1..=40).map(|t| (t, false)));
    fx.now_ms = 100;
    fx.limits.scan_rows_max = 32;
    let page = fx.page_scoped(&miss_scope(), None, 10);
    assert!(page.events.is_empty());
    assert!(page.window_lo_ms < page.window_hi_ms, "{page:?}");
    // The next page starts at the cursor: its window is the cursor's instant
    // down to where it stopped, not the whole way up.
    let next = fx.page_scoped(&miss_scope(), page.next_cursor, 10);
    assert_eq!(next.window_hi_ms, page.window_lo_ms);
}

#[test]
fn a_page_the_scan_outran_starts_its_window_at_the_frontier_not_at_the_last_event() {
    let mut fx = Fx::new();
    fx.now_ms = 100;
    rows(&fx, (1..=40).map(|t| (t, t >= 39)));
    fx.limits.scan_rows_max = 32;
    let page = fx.page_scoped(&miss_scope(), None, 10);
    assert_eq!(page.events.len(), 2);
    assert_eq!(page.partial, Some(Partial::Scan));
    assert_eq!(
        page.window_lo_ms, 9,
        "everything down to ts 9 was examined, not only down to the match at 39"
    );
}

#[test]
fn a_range_start_window_begins_at_the_range_start_and_carries_the_gap_before_the_first_event() {
    let mut fx = Fx::new();
    fx.now_ms = 100;
    fx.live_session_start_ms = Some(1);
    fx.session(1);
    rows(&fx, (10..=20).map(|t| (t, false)));
    fx.gap(6, 8, GapCause::UpstreamLoss, 2);
    let scope = scope_with(host_filter(&["hit"]), Some((5, 18)));
    let page = fx.page_scoped(&scope, None, 10);
    assert_eq!(page.end, End::RangeStart);
    assert_eq!(page.window_lo_ms, 5, "the range's start");
    assert_eq!(
        page.window_hi_ms, 18,
        "the range's end, as it ends sooner than now"
    );
    assert_eq!(page.gaps.len(), 1, "{:?}", page.gaps);
}

#[test]
fn a_range_that_ends_after_the_clock_does_not_claim_the_future() {
    let mut fx = Fx::new();
    fx.now_ms = 100;
    fx.live_session_start_ms = Some(1);
    fx.session(1);
    rows(&fx, (10..=20).map(|t| (t, false)));
    let scope = scope_with(host_filter(&["hit"]), Some((5, 100 + 3_600_000)));
    let page = fx.page_scoped(&scope, None, 10);
    assert_eq!(page.window_hi_ms, 100, "now, not the range's end");
}

#[test]
fn an_unranged_filtered_read_that_reaches_the_oldest_row_keeps_the_unfiltered_end_window() {
    let mut fx = Fx::new();
    fx.now_ms = 100;
    fx.live_session_start_ms = Some(1);
    fx.session(1);
    rows(&fx, (10..=20).map(|t| (t, false)));
    fx.gap(3, 5, GapCause::UpstreamLoss, 1);
    let page = fx.page_scoped(&miss_scope(), None, 10);
    assert_eq!(page.end, End::OldestRecorded);
    assert_eq!(
        page.window_lo_ms, 1,
        "the oldest ledger row, as for any page"
    );
    assert_eq!(page.gaps.len(), 1);
}

#[test]
fn only_filtered_or_ranged_pages_say_what_their_gaps_cover() {
    let fx = Fx::new();
    rows(&fx, (1..=5).map(|t| (t, true)));
    let plain = serde_json::to_value(fx.page(None, 10)).unwrap();
    assert!(plain.get("gapsScope").is_none(), "{plain}");
    let unfiltered = fx.page_scoped(&scope_with(Default::default(), None), None, 10);
    let json = serde_json::to_value(&unfiltered).unwrap();
    assert!(json.get("gapsScope").is_none());
    let ranged = fx.page_scoped(&scope_with(Default::default(), Some((0, 10))), None, 10);
    assert_eq!(
        serde_json::to_value(&ranged).unwrap()["gapsScope"],
        "window"
    );
    let filtered = fx.page_scoped(&miss_scope(), None, 10);
    assert_eq!(
        serde_json::to_value(&filtered).unwrap()["gapsScope"],
        "window"
    );
}

#[test]
fn a_range_wholly_after_the_clock_carries_no_ledger_rows() {
    let mut fx = Fx::new();
    fx.now_ms = 100;
    fx.live_session_start_ms = Some(1);
    fx.session(1);
    rows(&fx, (10..=20).map(|t| (t, false)));
    // An outage that ended at the clock: outside the range, which starts after it.
    fx.gap(90, 100, GapCause::UpstreamLoss, 1);
    let scope = scope_with(host_filter(&["hit"]), Some((101, 120)));
    let page = fx.page_scoped(&scope, None, 10);
    assert!(page.gaps.is_empty(), "{:?}", page.gaps);
    assert!(page.sessions.is_empty(), "{:?}", page.sessions);
    assert!(page.events.is_empty());
}

#[test]
fn a_range_that_ends_after_the_clock_reports_the_scanned_span_up_to_the_clock() {
    let mut fx = Fx::new();
    fx.now_ms = 100;
    fx.live_session_start_ms = Some(1);
    fx.session(1);
    rows(&fx, (10..=20).map(|t| (t, false)));
    for range in [(5, 100 + 3_600_000), (100 + 10, 100 + 3_600_000)] {
        let scope = scope_with(host_filter(&["hit"]), Some(range));
        let page = fx.page_scoped(&scope, None, 10);
        let json = serde_json::to_value(&page).unwrap();
        let (from, to) = (&json["scannedFromMs"], &json["scannedToMs"]);
        assert_eq!(
            *to, page.window_hi_ms,
            "{range:?}: one upper edge, the clock"
        );
        assert!(
            from.as_i64() <= to.as_i64(),
            "{range:?}: scanned {from}..{to}, the future is not scanned"
        );
    }
}
