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
---

## Decided
The grouped connections list takes live changes as ranged row signals, not a model reset. The view notes the visible rows, current row and focused button before a change and restores them after. Delegates are disabled while pooled.

## Tried and ruled out
Relying on ListView alone: it keeps its place for most changes above the view, but not for an insert at the first visible index or a move of the top entry.

## Watch out
- Setting the current index, even to the same value, and ListView's own handling of inserts above the current row, focus the current delegate and take focus from a button inside it.
- A press held on a delegate that leaves still fires on release unless the delegate is disabled.
- Anything a delegate looked up once (not a model role), or latched on counts, goes stale now that it outlives updates.
- In a probe, a click in the same step that drew the button can miss; let a frame pass.

In the code: crates/snitchwatch-kirigami/qml/ConnectionList.qml (holdPlace, restorePlace), qml/ConnectionRow.qml, src/connections_model/live_update.rs, tests/qml/connections_list_in_place.qml.
