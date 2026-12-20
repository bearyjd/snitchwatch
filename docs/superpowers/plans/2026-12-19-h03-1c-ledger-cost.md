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
- OD3: no index, no schema change. If test 3b shows the caps unsafe they are
  tightened in this PR instead (see Risks and the PR body for numbers).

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
- 3b: rows with 4096-character paths, 253-character hosts and 45-character
  IPs, a filter with 4 x 128-character values per substring field that nearly
  matches and matches nothing. Wall clock and process CPU time are measured.
  Gate: the request ends in the deadline plus a margin; a page that ends cut
  with zero matches has stepped at least one row and its cursor is exactly the
  last row stepped; a cut before any row is `TooExpensive`.
- VM-step cost at depth with a range was added in 1b
  (`reader_frontier_cost_tests`); this PR does not repeat it.

Each new guard is mutation-checked (result in the PR body).

## Risks

- One `LIKE` cannot be interrupted, so one row's predicate can overrun the
  statement budget. The gate is behavioural, with loose time margins set from
  measurement.
- A window hi of `toMs` for a ranged read changes `window_hi_ms` for that
  page only; unranged and unfiltered are unchanged.
