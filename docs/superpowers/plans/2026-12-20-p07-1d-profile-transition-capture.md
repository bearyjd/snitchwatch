# P07-1d Profile transition capture

- Pin the missing startup and manual activation rows through the real WebSocket
  path. Verify startup reads the saved active profile and reactivation still
  publishes the existing event without a second audit row.
- Attach the audit writer before starting the enforcer, watcher, and socket
  tasks. Submit startup and successful state changes while holding the same
  switch lock that orders profile changes.
- Admit audit mutations under that lock within the route deadline. Release
  the lock before waiting for the writer, and keep the UID slot until an
  admitted command finishes.
- Verify manual actors, network matching, consent, held-choice release, active
  profile deletion, and Clear ordering. Enforcement summaries remain OD7
  phase-4 work.
