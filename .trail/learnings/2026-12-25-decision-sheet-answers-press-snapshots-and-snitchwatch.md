---
title: "Decision sheet answers: press snapshots and what guards them"
author: Snitchwatch
date: 2026-12-25
branch: fix/review-allow-says-what-it-covers
id: l-c95cf0f4
scope: repo
status: active
src: agent
touches:
  - crates/snitchwatch-kirigami/qml/PendingDecisionSheet.qml
  - crates/snitchwatch-kirigami/qml/PromptReviewSheet.qml
  - crates/snitchwatch-kirigami/src/connections_model/shown_names.rs
---

Decided: a button that sends an answer records offer() on press and submit() compares it only AFTER stillWaiting(), because stillWaiting() re-reads the row and can change PendingDecisionSheet's program or host. A click with no press (clicked() in tests, accessibility activation) has no snapshot and must still send. Why not rearm(): it would disarm the sheet for 750 ms every time the user picks a scope. Ruled out: a second off-screen guard for the Scope box in PromptReviewSheet; handBack() already takes focus from a scrolled or resized control, and with an open combo popup the box keeps focus so reveal() scrolls with it. Trap: addr gives a root() for unknown suffixes such as .lan and .example, so shown_names tail() needs has_known_suffix(), and banner test hosts must use a real suffix or the answers turn off. Trap: any test matching the sheet's Allow by exact text breaks, its label now carries duration and scope.
