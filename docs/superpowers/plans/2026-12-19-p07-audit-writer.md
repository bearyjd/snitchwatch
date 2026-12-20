# P07-1c: audit writer task, epoch rules, and the #485 H and M1 fixes

Spec: `docs/superpowers/specs/2026-12-19-p07-profile-transition-audit-log.md`
("Write path", "Failure states", test plan 3 and 6). Third slice of P07-1
(after 1a sender uid and 1b record types/codec/ring). This is the first PR to
touch the writer, so it amends the spec text for issue #485 items H and M1 and
the P07 LOWs, then implements them.

## Goal

One writer task owns the ring and the file. Producers (later: the manager at
the transition sites, P07-1d) offer records with `try_send`; commands (Clear,
network recording on/off) cannot be dropped; page reads have their own
channel. The writer enforces the epoch rules so a Clear or a disable can never
be undone by a record or an enable that was built earlier and arrives later.

## Out of scope (must not appear)

Manager hooks at transition sites, manager-side `switch_lock` command
handlers, wire messages, router, capability string, GUI, `enforced` records
(P07-4). The writer API is exercised only by its own tests. The C06/O04 items
of #485 (M2, M3, `redact_text`, `bash -eo`, `fish -c`, header rule, ring-token
guard) belong to those phases and are not touched.

## Files

- `profiles/audit_writer.rs` (new): `AuditHandle` (producer side), the writer
  task, the pure `Core` state machine it drives, test-build gates.
- `profiles/audit_writer_tests.rs` (the synchronous core), `audit_writer_task_tests.rs`
  (the task end to end), `audit_writer_gates.rs` (test-build gates that stop the
  writer at a point and tell the test it got there; no sleeps) (new).
- `profiles/audit.rs`: two small accessors the writer needs
  (`Ring::retain`, `AuditStore::read_blocked`).
- `profiles/mod.rs`: `pub mod audit_writer;` and the M1 change in `enforce()`.
- `profiles/lock_order_tests.rs` (new): the M1 lock-order and stale-pass tests.
- the spec, amended (see below).

## Design

- Channels: records (cap 32, `try_reserve`), priority (cap 4), reads (cap 8).
  Biased `select!`: `off_epoch` wake-up, priority, records, reads. After a
  record is read, the writer coalesces what is queued, applies any due
  disable, drains the priority channel, merges the batch (drop floor and keep
  rule applied at merge) and saves once.
- Producer state in one `Shared`: epoch, shared seq counter (producers and the
  writer draw from it, so a writer-allocated seq cannot collide), `off_epoch`,
  `Notify`, waiter list (cap 16, overflow coalesces onto the newest entry),
  network mirror, the two drop counters. A std producer mutex makes each
  producer operation one critical section (never held across `.await`/I/O).
- Epochs live in memory only: a seq-to-epoch side map in the writer, never in
  `Record` (which is the wire shape later).
- Clear: `drop_floor = max(drop_floor, E)`; ring and queued records below it
  go, those at or above stay; `cleared` inserted by seq; drop counters reset;
  written with `AuditStore::save_replacing` (read-side safety check first).
- Disable: `applied_off_epoch`; reads `V = off_epoch`, strips, writes through
  `save_replacing`, answers waiters with `E <= V`. Enable with
  `E < applied_off_epoch` is a no-op answered with the current state.
- Mirror flips only after the command is accepted (`try_reserve` first).
- All file I/O in `spawn_blocking`.

## Spec amendments in this PR

Step 1 (M1 lock order, shared seq counter), step 5.1-5.2 (mirror flips after
acceptance, per-waiter `E`, cap 16 with coalescing), the network-recording
bullets (`applied_off_epoch`, enable no-op, level check before each command),
step 6, the failure table (disable on an unusable file: seq and uid of the
`cleared` record; enable no-op row), test plan 3, 6 and a new 6a (lock order).
Where the spec said "takes `switch_lock`" for the command critical section, the
handle's own producer mutex now provides it; the P07-1d handlers may still hold
`switch_lock` for the 5 s timer. This is the one place where a spec sentence is
restated rather than followed to the letter.

## Tests (failing first, each guard mutation-checked)

Core: epoch floor on ring and queue, floor never lowered, cleared inserted by
seq, keep rule, stale mirror stripped, disable-record-enable, enable no-op
after disable, waiter answering by own `E`, waiter cap and coalescing.
Writer (real tasks, real time, gates instead of sleeps): #485 H barrier; per
waiter `E`; disable never refused with the priority channel full; canary absent
from ring, page and file; two concurrent clears; epoch-after-clear record
survives and is listed after `cleared`; back-pressure (33 accepted, 7 dropped,
`droppedBefore: 7` persisted, `droppedSinceLoad` 0 after restart); clear under a
full record channel; failure table rows (replace usable/unusable/unsafe file);
mirror order. M1: order-pinning test and the stale-pass test.

## Risks

- A bug here can leak a network id or resurrect cleared history: hence the
  writer-side authority and the barrier tests.
- The writer is one task; a stalled write holds reads and commands: callers
  (P07-2) time out; nothing here waits on the writer without a result handle.
- `mod.rs` and the spec are conflict hotspots: rebase before the PR.

## Wire / capability impact

None. No wire message, no capability string, no behaviour change except the
behaviour-neutral lock in `enforce()`.

## Review fixes (PR #496)

- An enable is a no-op while a newer disable is published but not applied
  (`epoch > off_epoch`), so a disable arriving during the pre-command
  disable write can't be overtaken. No loop: it would let a disable stream
  hold an enable back.
- A disable registers its waiter before it publishes `off_epoch`
  (`debug_assert` in `register_waiter` guards the order).
- After a failed file task (`dead`) no command, flush or disable reports
  success; the final flush is skipped.
- The `cleared` row of a disable on an unreadable file is staged: a failed
  replacement restores the ring from before it.
- The disable wake-up is the last arm of the select. The redundant
  `apply_off_if_due` in `take_records` is gone (`command` and `flush` apply).
- On shutdown the loop drains records, commands and reads before the final
  flush. One batch is at most `RECORD_CHANNEL` records.
- A guard created with the writer future closes the channels and drops the
  waiters under the producer mutex, however the task ends (also aborted
  before its first poll).
- A loaded file with recording off has its `network` fields stripped.
- New module `audit_writer_shared.rs` (Shared, Waiter, lock) and
  `audit_writer_review_tests.rs`, to keep files under 800 lines.
