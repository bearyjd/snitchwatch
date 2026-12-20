# C06-2 process details

- Add an opt-in process-details store. Persist only consent and the setting through the shared safe state-file helper. Reject stale capture after disabling or re-enabling. Keep owner checks, age, count, and byte limits at the store boundary.
- At trusted daemon intake, retain only bounded, redacted process metadata. Preserve the existing connection row and history outputs. Remove details when a cache row is removed and expire idle details in the bridge.
- Batch home lookups with rule account lookups. A missing or delayed account lookup must never delay capture. Use generic home-path redaction until the cache supplies a safe owner home.
- Test default-off capture, lookup ownership and redaction, disable races, store bounds and row removal, settings persistence, and the detached account batch.
- Add private protocol routing and capability in the following pass after the O04 protocol changes land.

## Wire and startup

- Use strict typed decoding and transport-stamped ownership. Each reply reserves its originating socket's private channel. Settings writes run FIFO in a bounded blocking worker, with independent per-connection admission. The bridge owns this worker and the idle expiry task.
- Test private replies with two authenticated Unix sockets and a daemon AskRule, including consent provenance, owner mismatch, absence of raw canaries, unchanged row fields, and the off transition.
