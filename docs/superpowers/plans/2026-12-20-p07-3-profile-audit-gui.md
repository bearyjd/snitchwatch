# P07-3 Profile audit GUI

- Verify that a first page reports the network recording state and the uid
  that gave consent. The existing Networks request changes state, so the
  private Page reply gains an optional read-only settings snapshot.
- Keep the audit view scoped to the authenticated profileAuditV1 session.
  Match replies to live request IDs. Clear pending work and rows on disconnect.
- Add a collapsed Recent changes section with bounded older-page navigation,
  absolute and relative times, gap and persistence labels, and confirmation
  for Clear and network recording changes.
- Keep failure messages truthful when disk writes or erasure fail. Show the
  location and shared-access disclosures in the section and consent flow.
- Exercise the Qt-free view state, QML interactions and demo rendering.
  Enforcement summaries remain phase 4.
