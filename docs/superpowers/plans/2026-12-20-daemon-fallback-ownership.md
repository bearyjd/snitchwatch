# Monitor fallback ownership across daemon streams (#356)

A tagged notification stream owns monitor fallback evidence until the
bridge selects another stream. Missing or malformed instance metadata
cannot overwrite its report. Other generic daemon alerts keep their
existing treatment.

Reuse the bounded queue for startup reports and for hidden fallback
reports from a tagged predecessor. Restore a report only if the matching
instance becomes current again. Switching to a legacy stream hides tagged
evidence, and switching to a tagged stream discards unattributed legacy
fallback. The age heuristic still applies between legacy sessions.

Explicit clear and diagnostics recheck discard both visible and parked
fallback. A watchdog outage hides the sampled fallback while preserving
the tagged process's report for reconnect. Compare stream ownership under
the command lock so a delayed legacy alert cannot overwrite current
evidence during a stream change or after a watchdog sample.

Verify the rejected late alert over HTTP/2 and test tagged and legacy
stream rollback, watchdog hiding, and explicit clear. Run the focused
bridge, daemon alert, watchdog, and diagnostics Cargo tests.
