---
title: An invisible item added to the window overlay swallows every click once a popup closes
author: Snitchwatch
date: 2026-12-24
branch: fix/prompt-banner-answers-in-place
id: l-6f92de4c
scope: repo
status: active
src: agent
touches:
  - crates/snitchwatch-kirigami/qml/PromptReviewSheet.qml
---

## Decided
The sheet that must ignore the second click of a double-click holds its click catcher inside its own popup item, sized past the window, not in the window overlay.

## Tried and ruled out
Parenting the catcher to the window's overlay, hidden until needed. Once a popup had opened and closed, the overlay stayed visible because it still had a child, and it took every click meant for the page. Nothing visible was on top, so it looked like the clicks were simply lost.

## Watch out
Never give the window overlay a permanent child. A catcher that must outlive a popup belongs on the window's content item instead.

In the code: openingShield in crates/snitchwatch-kirigami/qml/PromptReviewSheet.qml; coverWindow in qml/PromptSlotBanner.qml.
