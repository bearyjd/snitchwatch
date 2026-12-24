# Scanner: one failing check must not cost the whole report

## Problem

A loaded module with no module file made `modinfo -n` exit 1. That became an
I/O error which ended the scan: no report, and the module never named. Other
failing checks ended the scan the same way. The Secure Boot/lockdown snapshot
was stored before the findings, so a later failure lost the transition.

## Behaviour

- "No module file" and "owned by no package" are findings, with details that
  say which. "No module file" is kmod's exact not-found line (`LC_ALL=C`),
  empty or `(builtin)` output, or a path that is not there.
- Any other lookup failure leaves that module unchecked: the rest are audited,
  `module_anomaly_incomplete` names it, and `ModuleAnomaly` does not complete.
- Module lookups have a 5 s deadline each. No module's lookups start after the
  audit has spent 8 s. Both are in the watchdog's compile-time sum.
- A failed kargs, module, Secure Boot, lockdown or chkrootkit check is a skip.
  Store errors still abort.
- A primitive the watchdog kills fails like any other. So the scan asks
  `SystemFacts::watchdog_expired` before persisting and, if set, records and
  reports nothing.
- Findings, snapshots and the finish time are written in one transaction.

## Not changed

- When a weakening counts as resolved (owner decision).
- Exit statuses: the broker shows a report only for 0 and 2.

## Report and page

- An open finding whose check did not finish is still listed as outstanding,
  marked "not rechecked by this scan".
- The page calls a scan with an unfinished check incomplete, not clean. The
  routine skips (`file_drift_unowned`, `rootkit_signature`,
  `file_drift_base_tree`) don't count.
- Update the app before the scanner: an older app shows skips as clean.
