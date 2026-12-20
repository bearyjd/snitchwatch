# O04-3 Bridge support bundle section

Implement O04 Part D's bridge section on the correlation and log-ring slices.
Review the bridge-only data shape before exposing it on the wire.

1. Use an explicit section shape and pseudonymise the active profile with a
   fresh key. Redact log text and trim the oldest entries to the section cap.
2. Snapshot aggregate state only. Use the history reader registry for the
   gap count. Keep all blocking work off the inbound loop.
3. After P07-2's wire changes are stable, stamp the requesting connection and
   peer UID, reserve its reply slot, and cap work per connection and UID.
   Install the router at the shared bridge startup path under a five-second
   task timeout. Keep admission held until blocking work really ends.
4. Verify the payload shape and sensitive canaries, the size bound, private
   replies, the two admission caps, fixed Debug output, timeout, and verdict
   progress while a bundle build is blocked.
