# Bridge idle writes

Two writes the bridge repeats with nothing new to say.

## History writer

It committed a heartbeat every 5 s and woke 5 times a second.

- The 5 s tick stays, as an in-memory check: the clock watch samples on it, so
  clock-jump detection and the span of a jump gap are unchanged.
- A tick commits only for: an unrecorded clock jump, a due loss tally, a live
  pin older than the durable watermark, or 60 s since the tick that last
  committed (the twelfth tick after it). A live daemon's ping guard is at or
  past the watermark, so it is not by itself a reason.
- Between ticks and expiry passes the writer sleeps. Closing the queue (and the
  test-only forced expiry) sends a wake message. A session that has not started,
  a closed queue, a queue with no room for a wake and a zero interval are still
  polled every 200 ms. A tick takes one clock sample.

Coverage (l-b0e47e66: over-report, never leave a hole). An older watermark
claims less. The one way a late commit could claim more is a commit that would
have lowered it, which is the "pin older than the watermark" condition. Losses
reach the gap ledger as fast as before. The cost: after a crash or power cut the
`bridge-down` gap can start about 60 s before the crash, not 5 s, over events
that were in fact recorded in the last quiet stretch.

Not done: a longer tick. It would delay loss rows, during which the live session
reads as covered, and would widen what a jump gap misses on a step back.

## Blocklist refresh

`replace_entries_and_update` deleted and reinserted every host on each
download. It now reads the saved rows against the sorted download and, when
they are identical, writes only the subscription row. No stored hash or count:
those cannot see missing or partial rows. Rule installation is unchanged.
