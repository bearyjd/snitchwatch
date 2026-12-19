# History page: plain-language labels for gap causes (H07)

## Goal
`HistoryPage.qml` prints the raw wire cause ("Coverage gap · queue-overflow · ...").
Show a plain-language label for each of the 10 `GapCause` wire values, and an honest
fallback for any value this GUI does not know (never blank, never an error).

## Files
- `crates/snitchwatch-kirigami/qml/HistoryPage.qml`: new `labelGapCause(cause)` next to
  `labelCoverage` (the one place the text lives); the gap row uses it; the row gets
  `objectName: "historyGapRow"` for the test.
- `crates/snitchwatch-kirigami/tests/history_qml.rs`: table of the 10 causes (one named check each),
  the unknown/empty/non-string cases, and one rendered row.

No new QML file, so `build.rs` and the QML guard source lists are untouched.

## Wire values (`history/schema.rs` `GAP_CAUSES`)
bridge-down, daemon-disconnected, upstream-loss, queue-overflow, admission-drop,
write-failed, disabled, evicted, clock-jump, uncertain.

## Labels
Wording stays honest about loss: counts are lower bounds, `uncertain` and crash gaps do not
claim exact bounds, nothing says "nothing happened". Unknown value: "Unrecognised cause (<value>)"
(the raw value is shown only as data, `PlainText`), empty/missing: "Unknown cause".

## Tests (written first, failing before the QML change)
1. Per cause: label is non-empty, differs from the raw wire string, has no hyphen-case token.
2. Per cause: pinned phrase so a silent edit is noticed.
3. Unknown future value, empty string, null: non-empty, no throw, unknown value echoed.
4. A gap in `pageJson` renders the label and not the raw string.

## Risks
Labels must not overclaim. The label table is GUI-only; a bridge adding an 11th cause shows the
fallback until the GUI learns it (acceptable, stated in the row).

## Wire / capability impact
None. No bridge change, no new field, no capability string. Works the same on an older bridge
(the cause string is already in the page payload; an older bridge that sends none gets "Unknown cause").
Consent wording for history is untouched.
