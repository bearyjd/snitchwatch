---
title: "Release file locks explicitly, because a starting child process keeps a copy"
author: Snitchwatch
date: 2026-12-23
branch: fix/saved-search-lock-release
id: l-3d57dabc
scope: repo
status: active
src: agent
touches:
  - crates/snitchwatch-kirigami/src/learned/store.rs
  - crates/snitchwatch-bridge/src/history/control_support.rs
---

## Decided
An advisory file lock in the desktop app is released with an explicit unlock when its guard is dropped, not by closing the file. The lock belongs to the open file, so a child process that is starting holds a copy of it until it execs, and the lock outlives our close. The unlock frees it for every copy.

## Tried and ruled out
Retrying the save, or waiting in the test: this hides the window, and saving a search deliberately tries only once so the window never blocks. Treating it as a test-only problem: the app itself starts a child process to check an imported location database, so a user could in principle see the same message.

## Watch out
The symptom is a random "Another Snitchwatch window is updating saved searches" failure in one test of a large parallel run, with nothing in the change related to it. It was confirmed with a duplicated descriptor, which shares the lock the way a starting child does; the original timing in CI was not captured. The bridge's history lock has the same property and its tests wait for the lock to become free instead.

Copying a Qt build directory from another worktree fails with "Conflicting include_prefixes for cxx-qt"; use a fresh target directory.

In the code: `HeldLock` in `crates/snitchwatch-kirigami/src/learned/store.rs`, used by `learned`, `connections/seen_programs.rs` and `history_controller/investigations.rs`. Test: `dropping_the_lock_frees_it_while_a_child_process_still_has_a_copy`. The bridge's test helper is `start_after_drop` in `crates/snitchwatch-bridge/src/history/control_support.rs`. CI job: `kirigami`, first seen on PR #537.
