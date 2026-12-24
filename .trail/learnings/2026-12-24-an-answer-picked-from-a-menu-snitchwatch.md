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
---

## Decided
A menu's Allow or Deny is compared with what was waiting when the menu opened, not when the item was pressed. Any change in between sends nothing and says so.
Every control that sends an answer, menu items included, ignores a key held down from before, for every key that clicks.

## Tried and ruled out
Capturing on press of the menu item, as the row buttons do: a menu stays open while requests are replaced underneath it, so the press already sees the new ones.
Filtering only Space on menu items and tool buttons: some platform themes also click on Return, Enter or Select.

## Watch out
A plain menu item or button triggers on a held key that was pressed before it got focus.
In the code: ConnectionActions.qml snapshot()/decisionUnchanged(), Theme.clickKeys, GuardedMenuItem.qml.
