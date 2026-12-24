---
title: "An idle history writer commits only once a minute, so anything that must be saved sooner has to ask for it"
author: Snitchwatch
date: 2026-12-24
branch: perf/bridge-idle-writes
id: l-83683abd
scope: repo
status: active
src: agent
touches:
  - crates/snitchwatch-bridge/src/blocklists/store.rs
  - crates/snitchwatch-bridge/src/history/capture.rs
  - crates/snitchwatch-bridge/src/history/capture_tests.rs
  - crates/snitchwatch-bridge/src/history/capture_writer.rs
  - crates/snitchwatch-bridge/src/history/control_support.rs
  - crates/snitchwatch-bridge/src/history/dormant_tests.rs
  - crates/snitchwatch-bridge/src/history/gaps.rs
  - crates/snitchwatch-bridge/src/history/gaps_repair_tests.rs
  - crates/snitchwatch-bridge/src/history/pinned_queue.rs
  - crates/snitchwatch-bridge/src/history/retention.rs
---

## Decided
The history writer still ticks every 5 s, but a tick only checks in memory. It commits when a clock jump or a due loss is waiting, when a live pin is older than the saved watermark, or after 60 s of nothing. Committing every tick cost constant disk syncs on an idle machine, and a lagging watermark only over-reports a gap after a crash.

## Tried and ruled out
A longer tick: loss rows would be late while the live session reads as covered, and clock-jump detection would get coarser.

## Watch out
New state that must reach disk promptly, and that used to ride on the heartbeat, has to be added to the check or it can sit for a minute. A test with a long tick also needs a clock that advances: a frozen one reads as a step back after 1 s, records a jump each tick and makes an idle writer look busy.

In the code: `Pulse::beat` and `work_waiting` in crates/snitchwatch-bridge/src/history/gaps.rs, `IDLE_BEAT_EVERY` in history/capture.rs, the clock in history/idle_tests.rs.
