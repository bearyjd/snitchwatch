//! H03-1b: the filtered read.
//!
//! A filtered or ranged read pages by a **scan frontier**: its cursor means
//! "every event at or after this key, back to the range end, has been
//! examined", not "the last row returned". Each step is two statements: a
//! *window* statement that steps up to `scan_window` index entries and says
//! which match, then a *fetch* of the matched ids' full rows. A page always
//! moves the cursor, even when it delivers no event.
//!
//! The frontier is the last row the window **stepped**, which is exact even
//! when the budget cuts the window part-way: the rows come in `ORDER BY`
//! order, with the filter as a per-row select-list expression, and no sorter
//! sits between the index and the reader (tested). When the page fills on a
//! match, the frontier is that match instead, so the next page starts right
//! after it. A cut **fetch** delivers none of its window's matches, so then the
//! frontier falls back to the last non-matching row before the first of them.
//!
//! This is a child of [`super`], so it sees the private [`Read`] and
//! [`Collect`]; nothing here writes, sleeps or exists only for a test.

use serde::Serialize;

use super::{before_statement, stopped, Collect, EventView, Outcome, Partial, Read, Request};
use crate::history::reader_filter::{Filter, Range, Scope};
use crate::history::reader_sql::{fetch_events, window_chunk, Stepped, Stop, DUPLICATE_PROBE_CAP};

/// A filter and range with the digest the request's cursor carried.
#[derive(Debug, Clone)]
pub(in crate::history) struct Scoped {
    pub scope: Scope,
    /// What the client's cursor said it was made under; the reader compares it
    /// with the scope's own digest.
    pub cursor_digest: Option<String>,
}

impl Scoped {
    /// A scope with neither a field nor a range reads the unfiltered path.
    pub(super) fn is_filtered(&self) -> bool {
        !self.scope.is_unfiltered()
    }
}

/// Refuses a cursor that does not belong to the request: another filter's, one
/// with no binding on a filtered request, a binding on an unfiltered one (or
/// on no cursor), or a position outside the range.
pub(super) fn admit(request: &Request, scoped: Option<&Scoped>) -> Result<(), Outcome> {
    let Some(s) = scoped else { return Ok(()) };
    let carried = s.cursor_digest.as_deref();
    let expected = s.is_filtered().then(|| s.scope.digest());
    let fits = match (request.cursor, carried, expected.as_deref()) {
        (None, None, _) | (Some(_), None, None) => true,
        (Some(c), Some(got), Some(want)) => got == want && s.scope.contains(c.ts_ms),
        _ => false,
    };
    if fits {
        Ok(())
    } else {
        Err(Outcome::InvalidRequest)
    }
}

/// What a filtered run has counted so far.
#[derive(Default)]
pub(super) struct Run {
    /// The cursor's key: the frontier has moved once it differs.
    start: Option<(i64, i64)>,
    /// Matches found, up to one past the page: the extra one only says "more".
    counted: usize,
    last_match: Option<(i64, i64)>,
    retried: bool,
    exhausted: bool,
}

/// What a filtered or ranged page says it scanned. Only on such pages; every
/// other page serialises exactly as before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanView {
    /// The normalised filter, echoed back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<Filter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<Range>,
    /// Index entries this request read.
    pub examined: usize,
    /// Matches this request found (one past the page counts, as "more").
    pub matched: usize,
    pub scanned_from_ms: i64,
    pub scanned_to_ms: i64,
}

/// A filtered read's frontier and what it scanned, carried to the page.
#[derive(Debug, Clone)]
pub(in crate::history) struct Scan {
    /// Every event at or after this key was examined; `None`: nothing was.
    pub frontier: Option<(i64, i64)>,
    /// The window ran out inside a range: its start was reached.
    pub range_reached: bool,
    /// What the view adds to the page, at its widest (the bound is on bytes).
    pub bytes: usize,
    view: ScanView,
}

impl Scan {
    fn new(view: ScanView, frontier: Option<(i64, i64)>, range_reached: bool) -> Self {
        let widest = ScanView {
            examined: usize::MAX,
            matched: usize::MAX,
            scanned_from_ms: i64::MIN,
            scanned_to_ms: i64::MIN,
            ..view.clone()
        };
        let bytes = serde_json::to_vec(&widest).map_or(4096, |v| v.len() + 2);
        Self {
            frontier,
            range_reached,
            bytes,
            view,
        }
    }

    /// The page's view. A page trimmed to fit ended at its last kept event.
    pub(in crate::history) fn into_view(self, trimmed_to: Option<&EventView>) -> ScanView {
        let mut view = self.view;
        if let Some(last) = trimmed_to {
            view.scanned_from_ms = last.ts_ms;
        }
        view
    }
}

/// What one window's rows added to the run.
struct Walk {
    /// Ids of the window's matches this page keeps (at most up to its limit).
    ids: Vec<i64>,
    /// The last row before the window's first match: all behind it is settled
    /// even if the fetch fails.
    safe: Option<(i64, i64)>,
    last: Option<(i64, i64)>,
    /// The page's `limit + 1`-th match was seen: the page is full.
    full: bool,
}

fn walk(run: &mut Run, rows: &[Stepped], limit: usize) -> Walk {
    let mut w = Walk {
        ids: Vec::new(),
        safe: None,
        last: None,
        full: false,
    };
    for r in rows {
        let key = (r.ts_ms, r.id);
        if r.matched {
            run.counted += 1;
            if run.counted > limit {
                w.full = true;
                break;
            }
            run.last_match = Some(key);
            w.ids.push(r.id);
        } else if w.ids.is_empty() {
            w.safe = Some(key);
        }
        w.last = Some(key);
    }
    w
}

/// A window the budget cut before it stepped a row, with nothing behind it:
/// retry it once, unchanged, for a cold page cache. The window is never
/// shrunk (a smaller `LIMIT` does not make the seek or one row cheaper).
fn retry_first(run: &mut Run, stepped: usize, stop: Option<&Stop>, moved: bool) -> bool {
    let cut = matches!(stop, Some(Stop::Statement));
    if stepped == 0 && cut && !moved && !run.retried {
        run.retried = true;
        return true;
    }
    false
}

impl Read<'_> {
    /// Up to a page of matching events, newest first, with the scan frontier.
    pub(super) fn load_filtered(&mut self) -> Result<(), Outcome> {
        let Some(scoped) = self.scoped.clone() else {
            return Err(Outcome::InvalidRequest);
        };
        let limit = self
            .request
            .limit
            .clamp(1, self.ctx.bounds().events_per_page.max(1));
        let start = self.request.cursor.map(|c| (c.ts_ms, c.id));
        let mut run = Collect {
            limit,
            after: start,
            filtered: true,
            scan: Run {
                start,
                ..Run::default()
            },
            ..Collect::default()
        };
        while self.step_filtered(&mut run, &scoped.scope)? {}
        let range = scoped.scope.range();
        let reached = run.scan.exhausted && range.is_some();
        let to = self
            .request
            .cursor
            .map_or_else(|| range.map_or(self.ctx.now_ms, |r| r.to_ms), |c| c.ts_ms);
        let from = match (reached, range) {
            (true, Some(r)) => r.from_ms,
            _ => run.after.map_or(to, |k| k.0),
        };
        let view = ScanView {
            filter: scoped.scope.echo(),
            range,
            examined: run.scanned,
            matched: run.scan.counted,
            scanned_from_ms: from,
            scanned_to_ms: to,
        };
        self.loaded.scan = Some(Scan::new(view, run.after, reached));
        self.loaded.events = run.rows;
        Ok(())
    }

    /// One window and the fetch of its matches. `Ok(true)`: read on.
    fn step_filtered(&mut self, run: &mut Collect, scope: &Scope) -> Result<bool, Outcome> {
        let limits = self.ctx.bounds();
        if run.statements > 0 && self.control.deadline_passed() {
            return self.cut_scan(Partial::Time, run);
        }
        if run.scanned >= limits.scan_rows_max {
            return self.cut_scan(Partial::Scan, run);
        }
        self.check()?;
        let want = limits
            .scan_window
            .max(1)
            .min(limits.scan_rows_max - run.scanned);
        let win = window_chunk(&self.conn, &self.control, run.after, want, scope);
        run.statements += 1;
        match &win.stop {
            Some(Stop::Cancelled) => return Err(Outcome::Cancelled),
            Some(fail @ Stop::Fail { .. }) => return Err(stopped(fail.clone())),
            _ => {}
        }
        // A cancel or a control operation between the two statements.
        self.check()?;
        let stepped = win.rows.len();
        run.scanned += stepped;
        let moved = run.after != run.scan.start;
        if retry_first(&mut run.scan, stepped, win.stop.as_ref(), moved) {
            return Ok(true);
        }
        let before = (run.scan.counted, run.scan.last_match);
        let w = walk(&mut run.scan, &win.rows, run.limit);
        match self.fetch_matches(&w.ids) {
            Ok(rows) => {
                run.after = if w.full {
                    run.scan.last_match
                } else {
                    w.last.or(run.after)
                };
                if !self.take_rows(run, rows)? {
                    // The byte bound: the frontier is the last row delivered.
                    run.after = run.rows.last().map(|r| (r.ts_ms, r.id)).or(run.scan.start);
                    return self.cut_scan(Partial::Bytes, run);
                }
            }
            Err(Stop::Cancelled) => return Err(Outcome::Cancelled),
            Err(fail @ Stop::Fail { .. }) => return Err(stopped(fail)),
            Err(stop) => {
                // Nothing of this window's matches was delivered: forget them
                // and stop behind the first.
                (run.scan.counted, run.scan.last_match) = before;
                run.after = w.safe.or(run.after);
                return self.on_scan_stop(stop, run);
            }
        }
        if w.full {
            self.loaded.more = true;
            return Ok(false);
        }
        match win.stop {
            Some(stop) => self.on_scan_stop(stop, run),
            None if stepped < want => {
                run.scan.exhausted = true;
                Ok(false)
            }
            None => Ok(true),
        }
    }

    /// The matched ids' rows; a statement that cannot run for want of time is
    /// a cut like any other.
    fn fetch_matches(&self, ids: &[i64]) -> Result<Vec<EventView>, Stop> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        before_statement(&self.control)?;
        fetch_events(&self.conn, &self.control, DUPLICATE_PROBE_CAP, ids)
    }

    fn on_scan_stop(&mut self, stop: Stop, run: &Collect) -> Result<bool, Outcome> {
        match stop {
            Stop::Cancelled => Err(Outcome::Cancelled),
            Stop::Statement | Stop::Deadline => self.cut_scan(Partial::Time, run),
            Stop::Busy => self.cut_scan(Partial::Busy, run),
            fail @ Stop::Fail { .. } => Err(stopped(fail)),
        }
    }

    /// Ends the page early with an older page to follow. A filtered cut is a
    /// page whenever the frontier has moved, whatever it delivered; with no
    /// frontier movement it is the unfiltered cut's answer (try again, or too
    /// expensive: the first window could not be read at all).
    fn cut_scan(&mut self, why: Partial, run: &Collect) -> Result<bool, Outcome> {
        if run.after == run.scan.start {
            return self.cut(why, run);
        }
        self.loaded.partial = Some(why);
        self.loaded.more = true;
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(ts: i64, id: i64, matched: bool) -> Stepped {
        Stepped {
            ts_ms: ts,
            id,
            matched,
        }
    }

    #[test]
    fn the_first_window_is_retried_once_and_only_when_nothing_moved_or_was_stepped() {
        let cut = Some(Stop::Statement);
        let mut run = Run::default();
        assert!(retry_first(&mut run, 0, cut.as_ref(), false));
        assert!(!retry_first(&mut run, 0, cut.as_ref(), false), "once");
        for (stepped, stop, moved) in [
            (1, Some(Stop::Statement), false),
            (0, Some(Stop::Statement), true),
            (0, Some(Stop::Deadline), false),
            (0, Some(Stop::Busy), false),
            (0, None, false),
        ] {
            let mut fresh = Run::default();
            assert!(!retry_first(&mut fresh, stepped, stop.as_ref(), moved));
            assert!(!fresh.retried);
        }
    }

    #[test]
    fn the_walk_counts_one_past_the_limit_and_stops_before_it() {
        let rows = [
            step(9, 9, false),
            step(8, 8, true),
            step(7, 7, false),
            step(6, 6, true),
            step(5, 5, true),
            step(4, 4, false),
        ];
        let mut run = Run::default();
        let w = walk(&mut run, &rows, 2);
        assert_eq!(w.ids, [8, 6]);
        assert!(w.full);
        assert_eq!(run.counted, 3, "the third is only counted");
        assert_eq!(run.last_match, Some((6, 6)), "the page ends at the second");
        assert_eq!(w.safe, Some((9, 9)), "behind the first match");
        assert_eq!(w.last, Some((6, 6)));
    }

    #[test]
    fn a_window_with_fewer_matches_than_the_limit_ends_at_its_last_row() {
        let rows = [step(9, 9, true), step(8, 8, false), step(7, 7, false)];
        let mut run = Run::default();
        let w = walk(&mut run, &rows, 5);
        assert!(!w.full);
        assert_eq!((w.ids.len(), run.counted), (1, 1));
        assert_eq!(w.last, Some((7, 7)));
    }
}
