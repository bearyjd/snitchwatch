---
title: "An answer button in the connections list takes no focus on a mouse press, so a row that shifts does not cancel it"
author: Snitchwatch
date: 2026-12-24
branch: fix/narrow-list-names-the-request
id: l-6b96de3b
scope: repo
status: active
replaces: l-4a38d9ca
src: agent
touches:
  - crates/snitchwatch-kirigami/tests/qml/connections_list_narrow.qml
  - crates/snitchwatch-kirigami/build.rs
  - crates/snitchwatch-kirigami/qml/ConnectionRow.qml
  - crates/snitchwatch-kirigami/qml/RowAnswers.qml
  - crates/snitchwatch-kirigami/src/connections/grouping.rs
  - crates/snitchwatch-kirigami/src/connections_model/apply.rs
  - crates/snitchwatch-kirigami/src/connections_model/program_label.rs
  - crates/snitchwatch-kirigami/src/connections_model/qt_interface.rs
  - crates/snitchwatch-kirigami/src/connections_model/roles.rs
  - crates/snitchwatch-kirigami/tests/qml_guard_support/sources.rs
---

## Decided
The buttons that answer a request (Allow, Deny, Decide later, the group ones) use TabFocus only. The list focuses the selected row's delegate when its index shifts, and a button that loses focus cancels its press. A narrow row wraps its controls under the text instead of cutting the program or host name.
After changing QML layout code, rerun the QML tests that drive it with their output shown and search for "Binding loop" before calling it clean.
A header or row that offers an answer keeps the whole name: whatever would share its line moves down first, and only a name wider than the whole row is shortened. Label widths are measured with hidden text items, and the layout is checked over widths, several font families and sizes up to 30 px.
- The long screen probes have their own time limit, which also ends them at once when the file does not load, and prints the width and font they were on.
- A CI-only hang is reproduced in a Fedora 43 container before anything is blamed on the layout.

## Tried and ruled out
Keeping a keyboard press (Space) alive the same way: it needs the focus, so a selected row that shifts still drops it, and nothing is sent.
Reading the output of an ordinary passing run: cargo hides it, and the probes fail only on their own failure lines and script errors, so a loop can come back unnoticed. A header title that placed its parts from their own implicit widths looped this way; widths measured apart from the placed items (text metrics, or a value kept from a change signal) did not.
Fixed caps in grid units for the program name: they passed locally and cut the host with CI's fonts. Grid units do not grow with the font offscreen, so a large font test cannot rely on them. Font metrics' advance width came up short at some sizes and truncated a name that fit.
- A layout loop: the hung probe used no processor time and its captured output held one parse error.

## Watch out
The header's rule button and the row's actions button only open menus and still take focus, so a shift can still drop a press on them. Anything latched after a click must check the delegate is still enabled: the click's own flush can pool it. Rows got taller when narrow, so an offscreen probe that needs a row on screen may need a taller window.

In the code: qml/VerdictButton.qml, qml/ConnectionRow.qml, qml/RowAnswers.qml, qml/FitGrid.qml, tests/qml/connections_list_press.qml.
In the code: cargo test -p snitchwatch-kirigami --test connections_list_narrow_qml -- --nocapture (and the large font one), then grep "Binding loop". See qml/HeaderTitle.qml.
A probe that walks the list's content item also sees pooled, hidden delegates; toggling one hung the sweep. The library's own tests include the shared test module, so a helper there that uses the crate links it twice (duplicate symbol).
In the code: crates/snitchwatch-kirigami/qml/HeaderTitle.qml, qml/ProgramLabel.qml, tests/connections_list_fonts_qml.rs (SWEEP_FONT, SWEEP_PX, SWEEP_STEP), tests/desktop_program/mod.rs.
- A probe calls exec after loading; if the load fails nothing ever quits it, and the error stays in the captured output.
- CI runs Qt 6.10, which treats old reserved words as reserved; a newer local Qt accepts them.
- Probes that act on a queued call must wait for it: under load a timer tick can run first.

In the code: tests/common/mod.rs hard_limit; `const short` in connections_list_narrow.qml; page.autoIds in inspector_panel_grouped_qml.rs; Fedora 43 has qt6-qtdeclarative 6.10.3; build in the container with a rustup toolchain, Fedora's packaged cargo failed to link cxx-qt.
