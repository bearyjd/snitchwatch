# P07-1b: profile audit record types, file codec and bounded ring

Spec: `docs/superpowers/specs/2026-12-19-p07-profile-transition-audit-log.md`
("Storage", "Failure states", test plan 3, 4, 5). Second slice of P07-1.
Baseline: main `eca90809`.

## Goal

The pure, synchronous data layer the audit writer will sit on. No task, no
channels, no epoch or floor logic, no manager hooks, no wire message, no GUI.
Nothing outside the crate calls it yet, so there is **no wire or capability
impact** and no behaviour change.

## Files

- new `crates/snitchwatch-bridge/src/profiles/audit.rs` (types, caps, codec,
  ring helpers, store, replace primitive)
- new `crates/snitchwatch-bridge/src/profiles/audit_tests.rs`
- `profiles/mod.rs`: one `pub mod audit;` line
- `state_file.rs`: `effective_uid` becomes `pub(crate)` so the replace primitive
  asks the same question the reader does

## Design

- Types: `Record`, `Kind` (activated, deactivated, manualChoiceCleared,
  startup, enforced, cleared), `Trigger` (manual, network, profileDeleted,
  startup, enforcement), `ProfileRef {id, name}`, `EnforcementSummary`,
  `NetworkIds`, `AuditFile {v, nextSeq, networkIds, records}`. camelCase on the
  wire, `droppedBefore` only when set. Unknown fields ignored, `v` above 1
  refused.
- Caps: 200 records, 90 days, 512 KiB, names and network ids 64 characters
  (through `strip_display_hazards`, then cut), reason sample 200 characters.
  Profile ids are validated (1-64 of `[A-Za-z0-9_-]`); a file with a bad id is
  refused as unreadable. Text fields of a loaded file are re-sanitised, not
  trusted.
- `Ring`: records plus `next_seq`. `push` allocates the next seq, `insert_by_seq`
  places a record whose seq the producer allocated (and keeps `next_seq` above
  it), `trim(now)` applies count and age, `strip_network_all`, `page(before,
  limit)` newest first with `next_before_seq`, `to_bytes_within(cap)` (the
  `rule_hits_file` rule: serialise, while over the cap drop the oldest, again).
- `AuditStore`: path (optional), ring, `persistent`, `reason`, and a
  `read_blocked` flag. `load` implements the failure table: missing -> empty
  with seq 1; any read failure -> memory ring, `persistent=false`, reason "the
  saved profile history couldn't be read", **no write this run**. `append`
  writes through `state_file::write`; a failure keeps memory, sets
  `persistent=false` and logs one `warn!` with the error kind only.
- Replace primitive `replace_bridge_owned(path, bytes)`: `symlink_metadata`
  (no follow), then `sqlite_file::file_problem` against the euid; a problem is
  `Unsafe` and the file is not touched; otherwise `state_file::write`. Mode
  and size are not reasons to refuse. `AuditStore::save_replacing` uses it and
  lifts the read block on success. The euid is injectable so a foreign owner
  can be tested without root.

## Tests (red first)

Spec plan 3, 4, 5: 201 -> 200; 91-day record dropped at load and at append;
long and hazardous names, ids and reason cut and sanitised; property test over
maximum-length fields (4-byte characters, escaped `"` and `\`) that every file
`to_bytes_within` produces is <= 512 KiB and accepted by the reader; the drop
loop itself under a small cap; mode 0600; symlink, FIFO, hard link, oversize
files refused, not written and left byte-identical; higher `v` refused; replace
primitive (oversize, bad JSON, higher v replaced; symlink, FIFO, hard link,
foreign owner untouched; the hard-link and foreign-owner cases fail if the
`file_problem` call is removed); crash atomicity (a write that fails before the
rename leaves the old file; a stray temp file is ignored by load).

Mutation checks are run by hand and listed in the PR body.

## Risks and limits

- Real foreign-owned files cannot be made without root, so the **read side**
  foreign-owner refusal is only covered by `state_file`'s existing `Facts`
  tests; the replace primitive's foreign-owner case uses an injected euid.
- The write-failure `reason` ("the profile history couldn't be saved") is not in
  the spec's table, which only says `persistent: false`; it keeps the reply's
  `persistent: false` explicable. The wire slice may drop it.
