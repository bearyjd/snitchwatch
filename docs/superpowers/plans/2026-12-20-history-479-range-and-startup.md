# History range deletion and bridge startup (#479)

Refs #479. This covers I1 and L5. The earlier
[continuation hardening plan](2026-12-19-history-479-continuation-hardening.md)
covers M1 and L1–L4.

## Range deletion

Refuse a nonempty range preview that would wipe the store. Repeat the check
with the writer stopped at confirmation, after verifying the token's set.
Direct the user to Clear using the existing unavailable outcome. The range
remains half-open and bound by the preview's maximum event ID. An event below
the lower bound, at or above the upper bound, or above that maximum ID
survives. Propagate query errors before attempting deletion.

Test preview refusal and explicit Clear, confirmation refusal after the
last survivor disappears, and successful confirmation when a newly
recorded event inside the range is protected by the ID ceiling. Keep
the half-open boundary, chunking, and no-match cases covered.

## Startup ordering

Remove the bridge service's ordering on `time-sync.target` so waiting for
clock synchronization cannot hold up socket-activated bridge startup.
Keep the runtime clock guard and document restarting before requesting a
fresh retention preview after a large clock step. Check the shipped unit's
active directives with the packaging tests.

## Verification

Run the bridge tests, the history control WebSocket fixture, and the
integrated bridge protocol tests with Cargo.
