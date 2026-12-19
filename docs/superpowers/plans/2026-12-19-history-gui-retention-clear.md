# History GUI: retention picker (raise only) and Clear (H02 GUI half)

Branch: `feat/history-gui-retention-clear`, from `origin/main` (25ccb696).
Parent: `2026-11-24-history-pr10-control-gate.md` (bridge half, merged: #439, #462).
Scope: Kirigami GUI only. **No wire change, no bridge change.**

## Goal

The bridge answers `historyPreview`, `historyClear`, `historyDelete` and
`historyRetention`, but the History page only ever sends Preview+Delete. Add:

1. **Clear history...**: Preview, then a confirm dialog with the exact count
   the bridge counted, then `historyClear` with that preview's token. Recording
   and settings stay as they were (Delete, the existing button, still removes
   the store and turns recording off).
2. **Retention picker, raise only**: offers days >= the current value
   (the bridge's set is 7/30/90), sends `historyRetention` with the current
   `budgetMib` unchanged. Shortening is shown as unavailable with its reason
   (the bridge refuses it with `retentionNeedsEviction`; reduction is PR 10b,
   a separate item).
3. **Honest degraded state**: the new controls exist only when the live
   session advertised `historyControlV1`. Otherwise one message says history
   controls are unavailable on this bridge.

## Files

- `crates/snitchwatch-kirigami/src/bridge_runtime.rs`: `history_control` flag
  in the connection state (set from `historyControlV1`, reset with `history`)
  and `BridgeHandles::history_control_session()`. Three small edits only.
- `crates/snitchwatch-kirigami/src/history_clear.rs` (new, Qt-free): the
  preview-token store (`Previews`), `clear_result` (text per reply kind) and
  `retention_request`.
- `crates/snitchwatch-kirigami/src/history_controller.rs` (tests in
  `history_controller/tests.rs`): new properties
  `controlAvailable`, `clearJson`; invokables `previewClear`, `confirmClear`,
  `cancelClear`, `setRetention(days)`; the preview token store (below); a
  pure `clear_result(reply)` that maps every `HistoryControlOutcome` kind to
  text; unit tests.
- `crates/snitchwatch-kirigami/qml/HistoryPage.qml`: Clear button, Clear
  dialog, retention row (shown only once consent is recorded, when settings exist),
  reduction-unavailable text, control-unavailable
  message.
- `crates/snitchwatch-kirigami/tests/history_qml.rs`: page-level checks.
- No new dependency, no `Cargo.lock` change, no CHANGELOG edit.

## Token handling

A preview token is the only authority to clear or delete. One store,
`Preview`, holds at most one `(purpose, token)`:

- A token is held only when the reply to *our* pending preview request
  arrives, and is bound to what that preview was requested for (Clear or
  Delete). Confirming Clear cannot spend a Delete preview's token and vice
  versa.
- `take(purpose)` consumes it: a second confirm finds nothing and sends
  nothing (reuse refused locally; the bridge also refuses a spent token).
- Dropped on: dialog cancel, new preview, refresh, `historyInvalidated`,
  session change, suspend. Tokens belong to one connection, so a new session
  never inherits one.
- The token is never put into `clearJson` (the QML string); only count,
  times, size and the leftover flag are.
- `confirmClear` with no held token sends nothing and says so ("Nothing was
  cleared").

## Reply rendering (clear)

Every wire kind in `history_control_wire.rs` gets its own text. After
anything that may have changed the store the page refreshes its status, and
the notice is kept across that refresh (a refresh otherwise clears it).

| kind | text says | refresh |
|---|---|---|
| cleared | cleared | yes |
| clearedNotResumed{kept} | cleared, N kept rows, recording could not be resumed | yes |
| clearedNotDurable | cleared, may not survive power loss, old history may return | yes |
| clearedWithWarnings | cleared, a follow-up step failed | yes |
| outcomeUnknown | cannot tell whether it was cleared | yes |
| dataLeft | removed rows may still be on disk, retry | yes |
| rollbackFailed | recording may be off | yes |
| incomplete, failed | did not complete; state unknown | yes |
| busy, unavailable, staleToken, changed, tooManyCarried, invalidRequest | nothing was cleared | no |
| anything else | unrecognised, refresh | yes |

No text claims "nothing changed" except for the refusals that the bridge
returns before touching anything.

## Tests (written first, failing)

`history_controller.rs` unit tests: no token without a preview; spend once;
cross-purpose refusal; discard; `clear_result` for each of the 17 wire kinds
(including `previewed`, which is not a clear result) built from the bridge's own `ServerMessage` serialisation; retention request
building (raise only, budget preserved, equal/lower/unknown refused).
`history_qml.rs`: Clear/retention hidden with the unavailable message when
`controlAvailable` is false; retention choices are all >= current; Apply
disabled at the current value; reduction text present; dialog shows the exact
count; confirming without a held token issues no request and reports it.

## Risks

- `refresh` clears the notice; mitigated by holding the notice until the
  status reply.
- Keyboard itinerary probe (`history_keyboard_probe.qml`) must stay green:
  the new controls are hidden unless `controlAvailable`, which the probe never
  sets.
- Not covered: real bridge end to end from the GUI (no live bridge in tests).

## Wire / capability impact

None on the wire. Client side gating on the existing `historyControlV1`
capability; an older bridge shows the unavailable state.
