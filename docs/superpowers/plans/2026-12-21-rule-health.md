# Rule Health Inspector

The Rules list already shows individual warnings. Give people one place to
review rule interactions without scanning every row or changing policy.

- Reuse the existing worker, analysis state, shadow proofs, overlap citations
  and conservative unused badge. Identify opposing actions in proven or
  possible shadow pairs without inferring a final verdict.
- Present a read-only inspector from Rules with filters and named links to
  existing rule details. Explain limited hit evidence and uncertain matches.
- Bound the result and UI work. Never show findings for a stale analysis.
  Refresh usage evidence while the inspector is open. No new history, disk
  writes or bridge operations.
- Exercise mixed actions, duplicates, uncertain coverage, count gaps, rule
  changes, limited results and keyboard navigation. Run the desktop tests,
  Clippy, review and CI before merging.
