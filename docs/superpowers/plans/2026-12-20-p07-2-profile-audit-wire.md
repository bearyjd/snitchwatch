# P07-2 Profile audit wire

- Add strict protocol cases first. Reject duplicate or unknown fields, invalid
  request IDs, wrong consent text, and limits outside 1 through 100.
- Route valid requests through the bridge-cli correlation envelope. Reserve a
  private response before running work. Bound each connection to four workers
  and each UID to one outstanding clear or enable.
- Start the audit writer with the bridge and use the existing writer channels.
  Bound the wait for the writer to five seconds. A timeout leaves the mutation
  outcome unknown.
- Verify private replies, invalid requests, back-pressure, consent provenance,
  writer-backed paging, and legacy acknowledgement compatibility.
- Phase 3 connects profile transitions to the writer. Phase 2 pages records
  already in the store and records Clear operations.

## Integration with the existing writer

- The writer handles epoch ordering and admission to its own bounded queues
  under its producer mutex. The route has no manager switch-lock dependency.
  Reads and Clear/enable return a pending answer or a refusal. Disable uses
  the writer's independently bounded, coalescing waiter path.
- A five-second timeout releases the connection's reply and request slots.
  Clear and enable retain their UID mutation slot until the writer answers
  or exits, so a retry cannot claim another priority slot while work is queued.
- A request with an unambiguous valid ID and invalid fields gets a private
  `invalidRequest` reply. With no usable ID or response slot there is no
  reply or writer work.
- The phase-1 writer landed without its producer hooks. P07-1d must connect
  startup and profile transitions to the writer before the GUI is complete.
  P07-2 can read existing saved rows and record Clear operations. This phase
  leaves the owner-approved phase-4 enforcement summary (OD7) for its own work.
