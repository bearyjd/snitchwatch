# H03-3c: History filter bar, range picker, status line and a11y guards (QML)

Spec: `docs/superpowers/specs/2026-12-19-h03-server-side-history-filters.md`
("GUI surface", test plan 11; OD1, OD2, OD4, OD7). Depends on H03-3a (parser,
merged) and H03-3b (controller, merged). QML, tests and a demo screenshot
only: no parser or controller logic, no bridge change, no wire change.

## Goal

The History page asks the bridge to filter and range-search when it offers
`historyFilterV1`, through one search field in the Connections chip grammar
(`app:`, `host:`, `port:`, `verdict:`, `answered:`, `proto:`, `rule:`), a time
range control and a status line. On a bridge without the capability the page
is exactly today's, with a plain note saying why the new controls are absent.

## Files

| File | Change |
|---|---|
| `qml/HistorySearchBar.qml` (new) | search field, read-only chips, problem lines, "Add filter" row, Clear, help text, status line, "Search older"; emits `searchRequested` / `olderRequested` (test seams) and calls `controller.setSearch` / `older` |
| `qml/HistoryRangeBar.qml` (new) | range presets and a custom from/to (local time, to excluded), with its own problem line |
| `qml/HistoryPage.qml` | gates the three ad-hoc fields, `matches()` and the client-side "Find older match" on `!controller.filterAvailable`; hosts the bar; hides the "no matching events" line when the status line speaks |
| `qml/ScreenshotRunner.qml`, `qml/main.qml` | two demo-mode shots, "history-filter" and "history-filter-custom" (controller seeded with state; demo mode has no bridge) |
| `build.rs`, `tests/qml_guard_support/sources.rs` | the two new QML files (build list; the all-QML guard list) |
| `tests/history_filter_bar_qml.rs` (new) | chip display, problem chips, status and zero-match text, fallback, add-row quoting, range validation |
| `tests/history_keyboard_qml.rs` + `tests/probes/history_keyboard_probe.qml` | Q01 guards: Tab itinerary, names, Space/Enter on the new controls |

## Design

- **Source of truth is the text.** The field's text goes to
  `controller.setSearch(text, range, fromMs, toMs)` on every change (the
  controller debounces 300 ms, OD6) and parsing stays in Rust. The chips come
  from `controller.searchJson` (`chips`, `state`, `text`, `canSearchOlder`,
  `gapsNote`); QML only draws them.
- **Chips are read-only in this PR.** `HistoryChip` has no byte spans (3a's
  tracked item), so removing one in place would need a QML re-serialiser.
  Instead: the field is the editing surface, "Add filter" appends a
  `kind:value` term (quoted when it has whitespace; a value with a quote is
  refused with a message, the grammar has no escape), "Clear filter" empties
  it. Chips are static text with an explicit reading ("app contains
  firefox"), never Tab stops that do nothing.
- **Wording.** `app:` and `host:` chips read "contains", and the help line
  says matching is substring and "case-insensitive for A-Z" (OD2) and that a
  host term is not domain matching.
- **Range.** Presets all / last hour / 24 h / 7 d (resolved once per search in
  Rust) and a custom start and end typed as local `yyyy-MM-dd HH:mm`, the end
  not included (OD5). QML checks only what it must to avoid a silent clamp (a
  bad format, start not before end, an end more than a day ahead, a start
  before 1970); on a problem it still calls `setSearch` with an empty span,
  which the controller treats as Blocked (nothing is searched), and says why
  inline.
- **Capability gate and fallback.** `controller.filterAvailable` false: the
  Application / Destination / Verdict / Time fields, `matches()` and "Find
  older match" are today's, byte for byte, and a note says range and the new
  terms need a newer bridge. True: those are hidden (not Tab stops) and
  `matches()` is true for every row, because the bridge already filtered.
- **Status line.** The text is the controller's ("Showing matches between T1
  and T2 · N checked", "No matches between ... Search older?", busy, too
  slow, invalid, blocked); "Search older" shows only when `canSearchOlder`
  and calls `controller.older()`. Gap rows and their causes are untouched; the
  controller's gap note ("During this span, recording had gaps.") is shown
  under the status.
- **Page sync.** The bar re-sends its text and range when the capability
  appears (a reconnect, or the page re-created), so the field and the scope
  never disagree.

## Tests (written first, each guard mutation-checked)

`history_filter_bar_qml.rs`: server mode hides the old fields and shows the
bar; fallback shows the old fields and the note and the bar is absent;
`searchRequested` per edit with the range name; add-row quoting and refusals;
chip and problem display including `country:`; status, zero-match with and
without "Search older", blocked, gap note; "no matching events" hidden when
the status speaks; range presets, custom prefill, each custom problem.
`history_keyboard_probe.qml`: exact Tab itinerary in server mode (empty,
with text, add row open, custom range), every new control named, Space on
"Add filter…", "Clear filter", "Search older"; the existing fallback
itineraries unchanged.

## Not verified / risks

- Offscreen Qt proves the order and names Qt reports, not Orca or the look on
  a desktop session. The screenshot is demo state with seeded controller
  properties, not a live bridge.
- Chip removal in place is not here (see above).
- `history_qml.rs` and the existing keyboard itineraries run unmodified: they
  are the fallback regression.

## Wire / capability impact

None. `historyFilterV1` is only read (through `controller.filterAvailable`).
No bridge message, no new capability string, no consent wording change.
