# Connections filter chips (conn-chips, H03-live)

## Goal

Show the typed search query's `verdict:`, `app:`, `host:`, `port:` and
`country:` terms as removable, keyboard-reachable chips above the Connections
list, and let the user add one from a small kind + value row. The text query
stays the single source of truth: a chip is a view of one term, so
chip <-> term round-trips by construction and the existing AND-ed search
semantics are untouched.

## Design

* New pure module `src/connections/filter/chips.rs` (Qt-free, unit-tested):
  `chips(query)`, `remove_chip(query, index)`, `add_chip(query, kind, value)`,
  `chips_json(query)`. QML only renders and forwards ("do not reimplement
  filtering in QML").
* `filter.rs` gets a span-aware tokenizer (`tokenize`); `split_tokens` is now a
  thin map over it, so the two cannot drift (a test pins the equivalence).
  Removal cuts the token's byte span out of the original string, so the user's
  casing, quoting and free-text phrases are never rewritten.
* Quoting: a value with whitespace is written `app:"my app"` (the quote opens
  mid-token, which already parses as `App("my app")`). Colons need no quoting
  (`host:fe80::1` splits on the first colon). A value containing `"` cannot be
  represented (no escape syntax exists and none is added), so `add_chip`
  refuses it with a message.
* Malformed terms are shown, not dropped: `port:abc`, `verdict:maybe`, an empty
  value (`host:`, which matching still ignores) and an unclosed quote produce a
  chip with a `problem` string, drawn with a warning marker and the reason.
  Matching behaviour for these is unchanged.
* **Parser change (additive):** `verdict:` is a new known prefix. Values
  `pending`, `allow`/`allowed`, `deny`/`denied`, `blocklist`/`blocklisted`
  match `Verdict::of(row)` exactly; any other value is `BadVerdict`, which
  matches nothing and is explained in `summary()` (like `BadPort`). Before this,
  `verdict:deny` fell through to free text and matched no row, so no working
  query changes meaning. It is independent of the Pending only / Denied only
  switches.
* Model surface (bodies in new `connections_model/filter_chips.rs`;
  `connections_model.rs` is at 750 lines): `filterChipsJson(query)` (pure),
  `removeFilterChip(index)`, `addFilterChip(kind, value) -> error string`. Both
  mutators go through the existing `set_filter_query` path, so the header's
  search field follows `filterText` with no new sync code.
* The kind + value add row is closed until the bar's "Add filter…" button (in the existing switches row, so an idle bar gains no height) opens it: the `connections_accessible_names_qml` probe has no vertical slack and an always-open row pushed its leaf row out of the list.
* QML: new `ConnectionsFilterChips.qml`, hosted in `ConnectionsFilterBar.qml`,
  registered in `build.rs` and the guard source lists. Each chip is a focusable
  button (Tab stop); Enter/Space (button activation) and Delete/Backspace
  remove it (focus moves to the neighbouring chip, or the Add filter button after the last); `Accessible.name` is "Remove filter <kind>: <value>". Chip text is
  external, so `Text.PlainText`.

## Files

* new: `filter/chips.rs`, `filter/chips/tests.rs`, `connections_model/filter_chips.rs`,
  `qml/ConnectionsFilterChips.qml`, `tests/connections_filter_chips_qml.rs`
* edit: `filter.rs`, `connections_model.rs`, `build.rs`, `ConnectionsFilterBar.qml`,
  guard source lists in `tests/`.

## Tests (failing first)

Rust: chips from a mixed query; round trip (`add` -> `chips` -> `remove` ->
`chips`); quoting of values with spaces and colons; `"` rejected; malformed
`port:abc` / `verdict:maybe` / `host:` / unclosed quote shown with a problem;
removal preserves the other tokens byte-for-byte; unclosed quote closed before
append; tokenizer equivalence with `split_tokens`; `verdict:` matching and
`BadVerdict` summary. QML probe: typing a query yields the chips, activating a
chip removes the term and updates `filterText` and `count`, the add row adds a
term.

## Risks

* `verdict:` is new syntax; documented above, additive.
* The QML probe can invoke removal through the button's `click()`; real key
  events (Delete/Backspace) are tested only if the probe sends them (the PR
  states which).

## Wire / capability impact

None. Client-side only: no bridge message, no capability string, nothing to be
"unavailable on older bridge". History consent wording is untouched.
