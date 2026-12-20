# H03-1a: history filter type, bounds, digest and SQL builder

Spec: `docs/superpowers/specs/2026-12-19-h03-server-side-history-filters.md`
(phase H03-1, split in three PRs because the reader core with its tests is
well over 1,200 lines). This is the first, pure, wire-free third.

| PR | Scope |
|---|---|
| **H03-1a (this plan)** | `Filter`/`Range` types, bounds, digest, SQL builder, window and fetch statement text. No behaviour change |
| H03-1b | Reader step: window + fetch, frontier cursor, zero-match pages, cut rules |
| H03-1c | `RangeStart`, ledger window (`lo_for`), property and cost tests |
| H03-2 / H03-3 | Wire and capability; GUI |

## Goal

Everything H03-1b needs that can be tested without running the reader: a
validated and normalised filter and range, the cursor digest, and the exact
SQL text and bound parameters of the window and fetch statements.

## Files

- new `crates/snitchwatch-bridge/src/history/reader_filter.rs`: `Filter`,
  `Range`, `Scope` (validated and sorted; the only way to a digest or SQL),
  `FilterError`, `Param`/`Statement`, the digest and the predicate builder.
- new `reader_filter_tests.rs` (bounds, range, digest) and
  `reader_filter_sql_tests.rs` (SQL text, real SQLite), split to stay under 800 lines.
- `reader_sql.rs`: the seek `WHERE` and `LIMIT` text moves into two helpers;
  `events_sql` is unchanged (same bytes); new `events_sql_ranged`,
  `seek_params`, `window_statement`, `fetch_statement`. Not called by the
  reader yet (`#[allow(dead_code)]` on the new items, removed in H03-1b).
- `mod.rs` registers the module; `reader_structure_tests.rs` adds
  `reader_filter.rs` to `SOURCES` (no write path, no test-only seams).
- No new dependency: `sha2` is already used by the bridge.

## Decisions taken (spec recommendations)

OD1 OR within a field, AND across. OD2 ASCII case-insensitive `LIKE` with
escaping, max 4 values of 128 chars for `apps`/`hosts`. OD3 no index. OD5
`from` inclusive, `to` exclusive. OD8 the seven fields only.

## Shape

- Validation: apps/hosts 1-128 chars, at most 4 values; other fields at most 8;
  ports `0..=65535`; protocols 1-16; rules 1-256; actions and answeredBy from
  `record::ACTIONS` / `ANSWERED_BY`; no duplicates; an empty list is refused; at
  most 24 values in all. Lengths count characters. `Range`: `0 <= from < to <=
  now + 1 day`, `now_ms` is an argument, the clock is never read.
- Normalisation: values sorted within a field, so order never reaches the
  digest or the SQL.
- Digest: SHA-256 of a length-prefixed, tagged encoding of the normalised
  scope; first 8 bytes as 16 lowercase hex digits.
- SQL: one fixed fragment per present field, joined by `AND`; values only as
  bound parameters, numbered positionally after the seek parameters. Patterns
  are escaped (`\`, `%`, `_`) and wrapped in `%` in Rust.
- Seek parameter layout (so 1b can bind without guessing): Head `?1` limit
  (ranged: `?2` to, `?3` from); Ties `?1` ts, `?2` id, `?3` limit; Older `?1`
  ts, `?2` limit (ranged: `?3` from). Filter parameters follow.

## Tests (spec test plan 5, 6, part of 9, plus plan checks)

1. Every bound is refused; unknown enum values; duplicates; empty list; total
   over 24; unknown JSON field (`deny_unknown_fields`); old shapes decode.
2. Digest: stable (pinned literal), order independent, different for a
   different filter or range.
3. Canary search: values with quote, double quote, percent, underscore,
   backslash, semicolon, NUL and maximum length never appear in SQL text.
4. A real SQLite: `%` and `_` match literally; ASCII-only case folding.
5. Pinned literal of today's `events_sql` for all three seeks; the existing
   reader tests pass unmodified.
6. Range statements are pure `events_ts` ranges: no sort, and VM steps with 5,000
   ties at one instant are the same at depth as at the head.

## Risks

- SQLite's `LIKE` reads a bound pattern as a C string, so a value with a NUL
  matches as if it ended there (found by test: `curl\0nope` matches `curl`).
  Harmless to safety (the value is still only a bound parameter) and looser
  than asked; the spec accepts NUL, so it is pinned by a test and flagged for
  H03-2 to decide whether the wire refuses control characters.
- A NULL column makes the select-list predicate NULL, not 0: `m` is read as
  "not a match" unless it is 1 (documented; 1b reads it as `Option<i64>`).

## Wire and capability impact

None. No message, no capability string, no GUI, no schema or index change.
