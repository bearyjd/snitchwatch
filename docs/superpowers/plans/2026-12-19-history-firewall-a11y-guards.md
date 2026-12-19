# Keyboard and accessible-name guards for HistoryPage and HostFirewallPage (Q01)

## Goal
The other pages have real-key-event guards (profiles, rules, blocklists, learning, status
pages, ...: #242 #253 #258 #270-#278). `HistoryPage` and `HostFirewallPage` have none: their
tests (`history_qml.rs`, `host_firewall_qml.rs`) call handlers and read properties. Add the same
guard to both and fix whatever it finds with the smallest QML edit.

## Files
- `crates/snitchwatch-kirigami/tests/history_keyboard_qml.rs` + `tests/probes/history_keyboard_probe.qml`
- `crates/snitchwatch-kirigami/tests/host_firewall_keyboard_qml.rs` + `tests/probes/host_firewall_keyboard_probe.qml`
- `crates/snitchwatch-kirigami/qml/HostFirewallPage.qml` (only if the guard fails; see Findings)

Both reuse `tests/support/probe_runner.rs`, `a11y_guard.qmlpart` and `list_keys.qmlpart`
(real QtTest key events, Qt's accessibility layer on, exact Tab itinerary by accessible name,
Shift+Tab back, reading order, every shown interactive control named). No new helper, no new
dependency, no `Cargo.lock` change. The probe QML lives in `.qml` files (not inline) to keep each
Rust file small.

## What each probe asserts
History: exact Tab itinerary in the states unavailable (old bridge), recording off, events shown,
one event selected, recording on, consent dialog, delete dialog; Space (fresh) selects the focused
event while a held Space auto-repeat and Return do not; Escape closes the consent and delete dialogs and focus
returns to the button that opened them; on opening each dialog focus moves into it (not left
behind the modal) and not onto the button that records or deletes; the disclosure text region is
named; every control named.

Host Firewall: exact Tab itinerary with nothing loaded, Live with zones, a port entry, Saved, and
the review dialog; Space on a zone card chooses that zone; every control named; the review dialog
traps Tab (Cancel, Apply), focus enters it without landing on Apply, and Escape closes it and
returns focus to "Review change".

## Findings the guard must fail on first (TDD)
- HostFirewallPage zone cards (`Kirigami.AbstractCard`, `checkable`) have `focusPolicy` NoFocus
  (observed 0): Tab skips every zone, so a keyboard user cannot choose which zone to inspect or
  edit. They also report a ListItem role the name guard never looks at.
  Fix: `focusPolicy: Qt.StrongFocus` and `Accessible.role: Accessible.RadioButton` (one zone
  chosen at a time; `checked` is already exposed).
- HistoryPage: the guard passes on first run (all controls were already named and reachable, and
  the dialogs already take focus); the evidence is the mutation check below, not a code change.
  Likewise the Host Firewall dialog entry and names pass unchanged.

## Mutation check (reported in the PR)
Each guard is run against a broken copy of the QML and must fail: remove an `Accessible.name`
(verdict combo, application field, time combo, event row, disclosure region), and break the focus
chain (`focusPolicy: Qt.NoFocus` on a button, `activeFocusOnTab: false`, zone card back to NoFocus).

## Risks
- Offscreen Qt only: this proves the Tab order and names Qt reports, not what Orca says or how it
  looks; not verified on a real desktop session.
- The consent dialog's disclosure text is a Label in a ScrollView and is not a Tab stop; a keyboard
  user cannot scroll it if it overflows. Pinned as the current behaviour in the PR text, not
  changed here (consent wording and layout are out of scope).

## Wire / capability impact
None. QML focus/role properties and tests only; no bridge message, no capability string, no
consent wording change.
