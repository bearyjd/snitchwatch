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

## Decided
Anything that arrives late or grows on its own goes below Allow, Deny and Decide later. A reverse-DNS name is chosen by whoever owns the address; above the buttons it pushed them down after they armed, and a click on Deny landed on Allow. For whatever else still sits above them, a press does nothing for armDelayMs after the buttons move.

## Tried and ruled out
- Disabling the buttons while they settle: disabling the focused one hands the keyboard to the scroll view, so arrow and Home keys went nowhere after a window resize.
- Counting window coordinates: scrolling would hold the answers. A Flickable's content offset is left out.

## Watch out
- Clearing a test's arm delay is not enough; a probe also has to wait for the sheet to be settled before it clicks.
- The probe runner only fails on lines naming the probe URL or TypeError: a console message without the URL passes silently.

In the code: PendingDecisionSheet.qml (answersAt, settled), tests/decision_answers_stay_put_qml.rs, tests/support/probe_runner.rs.
