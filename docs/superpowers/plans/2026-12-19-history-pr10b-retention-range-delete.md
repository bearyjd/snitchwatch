# History PR 10b: retention reduction with scoped eviction, and range delete

Parents: `2026-11-24-history-pr10-control-gate.md` (10a, merged; Decision 9 split this out),
`2026-10-28-connection-history-implementation.md` (PR 10 section), spec H02 (C1, C2, the
preview token, the retention preview) and D7 (snapshot cleanup on every deletion path).
Branch: `feat/history-pr10b-retention-range-delete`, from `origin/main` (eb392067).
Wire change: yes, one new capability, `historyScopedDeleteV1` (this is the run's only
wire-changing item).

## Goal

Two operations on top of the 10a gate, each **preview, then confirm with a token**:

1. **Range delete.** Remove the events with `from_ms <= ts_ms < to_ms` that existed at the
   preview.
2. **Retention reduction (days).** Lower `retention_days` and remove the events the new
   limit would evict (`ts_ms < cutoff`, the cutoff frozen at the preview). Today
   `update_retention` refuses any reduction on a store with data
   (`RetentionNeedsEviction`); that refusal stays for the old message (see Compatibility).

Both delete **in place, in bounded chunks** (S2), with the writer stopped, through
`Engine::evict_victims_after`: each chunk is one transaction that deletes the rows, deletes
every snapshot nothing references any more (D7) and writes the `evicted` marker, so a crash
leaves rows and no marker or the marker and no rows, never one without the other. No new
schema change (the schema stays at its current version, 5), no new gap cause. One removal
run leaves **one merged marker**: every chunk of a run starts its marker where the first
chunk's started (`Victims::continuing_from`), so a large run cannot fill the 2048-row ledger
and collapse older, kept history into an `uncertain` span.

## What is out of scope (and why)

- **Budget (MiB) reduction.** `Engine::new` refuses a store whose file is larger than the
  new `max_page_count` (`OverBudget`, "never delete"). A lower budget saved after evicting
  rows, without shrinking the file below the new cap, makes `spawn_capture` fail on resume
  and recording stays off. Budget reduction needs a capacity-eviction preview and a shrink
  step; it keeps being refused on a store with data (`RetentionNeedsEviction`). Recorded
  as a known limitation below. The GUI picker only changes days.
- **Orphan files, backups, exports** are not touched (S5 wording is unchanged).
- **GUI.** See "GUI" below: skipped if the diff is not reviewable.

## Wire (capability `historyScopedDeleteV1`)

Advertised next to `historyControlV1` and `historyV1` only on an authenticated GUI socket
with history control hooked up. Four new client messages (all strict: `deny_unknown_fields`,
duplicate keys refused, `requestId` validated, exactly as the 10a control messages):

| message | fields | reply |
|---|---|---|
| `historyRangePreview` | `requestId`, `fromMs`, `toMs` (`fromMs < toMs`) | `historyControlResult` `previewed` |
| `historyRangeDelete` | `requestId`, `token` | `removed{events}` or a refusal |
| `historyRetentionPreview` | `requestId`, `retentionDays` (offered value, lower than now) | `previewed` |
| `historyRetentionReduce` | `requestId`, `token` | `removed{events}` or a refusal |

The scope is **fixed at preview**; confirm carries only the token, so a client cannot change
the scope between the two. A token has a scope kind (`all`, `range`, `retention`); every
confirm checks the kind. `clear` and `delete` refuse a scoped token and the scoped confirms
refuse an `all` token, with `staleToken` (and the token is consumed, as any wrong spend).
The preview's `count`, `fromMs`, `toMs` and `approxBytes` mean the previewed set (bytes: the
stored size of those rows, an estimate; `leftover` is true when a tombstone or staged file is
beside the store, see 4a).

New `historyControlResult` outcomes: `removed{events}` (done), `partiallyRemoved{events}`
(some chunks committed, then the work stopped: time limit, the retention pass cap or a failure; the rest of the scope
is still stored, preview again), `removedNotResumed{events}` (the removal finished and
recording could not be restarted). Existing refusals keep their meaning (`busy`,
`unavailable`, `staleToken`, `changed`, `failed`, `rollbackFailed`, `outcomeUnknown`).

**Unavailable on an older bridge.** An older bridge does not know the four actions and
answers `invalidRequest`/ignores them; a client must send them only after seeing the
capability, and shows the controls as unavailable otherwise. A bridge that has the
capability but no history control (not hooked up, history blocked) answers `unavailable`.

## Compatibility

- `historyRetention` (raise, or equal) is unchanged. A reduction on a store with data still
  answers `retentionNeedsEviction`; a client with the new capability uses
  `historyRetentionPreview` instead. The existing test
  `retention_expansion_keeps_rows_and_refused_shrink_leaves_state_unchanged` stays valid.
- The `historyControlResult` serialisation of the existing 17 kinds is unchanged; three kinds
  are added. The Kirigami client needed test changes only (its `clear_result` matches on strings,
  there is no exhaustive enum match); new kinds read as "unrecognised, refresh" until the GUI
  item below.

## Design (bridge)

New module `history/control_scoped.rs` (the operation) and `control_scoped_tests.rs` and `control_scoped_crash_tests.rs` (the end-to-end socket run lives in `snitchwatch-bridge-cli/tests/history_control_ws.rs`); wire types in
`ws_messages/history_control_wire.rs`.

### Token and preview

`Token` gains `scope: TokenScope` = `All | Range{from_ms,to_ms} | Retention{cutoff_ms,
prior_days, days}`. `scan_events` gets a filter (`ts_ms >= from AND ts_ms < to`, `None` = no bound)
and still scans the id windows up to `max_id` with the same chunking, 100 ms statements and
reader slot as 10a. The checksum is `(rows, sum(id), sum(repeat_count), sum(ts_ms % 1000000007))` of the **filtered**
set with `id <= max_id`. The retention cutoff is `now_ms - days * 86_400_000`, computed once
at preview and stored: confirm never reads the wall clock for the scope. The preview refuses
a retention day count that is not an offered value, higher than the current one, or when settings do not exist (`Unavailable`).
**A day count equal to the current one is previewed only to continue a reduction that stopped
partway in this process** (else `Unavailable`): the gate keeps `(days, frozen cutoff)` of a
run that ended `partiallyRemoved`/`removedNotResumed` with work left, and an equal-days
preview uses that cutoff, never the wall clock. It is cleared when a run finishes or the
continuation counts nothing. After a restart the record is gone: the writer's capped age
expiry finishes the run (see Known limitations). A reduction preview (fewer days) whose
cutoff leaves **no stored event** is refused with `Unavailable` pointing to `historyClear`.

### Order (the 10a order, with in-place chunks)

1. Operation mutex, `owned_location`, take the token (kind and owner checked), 60 s expiry.
2. `quiesce` readers (fail closed, `ReaderBusy`, nothing changed), `check_owner`.
3. Retention only: the saved settings must still equal what the preview saw
   (`retention_days == prior_days`), else `Changed` and nothing has moved.
4. `close` (advance the generation, stop accepting), take the capture out of the slot and
   `quiesce_writer(true)`: queued events are written, pending prompts become one `disabled`
   gap, the session ends `disabled`. The next session starts with a `disabled` gap over the
   window in which nothing was recorded: **the closed set of gap causes has no
   "maintenance"**, `disabled` is the honest existing one (recorded under Known limitations).
4a. **Finish leftovers first** (before `close`, as `historyClear`/`historyDelete` do): a
   tombstone and staged store files are unlinked (`StoreDir::finish_leftover`), so a removal
   is true of every file. A failure here has closed nothing yet, but may already have unlinked the
   tombstone before failing on a staged file: it is the leftover that is finished, not the
   set, that has changed. The preview reports `leftover: true`
   when such a file is there (its rows are not counted: they are going).
5. **Fail closed on sidecars**: `check_removable` (no journal, wal or shm). A leftover is
   refused and left for the next start's own recovery; the writer is restarted
   (`rollback`).
6. **Recheck with the writer stopped**: scan the same scope with `id <= token.max_id` on a
   read-only connection, **bounded by `Limits::recheck` (20 s)**, and compare the checksum.
   Past the limit nothing is removed and the writer is restarted, and the answer is
   `unavailable` ("too many to check again in time ... clear the history instead"), not
   `busy`: the generation has advanced and a `disabled` gap is written by then, so a retry on
   `busy` would cost the other sessions their tokens each time. A mismatch, or a newest id below the token's `max_id` (ids are reused: no AUTOINCREMENT, so
   a new row could carry the id of a deleted one and leave the checksum unchanged), is
   `Changed`; a mismatch (`repeat_count` raised by
   coalescing, retention, a second writer) is `Changed`; the writer is restarted; nothing is
   deleted. Rows accepted after the preview (`id > max_id`) are outside the scope and kept
   (owner decision 2 of 10a: items after the boundary are kept; no carry is needed because
   nothing is replaced).
7. Retention only: save the new settings (`retention_days` lower, everything else as it
   was). A failure restarts the writer on the old settings and returns `Settings`; no row has
   been removed. Settings are saved **before** the first chunk, so a crash or failure in the
   middle leaves "reduced retention, partly evicted", which normal age expiry finishes on
   later passes (the same outcome the user confirmed), never "rows gone, old retention".
8. **Evict** with a fresh `Engine` on the store (the budget as saved): chunks of
   `rows_per_txn` of `Victims::Window{from,to,max_id}` (range) or
   `Victims::Aged{cutoff,max_id}` (retention) through `evict_victims` (no cursor: each chunk
   picks again from the start of the set, which rescans rows accepted after the preview that
   sit inside the window and are skipped by `id <= max_id`), until a chunk
   removes nothing, or `Limits::removal` (20 s) is spent, or a chunk fails, or (retention
   only) the one-tenth pass cap is reached. Then `vacuum_all_until`, stopped when the same `Limits::removal` (counted from the first
   chunk, so it covers the chunks and the vacuum) is spent (a failure is logged, not fatal:
   `secure_delete` already zeroes freed pages; pages not returned in time are returned by the
   resumed writer's own vacuum). Neither variant spends the age-expiry *budget* (`Victims::Before` does, and stays
   what the writer's expiry uses).
   **Stepped clock and the pass cap: CLOSED, owner ruling 2026-12-19.** Owner decision
   2026-11-24 item 4 says a stepped clock cannot erase history in one pass. The review of
   PR #477 found that a confirmed retention reduction bypassed the one-tenth cap (the
   preview's count was taken as approval), so a clock stepped far ahead and not caught by the
   check below could still erase most of a store in one confirm. **The owner ruled: take the
   reviewer's fix.** A confirmed `Victims::Aged` reduction obeys the writer's pass cap
   (`retention::pass_cap`: one tenth of the stored rows, at least one chunk when the whole
   store fits in one chunk), counted in rows at the start of the confirm, and answers
   `partiallyRemoved{events}` when the set is bigger. The continuation is the existing one:
   previewing the same days again uses the frozen cutoff and counts what is left; each
   confirm is capped again, so a large reduction takes several confirms (each pass takes a
   tenth of what is stored then). A range delete has no cap: the user names its bounds.
   Closed here: (a) the
   "same days" preview, which needed no retention change, only exists to continue a partial
   run, with that run's frozen cutoff; (b) a reduction whose cutoff leaves no stored event is
   refused (it is a clear), also when it is a continuation; (c) a retention preview that
   reads the wall clock (a reduction, not a continuation) is refused when the wall clock has
   stepped, either way, since the gate started: `control_clock.rs` compares the wall clock
   with `/proc/uptime` (boot time, suspended time included; `Instant` if unreadable) from
   the gate's start, tolerance `CLOCK_JUMP_THRESHOLD_MS` plus 0.1% of the uptime. A range
   preview names its own bounds and does not read the clock; (d) a stopped reduction's
   frozen cutoff carries the generation it left, so a clear, delete, disable, update or
   other removal since ends it. **Still limited:** a clock already wrong when the
   bridge started is not seen (nothing to compare with; the stored timestamps were written
   by it too), and a clock stepped legitimately after the bridge started (a first NTP sync)
   refuses reductions until the bridge restarts: the unit is ordered
   `After=time-sync.target` (ordered, not pulled in) so that the usual first step comes
   before the start, and a step recorded as a `ClockJump` gap does not re-anchor the check
   (left as is: re-anchoring on the gap would let the check follow a wrong clock; the refusal
   says to restart). The messages are advertised (`historyScopedDeleteV1`) to any authenticated client, though the GUI does not send them yet.
9. Resume recording (`record_again`, one retry). Drop the readers' guard (reopen),
   release the mutex, acknowledge.

The `evicted` marker for a window is `EvictionKind::Process`-like (a sparse span,
`start_exact = false`): rows accepted after the preview may remain inside the span, so it
must not claim a clean prefix. It reuses `EvictionKind::Process`, the per-process capacity
kind, because the schema allows no new kind here: anything that words a marker by its kind
will call a range delete a process eviction, and the first chunk may merge into an unrelated
`Process` marker that starts at the same instant (cosmetic, ledger accuracy only). A retention chunk takes the oldest rows and uses the existing prefix marker (`Victims::Aged`
is a prefix victim), ended at the later of the earliest survivor and the last removed row (`Aged` only: the
writer's `Before` and `Oldest` markers are as they were), so
that an event accepted after the preview with an older timestamp (clock stepped back, late
event) cannot end the span before the removal.

### Outcomes

| what happened | reply | state |
|---|---|---|
| refused before step 4 (busy, stale, changed at 3) | the refusal | nothing changed |
| refused at 5, 6 or 7 | the refusal (`RollbackFailed` if recording could not be restarted) | no row removed; recording restarted |
| all chunks done, recording back | `removed{events}` | scope removed |
| time limit, pass cap (retention) or a chunk failed after some chunks | `partiallyRemoved{events}` | the removed chunks stay removed, each with its marker; the rest is still stored; recording restarted |
| nothing removed and a chunk failed first | `unavailable` ("the first chunk failed and nothing was removed") | recording restarted; a retention's old limit is put back |
| removal done, recording not restarted | `removedNotResumed{events}` | history stays off until restart or enable |
| time limit or a chunk failed, and recording not restarted | `removedNotResumed{events}` too | as above; **the wire cannot tell it from a finished removal**, the set may be incomplete (documented on the outcome; a preview shows what is left) |

`events` counts repeats (the preview's unit). A panic in the worker is `outcomeUnknown` as
for every other control message.

### Known limitations recorded in this plan (not papered over)

- **Recording gap during the work.** Readers are closed and the writer is stopped for the
  duration (the chunks and the vacuum are bounded by `Limits::removal`, 20 s; the writer's drain and the quiesce wait come on top). Events decided in
  the window are not recorded; the next session's `disabled` gap says so. Pending prompts
  are covered by one `disabled` gap (same as disable). A longer window needs the writer to
  do the eviction itself, which is a lifecycle change not made here.
- **Retention is saved before the chunks.** A crash or a failure mid-way leaves the reduced
  retention and some rows still older than it; the writer's own age expiry (one tenth of the
  rows per pass, expiry-budget bound) removes them gradually. Nothing outside the confirmed
  scope is ever removed.
- **Kill window between the last chunk and the resume**: rows are gone, recording is off
  until restart (enabled stays true, so the restart resumes). A kill between two chunks is
  harmless (each chunk is atomic). A kill between settings save and the first chunk is the
  case above.
- **Budget reduction** (above).
- **History off.** Both scoped operations refuse while history is off (`enabled_settings`: they
  run a writable engine on the store). A user who disabled recording has to re-enable before
  purging a range or reducing retention; `historyDelete` removes everything.
- **The not-recorded window is the recheck plus the removal.** `check_unchanged` rescans the
  set with the writer stopped and readers closed, bounded by `Limits::recheck` (20 s), and the
  chunks and vacuum by `Limits::removal` (20 s): the window is up to both, plus the drain and
  the quiesce, not one of them. A store too large to recheck in time is refused every
  time with `unavailable` and a pointer to clear, which rechecks unbounded.
- **A partial retention reduction is continued only until a restart.** The record of its
  frozen cutoff is in memory; after a restart the limit on disk is lower and the writer's own
  capped age expiry removes the rest gradually.
- **A retention preview with fewer days that counts 0** (nothing is older, some event
  survives) is accepted: its confirm stops the writer, advances the generation (other
  connections' tokens and cursors die) and writes a `disabled` gap, only to save a setting.
  Left as is: saving the limit directly needs the live-apply path of `update_retention`,
  which is outside this PR.
- **A large reduction takes several confirms.** Each pass removes about a tenth of what is
  stored then (owner ruling 2026-12-19), so taking away 80% of a store is about 15 passes.
  Every confirm stops the writer, advances the generation (other sessions lose their tokens)
  and leaves a `disabled` gap, so the cost of a big reduction is one gap per pass. Clearing
  the history is the one-step alternative.
- **The rollback path does not start recording from an empty slot.** A refusal at the recheck
  (or the settings save) with the slot already empty restarts nothing; only a completed
  removal starts recording (`record_again` whenever history is on).
- **Coalescing refuses ranges over live traffic.** Coalescing raises `repeat_count` on rows
  with `id <= max_id`, so a range that covers recent active traffic is often refused as
  `changed`; preview again.
- **Retention marker over a late old event.** The `Aged` marker is a prefix span up to the
  later of the earliest survivor and the last removed row. An event with an older timestamp
  accepted after the preview (id above the token's maximum, so kept) can lie inside that
  span; the resumed writer's age expiry removes such rows later. Accepted and tested
  (`an_older_event_accepted_after_the_preview_does_not_shorten_the_marker`).
- **Preview-token slots (#446, closed by #460).** One session holds at most 2 of the 4
  gate-wide slots, but a caller that opens two authenticated connections can still hold all
  four. The GUI uses one connection; not closed here because the only fix (a per-peer
  quota) needs an identity that the system socket does not give, and a per-process quota
  would only move the starvation. Left documented, as before. The two new previews use the
  same table and the same limits.

## GUI

Kirigami: skipped, and said so in the PR. The existing Retention picker and Clear UI sit
behind `historyControlV1`. This PR only keeps the client building and its tests honest: the
no-wildcard result-kind test now lists `removed`, `partiallyRemoved` and `removedNotResumed`
as "does not recognise" (the GUI never sends the new requests, so it never gets them).
Wiring the picker's "shorter" choices and a range-delete dialog to the new messages is a
second review surface (new dialog, controller state, QML, token purposes) that would more
than double this diff; it is **left to a follow-up**, and the picker keeps showing
shortening as unavailable on every bridge, as it does today.

## Tests (written first; each seen to fail before the code existed)

`history/control_scoped_tests.rs` (gate level, `gate_rig`, real writer and store):

1. `a_range_preview_counts_the_window_and_changes_nothing`, and a refusal of an empty or
   inverted window.
2. `a_range_delete_removes_exactly_the_window_and_its_orphaned_snapshots` (`from` inclusive,
   `to` exclusive; snapshots no event references are gone; one `evicted` marker; settings
   byte-identical; generation advanced; recording resumed).
3. `what_was_accepted_after_the_preview_survives_inside_the_window` (`id > max_id`).
4. `a_token_is_authority_for_its_own_operation_only` (clear, delete, range, retention each
   refuse the wrong kind with `StaleToken`, db and settings bytes unchanged),
   `another_connection_cannot_spend_a_scoped_token`,
   `a_stuck_reader_refuses_a_range_delete_with_nothing_changed` (`ReaderBusy`, same capture,
   same generation, readers reopened).
5. `a_changed_set_is_refused_and_recording_goes_on` (a repeat count raised with no new max
   id: `Changed`, nothing removed, recording restarted).
6. `a_leftover_journal_refuses_and_leaves_the_files_alone` (`Files`, rows intact, recording
   restarted).
7. `a_full_removal_takes_every_chunk_with_its_marker` (100 rows, 4 chunks, markers add up to
   100) and `removal_is_chunked_with_a_marker_and_stops_at_its_time_limit` (limit zero: one
   chunk, `PartiallyRemoved`, the rest stored, recording resumed).
8. `the_not_recorded_window_is_a_disabled_gap_not_silence`.
9. `removed_content_is_gone_from_every_file_and_kept_content_is_not` (S5 canary scan of the
   history directory, with a positive control).
10. Retention: `a_retention_reduction_removes_what_the_new_limit_evicts_and_nothing_else`
    (a store that fits one chunk: all 8 old of 10 rows in one confirmed action, settings keep budget and consent),
    `the_new_retention_is_on_disk_before_the_first_chunk`,
    `a_retention_preview_refuses_what_is_not_a_reduction` (equal with nothing older stored, higher, not offered, zero),
    `retention_changed_since_the_preview_is_refused` (`Changed`),
    `a_settings_failure_removes_nothing_and_recording_goes_on`,
    `a_reduction_that_stopped_partway_is_continued_by_previewing_again` (zero time limit: the
    first pass takes 4 of 42 rows, `PartiallyRemoved`, the same days previewed again counts the 36 left, and
    continuing finishes, then the same days are refused),
    `an_older_event_accepted_after_the_preview_does_not_shorten_the_marker`,
    `a_set_that_fits_one_chunk_is_not_called_partial_when_time_is_spent`,
    `an_old_event_accepted_after_a_retention_preview_is_not_in_its_set`.

`history/control_scoped_crash_tests.rs` (child process, `kill -9`, the 10a harness): kill at
`Begin`, `SettingsSaved`, after chunk 1, 2 and 3, and `Evicted`. After each: integrity
check ok, the old rows left are exactly what the committed chunks did not take (a retention
child with 400 old rows and a pass cap of 40: 400, 400, 368, 360, 360; a range child with 70 rows: 70, 38, 6, 0, 0), the `evicted` markers add up to the rows removed (a chunk and its marker are one
transaction), the new rows are intact, the retention on disk is the old one at `Begin` and
the new one from `SettingsSaved` on, and a restarted gate records again.

`ws_messages::history_control_wire` unit tests: strict decoding of the four requests
(duplicate keys, unknown fields, `fromMs >= toMs`, wrong types, token format, a `token` on a
preview), Debug not exposing a token, and the three outcomes round-tripping.

`snitchwatch-bridge-cli/tests/history_control_ws.rs`: the capability is advertised exactly
when history control is (and not on an ephemeral bridge); an end-to-end run on a real
bridge over the authenticated socket: invalid requests, range preview and delete, the range
token refused by `historyClear`, `historyDelete` and `historyRetentionReduce`, a retention preview that is not a reduction (a higher count, `unavailable`), a retention preview and reduce, and the new
limit visible in `historyStatus`.

The Kirigami result-kind test lists the three new kinds.

Review fixes, `history/control_scoped_review_tests.rs`: an equal-days preview with the limit
written to disk and no partial run is refused; a reduction that leaves no event is refused
and says to clear; a continued reduction works once and not again; a range delete finishes a
planted tombstone and staged files (S5 canary over every file); a recheck past
`Limits::recheck` (zero, 6000 rows) answers `unavailable` (not `busy`) with every row intact and recording
resumed. Not testable: `chunks == 0` against `events == 0` and `rows == 0` against
`repeat_sum <= 0` differ only if the schema's `repeat_count BETWEEN 1 AND 4294967295` is
relaxed; the code now keys on chunks and rows so that a relaxed CHECK cannot make a removed
set read as "nothing removed".

A failing **settings save** and a failing **first chunk** are injected through the gate's fault seam (`Fault::SettingsSave`, `Fault::FirstChunk`, the same `take_fault` that `FirstResume` uses): nothing is removed, the old limit is back, recording restarts. A first-chunk failure is reported as `unavailable` ("the first chunk failed and nothing was removed"), not as a files error. A range preview that counts 0 is refused (`unavailable`), so a client cannot loop empty deletes to churn the ledger and kill other connections' tokens; a count-0 retention preview with fewer days still saves the new limit.

A **wall clock stepped between preview and confirm** is not tested at confirm: confirm
never reads the clock (the cutoff is a field of the token), so there is nothing to step. The
preview's clock check is tested through `ClockAnchor::step_for_test`
(`control_clock_tests.rs`). Not tested, and why: a **real `opensnitchd`** feeding events during the removal window (the
`mock_opensnitchd` path covers the 10a barrier; this removal's window is the same stop and
resume of the writer).

## Mutation checks (applied locally, named test seen to fail, reverted)

- Drop the `id <= max_id` bound from `Victims::Window`: test 3.
- Skip the recheck after the writer stops: test 5.
- End the session `clean` instead of `disabled`: test 8.
- Drop the scope-kind check in `scoped`: test 4.
- Skip `check_removable`: test 6.
- Let `clear` spend a scoped token: test 4.
- Use `Victims::Before` (expiry-budget bound, no id bound) for retention: the
  `an_old_event_accepted_after...` test.
- Return after saving the retention and before the chunks: the retention tests and the crash
  test.

## Files

- New: `history/control_scoped.rs`, `history/control_scoped_tests.rs`,
  `history/control_scoped_crash_tests.rs`.
- Edited, minimally: `history/control_preview.rs` (token scope, filtered scan),
  `history/retention.rs` (two `Victims` variants), `history/control.rs` (`Refused` variants,
  `Limits::removal`, `rollback`/`record_again` visibility), `history/mod.rs` (module list),
  `ws_messages/history_control_wire.rs`, `ws_messages.rs`/`curated_wire.rs`/
  `translator/upstream.rs` (the four client messages), `ws_server/history_control.rs`,
  `ws_server.rs`, `bridge_capabilities.rs`, `snitchwatch-bridge-cli/tests/history_control_ws.rs`,
  the Kirigami result-kind test.
- Not touched: `Cargo.toml`, `Cargo.lock`, the opt-in consent wording, `CHANGELOG.md`,
  `vendor/`, the schema.

## Verification

`CARGO_TARGET_DIR=/home/user/.sw-h10b-target TMPDIR=/home/user/.sw-h10b-tmp just test-bridge`,
`cargo clippy -p snitchwatch-bridge -p snitchwatch-bridge-cli --all-targets -- -D warnings`,
`rustfmt --check` on the touched files in the style each file already has on main (main is not uniformly formatted, and import-only reordering is deliberately not part of this PR), and `cargo test -p snitchwatch-bridge-cli --test history_control_ws`;
`cargo build/test -p snitchwatch-kirigami` offscreen for the result mapping. Not verifiable
here: a real `opensnitchd`, a real Bazzite host, the GUI against a live bridge.

## Review round 2 (PR #477)

`control_scoped_guard_tests.rs`, `control_clock_tests.rs` and edits to the run, review and
scoped tests, each shown to fail with its fix removed: a scan that meets the writer's lock
(`SQLITE_BUSY`/`LOCKED`, in the preview scan and in `survivor_after`) is `busy`, not
`unavailable`; the 70k-row test stops the writer around its bulk insert; a stepped clock
refuses a retention preview; a stopped reduction does not outlive a generation change; a
continuation that would empty the store is refused; a reused id after the newest row went is
`changed`; a settings save that wrote and then failed is rolled back (the fault now saves and
then fails). Range delete has **no** "would remove every stored event" guard on purpose: the
user names the bounds, and `fromMs`/`toMs` spanning everything is a deliberate clear with its
own preview count; the retention guard exists because the user names days, not the cutoff.

## Review round 3 (PR #477, owner ruling 2026-12-19)

Each fix has a test seen to fail first (`control_scoped_guard_tests.rs`, the system package
contract test):

- HIGH: a confirmed reduction obeys the one-tenth pass cap (step 8, above); the capped result
  is `partiallyRemoved` and the continuation finishes it
  (`a_confirmed_reduction_obeys_the_one_tenth_pass_cap_and_continues_to_the_end`). The crash
  test's retention child now has 400 old rows, so that it still crosses two chunks.
- MEDIUM: the checksum also sums `ts_ms`, so a reused id that carries another timestamp is
  `changed` (`two_reused_ids_with_new_timestamps_in_the_range_are_changed`).
- MEDIUM: an empty store (or one just cleared) accepts a reduction preview: with nothing
  counted there is nothing to empty, and the confirm saves the lower limit. Refused only when
  rows would go and none would stay (`reducing_retention_on_an_empty_store_saves_the_limit`,
  `reducing_retention_after_a_clear_saves_the_limit`).
- MEDIUM: the unit is `After=time-sync.target` (see step 8, stepped clock).
- LOW: the generation is read once before the scope closure and compared again after the
  reader ticket (`changed` if it moved, `Fault::AdvanceBeforeTicket`); a scoped confirm
  starts recording whenever history is on, also from an empty slot
  (`a_confirm_starts_recording_when_the_slot_was_empty`); `Limits::recheck` documents
  `unavailable`. The range marker keeps reusing `EvictionKind::Process`, as documented.
