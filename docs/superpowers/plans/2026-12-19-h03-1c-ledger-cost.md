# H03-1c: scanned-span ledger window, `gapsScope`, worst-case predicate cost gate

Spec: `docs/superpowers/specs/2026-12-19-h03-server-side-history-filters.md`,
sections "Window and ledger", "Risks" (predicate cost, ledger semantics), test
plan 3b and 8. Builds on H03-1a (filter, SQL) and H03-1b (frontier). Component A,
bridge only. This completes the H03-1 reader core: H03-2 (wire) must not merge
before it, because test 3b is the gate that the reader is safe to expose.

## Goal

1. A filtered or ranged page's window `[lo, hi]` is the **scanned span**, not
   the span of the events kept: from the frontier (or `fromMs` at `RangeStart`)
   up to the cursor (or `toMs`, or now). A zero-match page therefore has a
   window of real width, and the gap and session rows overlapping it are read
   and carried (after the events, same Unexplained-on-timeout behaviour).
2. Gaps are **not filtered** (OD7). Such pages carry `gapsScope: "window"`.
3. Measure the worst-case predicate cost and gate its behaviour.

## Wire and capability impact

None that a client can see yet. `read_page_scoped` still has no caller outside
tests. `gapsScope` is a new field of `ScanView`, which exists only on filtered
or ranged pages and is flattened into `Page`; H03-2 will carry it with the
other scan fields behind `historyFilterV1`. Unfiltered pages are byte for byte
what they were (existing reader tests pass unmodified). No GUI change.

## Decisions (spec recommendations; no owner answer on file)

- OD7: gaps under a filter are shown for the scanned window, labelled
  `gapsScope: "window"`, never filtered.
- OD3: no index, no schema change.
- Caps kept (OD2). Measured worst case is about 2.8 ms per row at the
  schema's full column lengths, so the trigger "milliseconds per row" fired and
  this is a decision, not an omission. What matters is the longest single
  statement: the budget (100 ms) is read at ticks of 100 VM operations (about
  2 worst-case rows), so a statement ends at about 110 ms, against the writer's
  250 ms busy timeout; the tick was 1,000 operations (about 70 ms of overrun,
  150 ms in all) until review. Ordinary rows cost about 5 microseconds.
  Tightening `SUBSTRING_CHARS_MAX` to 64 halves the cost and stays available
  as an owner call; it would change the OD2 numbers, so it is not done
  silently here.

## Design

`Loaded::lo_for(n)` for a page with a `scan`:

| Page | `lo` |
|---|---|
| trimmed to fit (`n < events.len()`) | last kept event's `ts_ms`, as unfiltered |
| every event kept, range start reached, nothing older | `fromMs` |
| every event kept, nothing older, no range | oldest of floor / ledger start, as unfiltered |
| every event kept, older exists | the frontier's `ts_ms` (zero matches included) |
| nothing stepped (no frontier) | `hi` |

`hi` for a filtered read is the cursor's `ts_ms`; with no cursor it is the
clock-or-newest head, capped at `toMs` when a range ends earlier (a range may
end up to a day past the clock; a future window would be labelled recorded).
It is set when the frontier is computed (`Scan` carries it) and used by
`load_ledger` in place of the events-derived head.

`ScanView` gains `gaps_scope: "window"` (`gapsScope` on the wire).

Unfiltered pages (`scan == None`) take the same code path as today.

## Files

- `history/reader_frontier.rs`: `Scan` gains `hi_ms` and the range start;
  `ScanView.gaps_scope`.
- `history/reader_page.rs`: `lo_for` takes the frontier.
- `history/reader.rs`: `load_ledger` takes `hi` from the scan.
- new `history/reader_ledger_scope_tests.rs` (test 8), new
  `history/reader_predicate_cost_tests.rs` (test 3b); both listed in `mod.rs`.
- spec: the "Window and ledger" text gains the `hi` cap at `toMs`/now.

## Tests (failing first)

- 8: a zero-match page across an outage carries the gap rows for the scanned
  window and `gapsScope: "window"`; its coverage tiles the window and no
  stretch under a gap, or under an unknown ledger, is `Recorded`.
- A zero-match page has a window wider than zero; a page with events past
  which the scan went on starts its window at the frontier, not the last event.
- `RangeStart` window starts at `fromMs`; a ranged head window ends at `toMs`
  (or now when sooner).
- Unfiltered pages carry no `gapsScope`; a range-only page does.
- 3b (measures thread CPU time, `CLOCK_THREAD_CPUTIME_ID`, not process time: the
  reader runs on the calling thread and a parallel test run would inflate the
  process figure): rows with 4096-character paths, 253-character hosts and
  39-character IPs (the schema's maxima, asserted with `length()`), a filter
  with 4 x 128-character values per substring field that nearly matches and
  matches nothing. Wall clock and thread CPU time are measured.
  Gate: the request ends in the deadline plus a margin; a page cut by the
  statement budget ends within the budget plus a margin and examined less than
  a window; a spent budget steps no more than a few rows; a writer with the
  250 ms busy timeout is never refused while worst-case reads run; a page that
  ends cut with zero matches has stepped at least one row and its cursor is
  exactly the last row stepped; a cut before any row is `TooExpensive`.
- Not verified end to end: "a first window cut before any row ends
  `TooExpensive` after one identical retry". The budget is read only at
  progress ticks of 100 VM operations, so a window statement is never cut
  before it steps a row; the branch is unreachable from a store. Its
  only coverage is the 1b unit test of `retry_first`. The 3b tests assert the
  reachable side: a cut window with zero matches always moves the frontier.
- VM-step cost at depth with a range was added in 1b
  (`reader_frontier_cost_tests`); this PR does not repeat it.

Each new guard is mutation-checked (result in the PR body).

## Risks

- One `LIKE` cannot be interrupted, so one row's predicate can overrun the
  statement budget. The gate is behavioural, with loose time margins set from
  measurement.
- A window hi of `toMs` for a ranged read changes `window_hi_ms` for that
  page only; unranged and unfiltered are unchanged.

## Review fixes (PR #497)

- Progress tick 1,000 -> 100 VM operations (`reader_sql.rs`): the overrun past
  the statement budget is a few rows, not a fraction of a window.
- 3b gates the writer-facing property: a cut page ends within the budget plus a
  margin and under one window; a spent budget steps at most a few rows; a
  writer with the 250 ms timeout is never refused during worst-case reads. The
  fixture now has the schema's full column lengths (the IP maximum is 39).
- `scannedFromMs`/`scannedToMs` stop at the window's upper edge (the clock), so
  a page has one upper edge. A range wholly after the clock carries no gap or
  session rows.
- Tracked, not fixed here: an unranged cursor read's upper edge is the client's
  cursor timestamp (cap it at H03-2 cursor admission); `RangeStart` vs
  `RetentionFloor` precedence for a range below the floor; a ledger timeout on a
  page that reached the range start reports `More` rather than `RangeStart`.
