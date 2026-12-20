# H03-3b: History controller server paging, capability gate, auto-continue, debounce and fallback

Spec: `docs/superpowers/specs/2026-12-19-h03-server-side-history-filters.md`
("Limits", "Cancellation", "Capability", "Failure states", "GUI surface":
fallback and status line; OD4, OD6, OD7). Depends on H03-2 (wire, merged) and
H03-3a (parser and range model, merged). `crates/snitchwatch-kirigami` only.

## Goal

`HistoryController` asks the bridge to filter and page when the bridge
advertised `historyFilterV1`, and keeps today's behaviour byte for byte when it
did not. The filter bar and range picker QML is H03-3c and is not here: this PR
exposes the invokable and the properties the page will need.

## Files

| File | Change |
|---|---|
| `src/history_search.rs` + `history_search/tests.rs` (new) | Qt-free search state: capability gate, request fields, zero-match auto-continue (cap 8), accumulated "checked" numbers, busy retry once, `tooExpensive` back-off, status line and gap note, `event_keys` |
| `src/history_controller.rs` | owns a `Search`; `filterAvailable` and `searchJson` properties; scoped `query`; auto-continue and scoped failures in `deliver`; a superseding send |
| `src/history_controller/search.rs` (new) | the `setSearch` invokable, debounce and busy-retry timers on the bridge runtime, status publishing (keeps the hotspot file under 800 lines) |
| `src/bridge_runtime.rs` | `history_filter` flag from `historyFilterV1`, `history_filter_session()`; cleared on connect and disconnect with the other history flags |
| `src/lib.rs` | `pub mod history_search;` |

No bridge change, no Cargo change, no QML change, no wire change (3a/H03-2
fixed it). The new capability string is only read here.

## Design

- **Capability gate.** `Search::fields` returns nothing unless the session
  advertised `historyFilterV1`; so no `filter` or `range` key is ever put on a
  request to a bridge without it (it would be `invalidRequest`). `setSearch`
  is a no-op there and the page keeps its client-side `matches()` and
  `searchLimit` 8 exactly as before.
- **Cursor.** The controller already keeps `page["next_cursor"]` verbatim as
  the older cursor, `filterDigest` included; nothing rebuilds it. A scope
  change (text or range) clears the pages and the newer trail and starts with
  no cursor. The range is resolved once per search (`history_range`), never
  between pages, because the bridge binds the cursor to it.
- **Auto-continue (OD4).** A page with `events: []`, `partial` Scan/Time/Busy,
  `end: More` and a `next_cursor`, answering a request that carried a filter or
  range, is not shown: the controller sends the next page with that cursor.
  At most 8 times per user action (a user action is a scope change, `older()`
  or `newer()`); the 9th zero-match page is shown with "No matches between T1
  and T2 (N events checked). Search older?" and `older()` is the "Search older"
  action. T1/T2/N are accumulated over the user action (T2 from the first
  page's `scannedToMs`, T1 from the last page's `scannedFromMs`, N the sum of
  `examined`). `end: RangeStart` (or any non-`More` end) stops paging.
  Auto-continued requests do not move `cursor` or the newer trail, so Newer
  re-runs the user's step, not one of its internal steps.
- **Debounce (OD6).** `setSearch` re-parses the chips at once, then 300 ms
  later (a tokio timer on the bridge runtime, carrying an epoch so a later edit
  supersedes it) commits the scope and sends a fresh query. No cancel message:
  the new `historyQuery` supersedes the in-flight one on the bridge, and the
  controller sends it past its own `busy` guard when the in-flight request is
  a query, so the old reply (different request id) is dropped. The debounce and
  the busy retry have **separate epochs** (in `Search`): a retry or an
  Older/Newer click must not cancel an edit that is waiting.
- **Failures (scoped queries only).** `busy`: retry the same request once after
  100 ms, then "Busy, try again". `tooExpensive`: "History is too slow to
  search right now" and a back-off (2 s, doubling to 30 s) during which scoped
  queries are not sent (an unscoped one, after the filter is cleared, is not
  held back); any page resets it. `invalidRequest`: "This filter
  isn't valid". `superseded`, `staleGeneration`, `cancelled`, `off`,
  `unavailable` and everything else go through today's branch.
- **Gaps (OD7).** `searchJson.gapsNote` is "During this span, recording had
  gaps." only when the page says `gapsScope: "window"` and has gap rows; it
  never mentions the filter or matches.
- **Evidence.** Unchanged: the key is built from the event row's own
  `(generation, ts_ms, id)`, via `event_keys`, never from `next_cursor`.
- **Status line.** `searchJson` = `{state, text, chips, canSearchOlder,
  examined, fromMs, toMs, gapsNote}`; the text uses local times formatted by
  Qt in the controller (the state machine takes the formatter, so tests need
  no Qt).

## Owner decisions taken (spec recommendations)

OD4 (empty page with frontier; auto-continue 8), OD6 (debounce 300 ms, no
cancel message), OD7 (gaps for the scanned window, labelled as such).

## Tests (written first; each guard mutation-checked)

Scripted fake bridge: a `Fake` that records every request and answers from a
script of page / outcome replies; the tests drive `Search` through it the way
`deliver` does.

1. capability off: no `filter`/`range` key on any request, whatever was set.
2. capability on: filter and range present with the 3a wire shape.
3. cursor and `filterDigest` echoed verbatim on the next request.
4. scope change: fresh query with no cursor.
5. 8 auto-continues then stop with the "Search older?" state; the cap resets
   on a user action; a page with events stops the run at once.
6. `RangeStart` / `OldestRecorded` stops paging, zero matches says no "older".
7. busy retried once, then "Busy, try again".
8. `tooExpensive` back-off: refused inside the window, allowed after, doubles,
   resets on a page.
9. `invalidRequest` text; the other outcomes are left to today's branch.
10. fallback: with the capability off the page is shown as is, never
    auto-continued.
11. `event_keys` ignore `next_cursor` and its digest.
12. gap note wording and its guard against naming the filter.
13. a busy retry or a user action while an edit waits does not lose the edit
    (separate epochs); a reset never lets an old timer fire; the back-off does
    not hold back an unscoped query.

## Not verified

No real bridge and no GUI run: the controller's Qt glue (timers, properties)
is covered by compile and by the Qt-free state machine's tests only. The
HistoryPage still filters client-side until 3c wires the bar.

## Risks

- `deliver` and `query` in `history_controller.rs` are a conflict hotspot
  (H02 just landed); the edits are kept small and the logic is in the new
  module.
- The capability flag sits next to `history_control` in `ConnectionState`; it
  must be cleared in both places that clear the others, or a reconnect to an
  older bridge would inherit it (a test in `bridge_runtime` asserts it).
