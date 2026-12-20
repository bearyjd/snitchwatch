# H03: server-side history filters and time range

Status: **Proposed design. Docs only, and no code is authorised by this
document.** Implementation needs its own plan and the owner's answers to the
[owner decisions](#owner-decisions).
Baseline: main `ff568a44` (2026-12-19), which includes PR 10b
(scoped retention and range delete).
Roadmap item: **H03** ("Multi-field AND/OR filters and time-range selection",
[roadmap](2026-10-24-competitive-feature-roadmap.md) line 157; dependency
"H01 indexes; retain current live search"). The live Connections search is
unaffected. Its chip grammar (`docs/superpowers/plans/2026-12-19-connections-filter-chips.md`)
is reused for input only.
This design builds on the
[connection history design](2026-10-27-connection-history-design.md) (D8 read
limits) and the PR 9 reader learnings in `.trail/learnings/2026-11-24-history-reader-*.md`.

## Goal

The History page can ask the bridge for "denied connections by `firefox` to
hosts containing `example.org` between 09:00 and 11:00 yesterday". Matching is
by substring, not by domain: `example.org` also matches `notexample.org` and
`example.org.attacker.net`, and the GUI labels the term "contains". The bridge answers with
correctly paged, bounded results and honest coverage. The GUI no longer
downloads up to eight unfiltered pages and filters them in QML.

## Non-goals

- **No free-form query language** and no arbitrary boolean trees. The shape is
  fixed: OR within one field, AND across fields.
- **No new stored fields.** `country:` cannot be filtered because history
  stores no country (D4 allowlist). The same goes for arguments (see C06).
- **No full-text index and no new SQLite extension.**
- **No new index in v1** (OD3). Filters are residual predicates over the
  existing `events_ts` ranges.
- **No change to the read safety model**: per-statement autocommit, the
  100 ms statement budget, the 2 s query deadline, reader slots, and the
  generation tokens.
- **No saved investigations or export** (H04).

## Current state (main `ff568a44`)

- **Request.** `historyQuery { requestId, cursor?, limit? }` is decoded with
  `deny_unknown_fields` (`crates/snitchwatch-bridge/src/ws_messages/history_wire.rs:114-123`,
  validated at `:169-181`). The cursor is `{generation, tsMs, id}` (`:11-17`).
  **An old bridge rejects any extra field as `InvalidRequest`**, so the new
  fields must be capability-gated.
- **Capabilities.** `historyV1`, `historyControlV1` and `historyScopedDeleteV1`
  are pushed only when the history service is connected
  (`crates/snitchwatch-bridge/src/ws_server.rs:274-280`). The constants live in
  `crates/snitchwatch-bridge/src/bridge_capabilities.rs:58-69`.
- **Reader limits** (`crates/snitchwatch-bridge/src/history/reader.rs:42-75`):
  200 events per page, 256 KiB per page, a 100 ms statement budget, a 2 s query
  deadline, a 512-entry `scan_window` per statement, a 20,000-entry
  `scan_rows_max` per query, and a 20 ms busy wait.
- **Seek SQL** (`crates/snitchwatch-bridge/src/history/reader_sql.rs:307-333`).
  A keyset page is **two statements**, `Ties` (`ts_ms = ?1 AND id < ?2`) and
  then `Older` (`ts_ms < ?1`), each a pure range on `events_ts`. That follows
  the learning `2026-11-24-history-reader-seeks-ties-as-two-index-ranges`: a
  row-value comparison looked fine in EXPLAIN but walked 50,000 ties. A
  VM-step test guards it (`history/reader_paging_tests.rs:110`).
- **Collection loop.** `Read::step` (`reader.rs:490-522`) runs one bounded
  statement at a time. `take_rows` advances `after` to the **last returned
  row** (`reader.rs:537`).
  - With no rows read, `cut()` turns a Scan or Time cut into `TooExpensive` (Time at `limit` 1 into too slow at one) and any other cut into try-again
    (`reader.rs:475-487`).
  - **With a filter, scanning 20,000 rows and matching none is a normal answer,
    not "too expensive"**, and today's cursor could not move past rows that were
    examined but not returned.
- **Window.** The page's low edge is derived from the last kept event
  (`history/reader_page.rs:112-125`). With zero events and more to come, the
  window has zero width.
- **Indexes.** `events_ts (ts_ms)` and `events_rule_hash (rule_hash)` exist
  (`history/schema.rs:88-89`), plus the partial `events_prompt_decided` used by
  the duplicate view (`history/correlation.rs:11-12`). There is no index on
  `process_path`, `dst_host`, `action` or `dst_port`. The schema is at version 5
  (`schema.rs:48`). Migrations run inside the page budget (`schema.rs:297-330`).
- **Stored enums.** Actions are `allow`, `deny`, `blocklist`, `default-allow`,
  `default-deny` and `pending-unanswered` (`history/record.rs:14-21`). Answered-by
  values are `rule`, `default`, `filter-paused`, `no-answer`, `gui` and
  `unknown` (`record.rs:24-31`).
- **Cancellation.** A new query on the same connection cancels the previous
  one. The previous query keeps its slot until its worker exits, and the new
  query is refused rather than queued (`history/reader_registry.rs:324-338`).
- **GUI today.** `HistoryPage.qml` filters each page client-side by app
  substring, destination substring, verdict and a time floor (`matches()`,
  `crates/snitchwatch-kirigami/qml/HistoryPage.qml:25-33`). To find older
  matches it fetches up to `searchLimit: 8` further pages one at a time
  (`:17`, `:42-66`).

## Threat model and privacy

- **Exposure is unchanged.** Filters select from data every authorised client
  can already page through in full (history D10). No new field is readable.
- **Who can ask:** any authenticated session with `historyFilterV1`, which on
  the system bridge means any `snitchwatch-ui` member, the same as `historyQuery`
  today.
- **New attack surface: SQL construction and cost.**
  - **Injection.** Filter values are user input that reaches SQL. Rule: **values
    only ever travel as bound parameters**, and SQL text is assembled only from
    fixed fragments chosen by which fields are present. A test asserts that
    canary values never appear in the SQL text.
  - **Cost amplification.** A sparse filter makes each statement examine
    window rows that return nothing. Every cost bound stays in index entries
    examined, not rows returned, so the existing budget, deadline and scan caps
    still bound a request. **The cost of the predicate itself is not counted by
    them**: the progress handler ticks every `TICK_OPS` VM operations
    (`reader_sql.rs:129`), and one `LIKE` is a single operation that cannot be
    interrupted. Its cost per row grows with column length times pattern
    length times the number of values, so those are capped (below) and a
    worst-case test measures them.
  - **Pattern abuse.** `LIKE` wildcards in user text (`%`, `_`) could widen a
    match or slow it down. They are escaped (below).
- **Logs** never contain filter values (they can contain paths and hosts).

## Proposed design

### Filter shape

AND across fields, OR within a field:

```json
{"action":"historyQuery","requestId":"hq-12","cursor":null,"limit":200,
 "filter":{
   "apps":["firefox","/usr/bin/curl"],
   "hosts":["example.org"],
   "ports":[443,8443],
   "actions":["deny","default-deny","blocklist"],
   "answeredBy":["rule","default"],
   "protocols":["tcp"],
   "rules":["deny-telemetry"]
 },
 "range":{"fromMs":1766080800000,"toMs":1766088000000}}
```

| Field | Match | Column(s) | Value bounds |
|---|---|---|---|
| `apps` | case-insensitive (ASCII) substring | `process_path` | 1–128 characters each, at most 4 values |
| `hosts` | case-insensitive (ASCII) substring of host **or** IP | `dst_host`, `dst_ip` | 1–128 characters each, at most 4 values |
| `ports` | exact | `dst_port` | `0..=65535` |
| `actions` | exact, from `record.rs:14-21` | `action` | known values only |
| `answeredBy` | exact, from `record.rs:24-31` | `answered_by` | known values only |
| `protocols` | exact, lowercase | `protocol` | 1–16 characters (`caps::PROTOCOL`) |
| `rules` | exact | `rule_name` | 1–256 characters (`caps::RULE_NAME`) |

- **Per field:** at most 8 values (4 for the substring fields `apps` and
  `hosts`, whose cost grows with every value), no duplicates, and an empty list
  is refused. An absent field means "any".
- **Per filter:** at most 24 values in total, so a statement carries at most
  24 + 4 bound parameters, far below SQLite's limit.
- **`range`:** `fromMs < toMs`, both in `0..=now + 1 day`, **from inclusive and
  to exclusive**. With a cursor, the cursor's `tsMs` must lie inside the range
  (`fromMs <= tsMs < toMs`), otherwise `invalidRequest`.
- **Unknown fields** inside `filter` or `range` are refused
  (`deny_unknown_fields`). The names follow the analysis export's existing
  `TimeWindow { from_ms, to_ms }` (`crates/snitchwatch-bridge/src/analysis_export/dto.rs:26-29`).
- **Matching `verdict:` in the GUI:** "allow" sends `actions: ["allow",
  "default-allow"]`, and "deny" sends `["deny", "default-deny", "blocklist"]`.
  The bridge only sees stored values.

### SQL rules

1. **SQL text is assembled from fixed fragments only.** One fragment per present
   field, joined with `AND`. Inside a field the values are OR-ed: `(c = ?n OR c = ?m)`
   for exact fields, and `(c LIKE ?n ESCAPE '\' OR …)` for substring fields.
   Parameter numbers are assigned positionally. No value byte is ever
   formatted into SQL.
2. **Substring patterns** are built in Rust: escape `\` → `\\`, `%` → `\%`,
   `_` → `\_`, then wrap as `%…%`, and bind. SQLite's `LIKE` is
   case-insensitive for ASCII only, and the GUI says "case-insensitive for
   A–Z". The `hosts` fragment is `(dst_host LIKE ?n ESCAPE '\' OR dst_ip LIKE
   ?n ESCAPE '\')`, reusing the same parameter.
3. **The time range only ever narrows the existing index ranges:**
   - `Head` with a range becomes `ts_ms < ?to AND ts_ms >= ?from`;
   - `Ties` becomes `ts_ms = ?c AND id < ?cid` (the cursor is already inside the
     range);
   - `Older` becomes `ts_ms < ?c AND ts_ms >= ?from`.

   Each stays a pure range on `events_ts`. Under the 2026-11-24 learning,
   EXPLAIN text is **not** accepted as proof. VM-step tests are required (see
   the test plan).
4. **Unfiltered, range-less queries keep today's SQL byte for byte.** A test
   compares `events_sql` output for the no-filter case with today's string.

### Paging with a scan frontier (the core change)

With a filter, the cursor means **"every event at or after this key, back to
`toMs`, has been examined"**, not "the last row returned". Each filtered step
is two statements:

1. **Window statement.** It uses the same seek ranges and `ORDER BY ts_ms DESC,
   id DESC LIMIT ?window`, but selects only `ts_ms, id, (<filter predicate>) AS m`.
   It reads from the base table `events` through the `events_ts` ranges, **not
   from the `history_events` view** that the unfiltered path reads
   (`reader_sql.rs:328`; the view is defined in `history/correlation.rs:31`
   and adds the correlated `possible_duplicate` column). SQLite's query
   flattener will probably drop an unused view column on its own, so this is a
   **belt-and-braces choice, not a measured need**: it keeps the window
   statement independent of what the planner does with the view. The plan may
   read the view instead if a VM-step test shows the same step counts. It reads at most
   `scan_window` (512) index entries, so the number of rows examined is
   bounded by the window whatever the match rate. The last row it **stepped**
   is the **exact frontier**. That holds when the statement is cut part-way
   (the budget fires), because rows are produced in `ORDER BY` order and the
   predicate is a select-list expression evaluated per row: every row newer
   than the last one stepped was examined. The implementation must confirm
   that SQLite streams the rows this way (a VM-step test), since the whole
   rule depends on it.
2. **Fetch statement.** It reads the full columns and the bounded
   `possible_duplicate` flag (`reader_sql.rs:281-299`), from the
   `history_events` view as today, for the matched ids only:
   `WHERE id IN (?, …)` with at most `limit` ids (the `limit + 1`-th match is only
   counted, to learn that more exist; its row is not fetched), `ORDER BY ts_ms DESC, id
   DESC`. These are rowid lookups. Retention or a clear can evict an id between
   the window statement and the fetch, so **getting fewer rows back than ids
   sent is not an error**. The page carries the rows that are still there, and
   the frontier does not change.

**Frontier rule:**
- When the page fills on the *k*-th match inside a window, the frontier is that
  match's key.
- Otherwise the frontier is the window's last row **stepped** (the whole window
  unless the budget cut it).
- `next_cursor` is the frontier, so a page always moves the cursor, including a
  page with **zero** matches. This keeps the invariant in
  `2026-11-24-history-reader-page-must-keep-an-event`, restated for filters:
  *a page must always move the cursor, even when it delivers no event*.
- **The cursor is bound to its filter.** With a filter or range, the cursor
  gains an optional `filterDigest` (the first 8 bytes of SHA-256 over a
  canonical, sorted serialisation of the normalised filter and range, as 16
  hex digits). It is not a secret. The reader refuses with `invalidRequest` a
  cursor whose digest differs from the request's, a filtered request that
  carries a cursor without one, and an unfiltered request whose cursor has one. Without it,
  a cursor from one filter replayed under another would silently skip every row
  between the two frontiers.
- **`filterDigest` belongs to `historyQuery` only.** `historyEvidence` also
  takes a `HistoryCursor`, in `event` (`ws_messages.rs:493-495`,
  `RequestDto::Evidence` in `history_wire.rs`), but there the cursor **names one
  event**, not a paging frontier, so a digest has no meaning. A
  `historyEvidence` carrying `filterDigest` is **refused** (`invalidRequest`),
  not accepted and ignored. It falls out of the types: `HistoryCursor` is `Copy`
  and `deny_unknown_fields` (`history_wire.rs:11-17`) and **keeps today's three
  fields**. H03-2 adds a separate `QueryCursor { generation, tsMs, id,
  filterDigest? }` used by `RequestDto::Query` and by the page's `next_cursor`,
  so Evidence refuses the extra field without new code. The GUI builds the
  Evidence cursor from the event row's own key, never from a page's
  `next_cursor`.

**Cut rules for filtered queries:**

| Situation | Today (unfiltered) | Filtered |
|---|---|---|
| Scan cap reached, rows delivered | `partial: Scan`, `end: More` | same |
| Scan cap reached, **zero matches** | `TooExpensive` | **a page** with `events: []`, `partial: Scan`, `end: More`, `next_cursor` = frontier |
| Time or Busy cut **after at least one row was stepped, zero matches** (the usual case for a sparse `LIKE` filter, about 40 windows to the 20,000-row cap inside the 2 s deadline) | with no rows, `cut()` turns Time into `TooExpensive` (or too slow at one) and Busy into try-again (`reader.rs:475-487`) | **a page** with `events: []`, `partial: Time` or `Busy`, `end: More`, `next_cursor` = the **last row stepped**, even when its window did not complete. The filtered `cut()` checks "has the frontier advanced", not "are there rows" |
| The budget cuts the **first** window statement before any row was stepped | `TooExpensive` / too slow at one | **At most one identical retry, for a cold cache, and then `TooExpensive`.** The window is **not** shrunk: `events_ts` has no sorter, so the statement streams rows in index order, and the cost before the first row (the seek and that one row's predicate) is not reduced by a smaller `LIMIT`. The one case a retry helps is a cold page cache, where the first attempt paid for the reads and the second does not. This is the **only** filtered `TooExpensive` besides the fetch of one single matched row being cut (the fetch runs in chunks, halved on a cut down to one row, so a cut delivers the matches before it and the frontier stops behind the first one not delivered), and it means the seek or one row's predicate is too slow, not that the store is large |
| Range start reached | n/a | `end: "RangeStart"` (new `End` variant, only sent with the capability) |
| Byte bound | `partial: Bytes` | same, with the frontier at the last delivered row |

**Window and ledger.** For filtered pages, the page window `[lo, hi]` is the
**scanned** span: from the frontier `ts_ms`, or `fromMs` at `RangeStart`, up to
the cursor (or `toMs`, or now, whichever is sooner: a range may end up to a day
past the clock, and time after now is not recorded time). A page that read to
the oldest row with no range keeps the unfiltered end-of-history window. It is
not derived from the events kept, so
`lo_for` (`reader_page.rs:112-125`) gains a frontier input. Gap and session
rows are read for the scanned window as today. **Gaps are not filtered**: an
outage hides matching and non-matching events alike. The page says
`"gapsScope":"window"` so the GUI can say "during this span, recording had
gaps". It does not attribute them to the filter.

**New page fields** (present only on filtered or ranged pages):
`filter` (the normalised filter echoed back), `range`, `examined` (index entries
examined by this request), `matched`, `scannedFromMs` and `scannedToMs`. The
existing `summary` keeps its "per window, never sum across pages" rule.

### Limits

All the existing `Limits` apply unchanged, and the window statement keeps its
512-entry window (it is never shrunk; see the cut rules for the one cold-cache
retry). There are three additions:
- **Filtered requests use the same `scan_rows_max` (20,000)**, so the worst
  case per request equals today's.
- **The fetch statement counts against the statement budget and deadline** like
  any other statement.
- **The GUI auto-continues** zero-match pages at most 8 times per user action,
  the same as today's `searchLimit`. It then shows "No matches between T1 and
  T2 (N events checked). Search older?". The user drives any further cost.

At the 64 MiB default budget, the whole store is on the order of a few hundred
thousand rows. That is an estimate, not a measurement, and Q07 measures it. A
sparse filter over all of history is therefore a few dozen requests at worst,
which the user drives one batch at a time.

### Cancellation

There is no new message. A new `historyQuery` on the connection cancels the
previous one (`reader_registry.rs:324-338`). The GUI debounces filter edits
by 300 ms. If the reply is `busy` because the cancelled worker still holds its
slot, the GUI retries once after 100 ms and then shows "Busy, try again". A
cancel can interrupt both statements through the existing progress handler and
interrupt handle (`reader_sql.rs`, `Control::install`).

### Capability

The capability string is **`historyFilterV1`**. It is pushed next to the other
history capabilities in `ws_server.rs:276-280`, under the same `history_client`
condition. A client sends `filter` or `range` only after seeing it. Without
it, the GUI keeps today's client-side filtering, unchanged.

### Failure states

| Outcome | When | GUI |
|---|---|---|
| `invalidRequest` | bounds, unknown action value, cursor outside the range, unknown field | "This filter isn't valid: …" (client-side validation should prevent it) |
| `tooExpensive` | the first window cannot complete within budget | "History is too slow to search right now", with back-off |
| `busy` / `superseded` / `staleGeneration` / `cancelled` | as today | as today |
| Zero-match page | normal | "No matches between T1 and T2", plus continue |
| `off` / `unavailable` | as today | as today |

### GUI surface

- **Filter bar.** It replaces the three ad-hoc fields
  (`HistoryPage.qml:25-33`) with the Connections chip grammar (`app:`, `host:`,
  `port:`, `verdict:`) plus History-only terms (`answered:`, `proto:`,
  `rule:`). Parsing stays in Rust, as the chips plan requires: "do not
  reimplement filtering in QML". `country:` shows a problem chip, "not
  available in history".
- **Time range.** Presets (last hour, 24 h, 7 d, all) and a custom from/to.
- **Status line.** "Showing matches between T1 and T2 · N checked", with gap
  labels as today.
- **Fallback.** Without `historyFilterV1`, the current client-side behaviour
  stays.
- **Keyboard and accessibility.** The Q01 guards (`2026-12-19-history-firewall-a11y-guards.md`)
  are extended to the new controls.

## Alternatives rejected

| Alternative | Why rejected |
|---|---|
| Keep client-side filtering | Each page costs a 256 KiB transfer, so a sparse search over 8 pages finds little and moves data the user never sees |
| Row-value seek with filters (`(ts_ms,id) < (?,?) AND …`) | The learning shows it walks ties. Two ranges are kept |
| One statement with `LIMIT` on matches (no window statement) | With a sparse filter, one statement can examine an unbounded number of rows before the budget cuts it, and the cut point is unknown, so there is no frontier and the cursor cannot advance |
| A cursor that encodes "skip N rows" | Not stable under concurrent eviction or inserts, and contradicts "a cursor is a value, never a row reference" (`reader.rs:77-78`) |
| Add `(process_path, ts_ms)` and `(dst_host, ts_ms)` indexes now | They help only exact-equality filters, not substrings. They cost disk inside the 64 MiB budget, and add a schema v6 migration. Deferred until Q07 measurements exist (OD3) |
| FTS5 | A new virtual table, schema and budget accounting, and a different matching semantics. Out of proportion |
| `instr(lower(col), ?)` instead of `LIKE` | Equivalent safety. `LIKE … ESCAPE` is chosen because it is a single, well-known pattern with explicit escaping. Either is acceptable if reviewers prefer the other |
| Arbitrary AND/OR trees | Harder to validate and to bound, and the roadmap's need (multi-field AND with alternatives per field) is met by the fixed shape |

## Test plan

**Doubles:** `history/reader_fixture.rs` (`events`, `gap`, `session`, `page`
and `all_pages`, which already fails on a stalled cursor; `reader_fixture.rs:98`)
and in-memory or tempdir stores. No daemon is needed for reader tests. The
protocol tests use a real bridge with history enabled, the existing history
routing tests (`crates/snitchwatch-bridge/tests/history_control_routing.rs`)
and `tests/mock_opensnitchd` to generate events.

1. **Completeness and no duplicates.** For random stores (proptest) and random
   filters, the concatenation of `all_pages` equals a brute-force filter of
   every row, in `(ts_ms, id)` descending order, with no duplicates and no
   omissions. Run it with ties, clock jumps and gaps.
2. **Progress.** A store where the first 50,000 rows do not match: every page
   advances the cursor, zero-match pages carry `partial: Scan`, and the run
   terminates.
3. **VM-step cost at depth.** Following
   `fifty_thousand_ties_cost_the_same_at_every_depth`
   (`reader_paging_tests.rs:110`): 50,000 ties at one `ts_ms` with a filter. The
   window statement's VM steps at depth are within a constant factor of those at
   the head. The same holds with `range` set.
3b. **Worst-case predicate cost.** A store whose rows have maximum-length
   columns (a 4096-character `process_path`, a 253-character `dst_host`, tied
   or near-tied text) and a filter with the maximum values at the maximum
   substring length (4 values of 128 characters, near-matching text) that
   matches nothing. VM steps cannot see this cost, so the test measures
   wall-clock and thread CPU time (`CLOCK_THREAD_CPUTIME_ID`). It asserts that the first request either
   completes its window within the statement budget plus a generous margin,
   or is cut **after stepping at least one row** and so moves the frontier,
   or, when the seek or a single row's predicate alone exceeds the budget, ends
   `TooExpensive` after at most one identical retry. In every case the whole
   request ends within the deadline plus a margin. The
   measured numbers go into the PR description, and the margin is set from
   them, not from this estimate. The hard gate is the behaviour (a cut window that stepped a row still
   moves the frontier); the time margins are deliberately loose so the test does
   not become a flaky timing test.
4. **Range edges.** `fromMs` inclusive and `toMs` exclusive, at exact boundary
   timestamps. `RangeStart` is reported exactly once.
5. **SQL safety.** For filter values containing `'`, `"`, `%`, `_`, `\`, `;`,
   NUL and long strings, assert that the generated SQL text contains no value
   bytes (a canary search over the SQL string). Assert also that `%` and `_` in
   user text match literally.
6. **Unchanged path.** Unfiltered `events_sql` output is byte-identical to
   main's, and all existing reader tests pass unmodified.
7. **Cancellation.** Cancel between the window and fetch statements, and during
   each (the existing reader cut-test pattern): `Cancelled`, no partial page,
   slot released.
8. **Ledger window.** A zero-match page spanning an outage carries the gap
   rows for the scanned window, and `gapsScope: "window"`.
9. **Wire decode.** Every bound in the table (value counts, lengths, unknown
   enum, empty list, duplicate value, cursor outside the range, unknown field)
   is refused, and old-shape requests still decode identically. A cursor from
   filter A replayed with filter B, a filtered request with a bare cursor and an
   unfiltered request with a digest cursor are all `invalidRequest`.
   `historyEvidence` with a `filterDigest` in `event` is `invalidRequest`, and
   with today's three fields it decodes as before.
   `format!("{message:?}")` of a filtered `historyQuery` stays the fixed
   `ClientMessage(History)` (`ws_messages.rs:807-866`), so filter values never
   reach a log through `Debug`.
10. **Capability.** `historyFilterV1` is present exactly when `historyV1` is
    (`ws_server.rs:276-280`), and absent when the history service is not
    connected.
11. **Kirigami.** QML tests for the filter bar (chip parsing, problem chips),
    zero-match continuation text, and the fallback without the capability.
    Screenshots in demo mode.

## Risks

- **Correctness of the frontier** is the main risk: an off-by-one at window
  edges loses or duplicates rows. The brute-force property test (1) is the
  gate, and implementation should not merge without it.
- **Performance of residual filters** on large stores is estimated, not
  measured. Q07 must measure before any index decision.
- **ASCII-only case folding** surprises users with non-ASCII paths and hosts.
  IDN hosts are stored as received. This is documented in the GUI.
- **Substring is not domain matching.** `example.org` matches `notexample.org`
  and `example.org.attacker.net`. The GUI labels the term "contains", and a
  block or allow decision must never be derived from a history filter.
- **Predicate cost per row** (a 4096-character `process_path` against four
  128-character patterns, and the same for host and IP). Measured in H03-1c
  (test 3b, SQLite as bundled, fixture at the schema's full column lengths:
  4096, 253 and 39 characters): about 2.8 ms per row in the worst case, against
  about 5 microseconds for ordinary rows. One `LIKE` cannot be interrupted, and
  the statement budget is only read at the progress handler's ticks. The tick
  is 100 VM operations (about 2 worst-case rows, a few milliseconds), so the
  longest statement is the 100 ms budget plus one tick: about 110 ms, against
  the writer's 250 ms busy timeout, and the overrun does not grow with a slower
  CPU the way a thousand-operation tick (about 70 ms here) would. That is kept
  (OD2 numbers unchanged). Test 3b gates the property itself: a cut page ends
  within the budget plus a margin and examines less than one window, and a
  writer with the 250 ms timeout commits throughout worst-case reads without
  being refused. Halving the pattern length to 64 halves the per-row cost,
  which stays the lever if a slower host needs it. The same rows make a
  request step about 40 rows (not 512), so a worst-case store takes many
  requests to cross; the cursor still advances every time.
- **Ledger semantics** for filtered pages are new. Reviewers must check
  `coverage` labels against the learning: `Unexplained` must never be shown as
  "recorded".
- **Merge conflicts** with ongoing history work in `reader.rs`,
  `reader_sql.rs` and `reader_page.rs` (PR 10b just landed there).

## Phased PR breakdown

| PR | Scope | Files | Conflict hotspots |
|---|---|---|---|
| H03-1 | Reader core: filter type, SQL builder, window and fetch statements, frontier cursor, `RangeStart`, ledger window. No wire | new `history/reader_filter.rs`, `reader_filter_tests.rs`; `history/reader_sql.rs`; `history/reader.rs` (`Request`, `Collect`, `step`, `cut`, `take_rows`); `history/reader_page.rs` (`lo_for`); `history/reader_fixture.rs` | all of `history/reader*.rs`, so sequence it after any open history PR |
| H03-2 | Wire, capability, routing, protocol tests | `ws_messages/history_wire.rs` (`RequestDto::Query`, `decode_fields`, `page_value`, the new `QueryCursor` with `filterDigest`; `HistoryCursor` and `RequestDto::Evidence` stay as they are); `ws_messages.rs` (`HistoryQuery` variant at `:493`); `ws_server.rs:276-280`; `bridge_capabilities.rs` (constant and test); history routing in `history_control`; `tests/history_control_routing.rs` | `ws_server.rs` capability block (C06, P07 and O04 add capabilities elsewhere, but rebase anyway); `ws_messages.rs` |
| H03-3 | GUI: filter bar, range picker, server paging, fallback | `qml/HistoryPage.qml`; `src/history_controller*.rs`; a shared filter parser module extracted from `src/connections/filter.rs` (or a sibling); a11y guards | `HistoryPage.qml` (H02 GUI work just landed); `connections/filter.rs` |

H03-1 and H03-2 handle untrusted input that reaches SQL, so they get the Codex
second review on top of the adversarial review.

## Owner decisions

| # | Decision | Recommendation |
|---|---|---|
| OD1 | Filter shape | **OR within a field, AND across fields**, with no general boolean trees |
| OD2 | Substring semantics | **ASCII case-insensitive `LIKE` with escaping**, documented as such and labelled "contains" (it is not domain matching). At most 4 values of at most 128 characters per substring field |
| OD3 | New indexes | **None in v1.** Measure in Q07, then decide on `(process_path, ts_ms)` for exact-app filters if needed |
| OD4 | Zero-match pages | **Return an empty page with a frontier cursor** (not `TooExpensive`), taking the frontier from the last row stepped when the budget cuts a window. When the budget cuts the first window before any row is stepped, retry the same statement once (a cold cache) and then answer `TooExpensive`; the window is never shrunk. Auto-continue at most 8 times per user action |
| OD5 | Range semantics | **`fromMs` inclusive, `toMs` exclusive**, with the cursor required to lie inside |
| OD6 | Explicit cancel message | **No.** Superseding plus a 300 ms GUI debounce is enough |
| OD7 | Gaps under a filter | **Shown for the scanned window, labelled as unfiltered** |
| OD8 | Fields in v1 | **apps, hosts, ports, actions, answeredBy, protocols, rules.** Not `possibleDuplicate` or `promptOutcome` (they can follow) |
