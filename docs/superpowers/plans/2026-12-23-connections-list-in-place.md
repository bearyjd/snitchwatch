# Grouped Connections list: update in place on live flushes

Problem: every grouped flush was a full model reset. The view jumped to the top
and each flush re-created every visible delegate (audit finding eff-gui 1).

## Model
- One path for the debounced flush and the immediate (headless) grouped apply.
- Reset only for a Clear, a bridge session change, or (fallback) a diff needing
  more than `MAX_STRUCTURAL_SIGNALS` row-range signals. A live fallback reset
  still restores the reader's place and selection by id.
- Otherwise: remove ranges (high to low), `beginMoveRows`, insert ranges, then
  `dataChanged` runs for changed headers and every row a message wrote.
- `projection_diff`: trim prefix/suffix, hash identities, LIS over survivors.
- Removed rows stay readable by `data()` until their removal is signalled.
- Cross-row roles: rule-button roles repaint before each batch's row signals (a
  domain's state depends on its hosts); `retriedCount` keeps its own repaint.

## View
- ListView already keeps place for most changes above the viewport. It does not
  for an insert at the top visible index, or when the top entry moves.
  `liveUpdateAboutToApply` / `liveUpdateApplied` bracket live changes so the
  list can note the visible ids and restore the first survivor. At the very
  top nothing is done.
- A button holding the keyboard keeps it while its row stays.
- A removed current row clears the selection (as the reset did); the view's
  choice of a neighbour is never followed.
- Delegates now live across updates: a pooled delegate is disabled (cancels a
  held press), and the header submit latch clears after each live update, as a
  re-created delegate did.

## Answers (review of the first version)
- A click, key or held press answers only what was drawn when it began:
  `VerdictButton` notes each connection and what it would send at press without
  flushing; a different set at click time, before or after the flush, sends
  nothing and says so.
- A verdict button gives up the focus when disabled, and every row button when
  its delegate shows another row or its row stops being pending.
- `GuardedButton` drops repeats of Space, Return, Enter and Select.
- A filter change that needs a reset holds the place too.

## Tests
Real-model QML probes for held keys and presses; seeded random model test replaying the signals on a shadow list; QML probe for
scroll position, repaint, selection and verdict buttons; before/after timing.
