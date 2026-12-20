# H03-3a: shared chip grammar, History terms, wire-filter builder and range model

Spec: `docs/superpowers/specs/2026-12-19-h03-server-side-history-filters.md`
("GUI surface", "Matching verdict: in the GUI", OD1, OD2, OD8).
Depends on H03-2 (merged) for the wire field names. Rust only, in
`crates/snitchwatch-kirigami`. No QML, no `history_controller` change, no
change to the live Connections search.

## Goal

Give the History filter bar a Rust parser so the next PR (H03-3b: QML and
controller) only wires it up. The chip grammar is shared with Connections, and
the History side turns typed terms into the `historyQuery` `filter` and a
time-range choice into `range`, with the bridge's bounds mirrored client-side
so a bad term is a problem chip instead of an `invalidRequest`.

## Files

| File | Change |
|---|---|
| `src/chip_grammar.rs` (new) | `Token`, `tokenize`, `split_tokens` moved out of `connections/filter.rs` unchanged; the prefix lists (`SHARED_PREFIXES`, `HISTORY_PREFIXES`) |
| `src/connections/filter.rs` | the moved code removed, imported back so `chips.rs` and the unmodified tests resolve the same names; `TERM_PREFIXES` is the shared list |
| `src/history_filter.rs` + `history_filter/tests.rs` (new) | `parse_history_terms` -> `HistoryTerms { filter (private), chips }`, `wire() -> Wire::{Unfiltered, Filter, Blocked}`, `chips_json`, `sendable` |
| `src/history_range.rs` + `history_range/tests.rs` (new) | `RangeChoice`, `resolve(choice, now_ms)` |
| `src/lib.rs` | three `pub mod` lines |
| `snitchwatch-bridge/src/history/dormant_tests.rs` | four `HOOK_FILES` entries: the parser's files may name `history::reader_scope` (the read-side `Filter`/`Range`) and nothing else of `history` |

No Cargo change: the filter type is the bridge's own
`snitchwatch_bridge::history::reader_scope::{Filter, Range}`, so the JSON shape
is the real one, and `ReadScope::new` is the oracle in the tests.

## Design

- **Shared grammar.** Only tokenising moves. What a term *means* stays with
  each page. Connections keeps its own `Term` enum, its `parse_verdict`
  (row-store verdicts) and its chips; `answered:`, `proto:`, `rule:` are not
  Connections prefixes, so there they stay free text exactly as before.
- **Terms to filter.** OR within a field, AND across fields (OD1), in query
  order.
  - `app:`/`host:` -> `apps`/`hosts`, as typed, "contains" (OD2), ASCII case
    folding only.
  - `port:` -> `ports`; `answered:` -> `answeredBy` (the six stored values,
    any case); `proto:` -> `protocols` (lowercased); `rule:` -> `rules`
    (case kept).
  - `verdict:allow` -> `[allow, default-allow]`; `verdict:deny` ->
    `[deny, default-deny, blocklist]` (aliases `allowed`/`denied` as in
    Connections). `pending` and `blocklist` are not History verdicts in the
    spec: they are blocking problem chips (a recommendation I took; see risks).
  - `country:` -> problem chip "country: is not available in history.", not
    sent, not blocking.
- **Problems.** A term the bridge would refuse (bad port, unknown value, too
  long, field or total cap, empty value) is a problem chip, is **not** in the
  filter, and **blocks** the search: a typo must not silently show every
  event. Free text and unknown prefixes are blocking text chips (history has
  no free-text search). A repeated term is sent once and flagged without
  blocking, as is `country:`. So `HistoryTerms::filter` is always inside the
  bridge's bounds, and the caller asks `sendable()`.
- **Bounds mirrored** (`reader_filter.rs`): 4 values for `apps`/`hosts`, 8
  elsewhere, 24 in all (a verdict counts the actions it expands to), 1-128
  characters for substring values (characters, not bytes), `proto` 1-16,
  `rule` 1-256, ports 0-65535, no duplicates, no empty.
- **Range.** `RangeChoice::{LastHour, Last24Hours, Last7Days, All, Custom}` and
  `resolve(choice, now_ms)`: pure, the clock injected. Presets are
  `[now - span, now + 1)` (from inclusive, to exclusive, so an event stamped
  `now` is inside); `All` is no range. A custom end past `now + 1 day` and a
  start below 0 are clamped and reported (`clamped`); after clamping,
  `from >= to` is `RangeProblem::Order`, or `TooFarAhead` when the span was
  ordered as typed but starts at or past the latest end. The latest end is a
  day past the clock less a minute's margin, because the range is resolved once
  and a clock stepping back between pages must not push it past the bridge's
  bound. A caller must resolve once per search
  and keep the result: the bridge binds a cursor to its range.
- **No value in a log line.** Neither module logs. Both `Debug` impls print
  shapes and counts only, and problem texts name no value. Tests assert both,
  and that the sources contain no logging macro.

## Tests (written with the code; mutation-checked)

- Connections regression: the existing `connections/filter` and `chips` tests
  run unmodified; new tests show `answered:`/`proto:`/`rule:` stay free text
  there.
- History terms: every field's wire name and exact JSON, verdict mapping and
  aliases, union, quoted values, colons in values, country, empty values, text
  chips, unclosed quote, bad ports.
- Bounds: every cap at and one past its limit, character vs byte counting, the
  total including verdict expansion, repeats, ASCII-only folding.
- Agreement with the bridge: every sendable result passes `ReadScope::new`;
  a hand-built over-cap filter does not (the check is not vacuous); the
  range's `+1 day` limit is probed against the bridge at the exact edge.
- Range: presets, epoch floor, pre-epoch clock, custom pass-through, order,
  clamps, extremes (`i64::MIN`/`MAX`), agreement with the bridge.
- Logging: canary values absent from `Debug`; no logging macro in the sources.

## Review fixes (PR #500)

- The dormant guard widened on purpose (above): the parser needs the bridge's
  own `Filter`/`Range`.
- `wire()` is three-state so a blocked query cannot be written as "no
  filter"; `filter` is private. A text that is only `country:` is
  `Unfiltered` (all history), as its non-blocking chip says. **H03-3b MUST**
  send nothing on `Blocked` and test it.
- A quote anywhere but around the whole value (`rule:a"b"c`) is a blocking
  chip; there is no literal-quote escape.
- The filter's JSON is capped at 3000 bytes so the whole `historyQuery` frame
  stays under the bridge's 4096.
- Only NUL is refused in a value (LIKE stops at it); tabs match literally.
- Known and tracked, not fixed here: `proto:` is matched case-sensitively by
  the bridge; the bridge accepts NUL in `apps`/`hosts`; `HistoryChip` has no
  byte spans yet (3b adds them if it removes a chip in place).

## Wire and capability impact

None. No message, field or capability is added, and nothing is sent: these are
pure functions the controller will call in H03-3b, only when the bridge has
offered `historyFilterV1`. "Unavailable on older bridge" is that PR's GUI state
(the fallback is today's client-side filtering, unchanged here).

## Risks

- Parsing drift from the bridge's bounds: mitigated by the `ReadScope`
  agreement tests; if the bridge changes a cap they fail.
- `verdict:blocklist` and `verdict:pending` are problem chips, not mapped. The
  spec lists only allow and deny. Mapping `blocklist` to `["blocklist"]` is a
  one-line follow-up if the owner wants it.
- Moving `tokenize` risks a Connections change: it moved byte for byte, and the
  existing tests (including the span test in `chips/tests.rs`) are untouched.
