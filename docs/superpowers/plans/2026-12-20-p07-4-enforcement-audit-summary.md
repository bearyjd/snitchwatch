# P07-4 Profile enforcement summaries

- Pin one settled summary per recorded activation, including a refused rule,
  and a 30-second summary when a rule remains pending.
- Identify pass inputs and accepted status updates with the same revision.
  Re-activating the same profile still resets statuses and requests a pass
  but preserves the existing audit deadline and cannot create another summary.
- Keep one timer with the existing profile tasks so waiting on a daemon rule
  reply does not delay timeout recording. Offer the summary under the switch
  lock through the bounded writer, without taking the pass lock.
- A switch or deactivation retires an unfinished summary. The current record
  format identifies the profile, but cannot link a delayed summary to a
  specific earlier activation of the same profile. Retiring the stale
  summary avoids misattribution and requires no historical timer backlog.
- Display counts in Recent changes. Use fixed reason categories only.

Unconfirmed rules count as pending. An accepted Clear also retires a pending
summary for the state it clears. A late daemon response may still update the
current rule view when the pass revision matches. It cannot overwrite the
audit snapshot taken at the deadline.
