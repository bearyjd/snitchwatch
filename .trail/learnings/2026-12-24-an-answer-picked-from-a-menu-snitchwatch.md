---
title: An answer picked from a menu only covers the requests waiting when the menu opened
author: Snitchwatch
date: 2026-12-24
branch: fix/connections-list-keeps-place
id: l-353c99c6
scope: repo
status: active
src: agent
touches:
  - crates/snitchwatch-kirigami/qml/ConnectionActions.qml
  - crates/snitchwatch-kirigami/qml/GuardedButton.qml
  - crates/snitchwatch-kirigami/qml/GuardedMenuItem.qml
  - crates/snitchwatch-kirigami/qml/GuardedToolButton.qml
  - crates/snitchwatch-kirigami/qml/Theme.qml
  - crates/snitchwatch-kirigami/tests/connections_list_press_qml.rs
  - crates/snitchwatch-kirigami/tests/guarded_button_repeat_qml.rs
  - crates/snitchwatch-kirigami/tests/qml/connections_list_press.qml
  - crates/snitchwatch-kirigami/qml/ConnectionRow.qml
  - crates/snitchwatch-kirigami/qml/InlineVerdicts.qml
---

## Decided
A menu's Allow or Deny is compared with what was waiting when the menu opened, not when the item was pressed. Any change in between sends nothing and says so.
Every control that sends an answer, menu items included, ignores a key held down from before, for every key that clicks.
Every menu item that is hidden by visibility and zero height is also disabled while hidden, and the code that sends a verdict refuses when the menu was opened only for rules.

## Tried and ruled out
Capturing on press of the menu item, as the row buttons do: a menu stays open while requests are replaced underneath it, so the press already sees the new ones.
Filtering only Space on menu items and tool buttons: some platform themes also click on Return, Enter or Select.
Relying on visible false and height 0: Down still lands on the item with nothing highlighted, and Space or Return triggers it. In the header's rule menu that answered every pending request of the program.

## Watch out
A plain menu item or button triggers on a held key that was pressed before it got focus.
In the code: ConnectionActions.qml snapshot()/decisionUnchanged(), Theme.clickKeys, GuardedMenuItem.qml.
A probe that only asserts nothing was sent also passes when nothing is reachable; assert that the walk picks the items that should be there.
In the code: ConnectionActions.qml (enabled: visible && ..., decide() checks rulesOnly).
