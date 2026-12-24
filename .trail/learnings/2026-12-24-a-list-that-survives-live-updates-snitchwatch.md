---
title: "A list that survives live updates still needs help keeping the reader's place, focus and held presses safe"
author: Snitchwatch
date: 2026-12-24
branch: fix/connections-list-keeps-place
id: l-31249325
scope: repo
status: active
src: agent
touches:
  - crates/snitchwatch-kirigami/qml/ConnectionList.qml
  - crates/snitchwatch-kirigami/qml/ConnectionRow.qml
  - crates/snitchwatch-kirigami/src/connections/projection_diff.rs
  - crates/snitchwatch-kirigami/src/connections/row_store.rs
  - crates/snitchwatch-kirigami/src/connections_model.rs
  - crates/snitchwatch-kirigami/src/connections_model/apply.rs
  - crates/snitchwatch-kirigami/src/connections_model/attention.rs
  - crates/snitchwatch-kirigami/src/connections_model/helpers.rs
  - crates/snitchwatch-kirigami/src/connections_model/queries.rs
  - crates/snitchwatch-kirigami/build.rs
---

## Decided
The grouped connections list takes live changes as ranged row signals, not a model reset. The view notes the visible rows, current row and focused button before a change and restores them after. Delegates are disabled while pooled.
- A click, key or held press answers only the connections drawn when it began, because an answer cannot be taken back and the list changes under the press. The button notes them (and how long each answer would last) at press, without flushing buffered updates, and sends nothing if that differs at click time, before or after the flush.
- A button gives up focus when it is disabled, and all of a row's buttons do when the row object is reused or stops being pending, because Qt keeps `focus: true` on a disabled or hidden button and hands the keyboard back when it is shown again on another connection.
- Ignore auto-repeat of Space, Return, Enter and Select on answer buttons, because some desktop themes click on all of them.

## Tried and ruled out
Relying on ListView alone: it keeps its place for most changes above the view, but not for an insert at the first visible index or a move of the top entry.
- Reading the pending ids when the click is handled, because rows that arrived during the press got answered.
- Comparing only the count, because one request withdrawn while another arrives keeps it the same.

## Watch out
- Setting the current index, even to the same value, and ListView's own handling of inserts above the current row, focus the current delegate and take focus from a button inside it.
- A press held on a delegate that leaves still fires on release unless the delegate is disabled.
- Anything a delegate looked up once (not a model role), or latched on counts, goes stale now that it outlives updates.
- In a probe, a click in the same step that drew the button can miss; let a frame pass.

In the code: crates/snitchwatch-kirigami/qml/ConnectionList.qml (holdPlace, restorePlace), qml/ConnectionRow.qml, src/connections_model/live_update.rs, tests/qml/connections_list_in_place.qml.
- Latch a button after sending, not before: sending flushes updates, and that clears the latch.
- Tests need real auto-repeat events, because a plain held key in QtTest does not repeat.

In the code: `crates/snitchwatch-kirigami/qml/VerdictButton.qml`, `qml/InlineVerdicts.qml` (`answerText`, `stillDrawn`), `drawnPendingRowIdsForGroup`, `tests/support/key_repeat.h`; tests `connection_rows_held_key_qml.rs`, `qml/connections_list_press.qml`.
