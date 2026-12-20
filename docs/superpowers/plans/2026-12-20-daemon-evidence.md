# System daemon evidence for #356 and #178

Use optional gRPC metadata on the existing root-only system transport.
The protobuf schema stays unchanged. TCP and per-user connections cannot
negotiate this extension. The instance label correlates events and confers
no authority.

1. Match the 32 lowercase hex characters in `x-snitchwatch-instance` across
   Subscribe, Notifications, PostAlert and Ping. Stage a rule list for its
   process and adopt it on HELLO. Keep a bounded set of startup fallback
   alerts until their process owns the stream. An unknown identity retains
   the existing age-based fallback behavior.
2. Read `x-snitchwatch-lists` as sequence, budget refusals and other failures
   separated by colons. Only newer samples from the active process update
   the optional diagnostics field. Omit empty counts. Report no paths or
   list contents. A missing report gives no confirmation of enforcement.
3. Advertise `x-snitchwatch-refresh` equal to 1 and the current decimal
   `x-snitchwatch-rule-revision` in the Ping response. A refresh echoes both
   with a rules-only Subscribe. Check revision again under the commit lock,
   publish the snapshot and acknowledge the refresh. Never start another
   stream or trigger a reconciliation loop. On rejection, the daemon can
   retry from a later Ping.

Exercise startup ordering, transport fallback, equal-count changes, stale
replies and failure recovery. Run both repositories' test suites and the
[VM checks](../../RUNBOOK.md#system-daemon-evidence-checks) before declaring
the image verified. The upstream instance-id proposal is independent.
