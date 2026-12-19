# History 10b follow-ups: continuation dead end and hardening (#479)

Refs #479. In scope: M1, L1, L2, L3, L4. Not in scope: L5 and I1 (below).

## Goal

Close the findings of the adversarial review of PR #477 that need no owner
decision: a failed continuation must not strand a partial retention
reduction, and the scoped-removal guards (checksum, frozen bounds, survivor
check, clock tolerance) get tighter.

## Files

- `crates/snitchwatch-bridge/src/history/control_scoped.rs` (M1, L2, L3)
- `crates/snitchwatch-bridge/src/history/control_preview.rs` (L1, L2)
- `crates/snitchwatch-bridge/src/history/control.rs` (L2: shape of `partial_reduction`)
- `crates/snitchwatch-bridge/src/history/control_clock.rs` (L4)
- Tests: new `control_scoped_hardening_tests.rs`; `control_clock_tests.rs` (L4).

## Items

**M1.** `remove_scoped` closes the store (generation advances) and then may
refuse with nothing removed (`check_unchanged` -> `Changed` or recheck
timeout, settings failure, first chunk failed). `partial_reduction` keeps the
old generation stamp, so `preview_retention(days)` (same days) is refused
until restart. Fix: on every such refusal, if the partial run was current for
this token's generation (`stamp == token.generation`), re-stamp it with
`generation.current()`. A partial run that was already stale (a clear, delete
or disable ended it) is never resurrected. Successful or partly successful
removals keep the existing rules.
Test: partial pass; delete one in-set row between the continuation preview
and its confirm -> `Changed`; the next `preview_retention` succeeds. Second
test: first-chunk failure on a continuation, same follow-up. Third: a stale
partial is not resurrected by a refused range confirm.

**L1.** The checksum had `SUM(id)` and a separate `SUM(ts_ms % p)`: swapping
timestamps between two rows, or shifting one by exactly `p` ms, kept every
term. Replace the ts term with one per-row term that binds id and ts:
`((id % (p-1)) + 1) * v % p` where `v` mixes three base-`p` limbs of `ts_ms`
(`ts % p`, `ts / p % p`, `ts / p / p % p`, so a shift by `p` changes `v`).
Every product is below ~1e18 (no i64 overflow in SQLite); each term is below
`p`, so `SUM` stays far from overflow. `p = 1000000007` is prime, so the
multiplier is never zero mod `p`. Test: swapped timestamps and a shift by
exactly `p` ms both end in `Changed` (both pass on the old checksum).

**L2.** A continuation previews with `upto = None`, so rows accepted after
the original preview with `ts_ms < cutoff` join the set. Store the original
`max_id` in `partial_reduction` (tuple becomes `(days, cutoff, max_id,
generation)`) and scan the continuation with `upto = Some(frozen_max_id)`.
`scan_events_in` clamps `upto` to the current newest id, so a store whose
newest rows were evicted does not make every confirm `Changed` (the
`newest < token.max_id` guard); the clamp is a no-op for `upto = None` and
for the existing recheck. Residual: an id freed above the clamp and reused by
a new row is indistinguishable from an old row; the clamp only applies when
the newest rows are gone. Test: a row older than the cutoff recorded after
the first pass survives the continuation to the end.

**L3.** The "would remove every stored event" check ran at preview only.
`check_unchanged` re-runs `survivor_after` for retention tokens (when the set
is non-empty) after the checksum matches, so survivors deleted between the
preview and the confirm refuse with the same `Unavailable` and nothing is
removed. Test: preview, delete the lone survivor (the newest id stays an old
row so the reused-id guard does not fire first), confirm -> `Unavailable`
mentioning "clear", rows and settings unchanged.

**L4.** The slew allowance `elapsed / 1000` grows without bound (about 43 min
at 30 days of uptime). Cap it at 3 minutes (`CLOCK_SLEW_CAP_MS`); the total
tolerance is the writer's 60 s jump threshold plus at most 3 min. Pulled into
a pure `tolerance_ms(elapsed_ms)` so the test needs no uptime. Test: at 30
days of elapsed time the tolerance is at most 5 minutes, and still at least
the 60 s threshold at zero elapsed.

## Not in scope

- **L5** (`After=time-sync.target` gives little ordering here; could delay
  startup if an operator enables a time-wait unit with `DefaultAction deny`):
  packaging/documentation decision, left for the owner.
- **I1** (range delete over the whole `i64` range empties the store in one
  confirm, with no "use clear" refusal as retention has): owner decision.

## Risks

- L1 changes the checksum of every scan (clear, delete, scoped); tokens are
  in memory and per process, so no persisted value changes. Tombstone checks
  compare two scans by the same code.
- L2's clamp: see the residual above.
- L3 adds one read-only query inside the stopped-writer window (cheap,
  indexed on nothing but `ts_ms >= ?` with `EXISTS`, short-circuits).

## Wire / capability impact

None. No new messages, no capability string, no `Cargo.toml` or `Cargo.lock`
change. Refusals reuse existing `Refused` variants.
