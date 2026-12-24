---
title: "A button in the connections list takes no focus on a mouse press, so a row that shifts does not cancel it"
author: Snitchwatch
date: 2026-12-24
branch: fix/narrow-list-names-the-request
id: l-4a38d9ca
scope: repo
status: active
src: agent
touches:
  - crates/snitchwatch-kirigami/build.rs
  - crates/snitchwatch-kirigami/qml/ConnectionRow.qml
  - crates/snitchwatch-kirigami/qml/InlineVerdicts.qml
  - crates/snitchwatch-kirigami/qml/ProgramLabel.qml
  - crates/snitchwatch-kirigami/qml/VerdictButton.qml
  - crates/snitchwatch-kirigami/src/connections_model.rs
  - crates/snitchwatch-kirigami/src/connections_model/apply.rs
  - crates/snitchwatch-kirigami/src/silent_mode.rs
  - crates/snitchwatch-kirigami/tests/connections_ranged_toggle_qml.rs
  - crates/snitchwatch-kirigami/tests/qml/connections_list_in_place.qml
---

## Decided
The buttons in a connection row use TabFocus only. The list focuses the selected row's delegate when its index shifts, and a button that loses focus cancels its press. A narrow row wraps its controls under the text instead of cutting the program or host name.

## Tried and ruled out
Keeping a keyboard press (Space) alive the same way: it needs the focus, so a selected row that shifts still drops it, and nothing is sent. Only the mouse press is kept.

## Watch out
Anything latched after a click must check the delegate is still enabled: the click's own flush can pool it. Rows got taller when narrow, so offscreen probes need a taller window.

In the code: qml/VerdictButton.qml, qml/RowAnswers.qml, qml/FitGrid.qml, tests/qml/connections_list_press.qml.
