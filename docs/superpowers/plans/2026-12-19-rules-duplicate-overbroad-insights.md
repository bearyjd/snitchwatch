# Rules insights: duplicate and over-broad findings (R06)

## Goal

"Analyze rules" gains two evidence-based findings next to "Never decides" /
"May never decide" (#94, #101). Each cites the rule(s) and the reason, never
changes anything, and is silent when the evidence is not there.

- **Duplicate**: a rule identical to another one. It is flagged on every
  member of the group except the one that decides, and cites that one.
- **Over-broad**: an allow rule that constrains no destination and is the
  rule named by the shadow analysis for narrower rules (rules that do
  constrain a destination). It cites those rules.

## Design

New Qt-free module `rules/insights/overlap.rs`; `shadow.rs` is untouched.

- `analyze_until` (shadow.rs) is unchanged. `state.rs` / `Run::execute`
  call `overlap::find` after it, with the shadow findings; the result is
  `Analysis::Done { findings, overlaps }`.
- **Duplicate key** (all must be equal): `action`, `duration`, `precedence`,
  `nolog`, and a canonical operator. `description`, `created`, name do not
  matter. Canonical operator: leaf = (type, operand, data, case flag); list =
  sorted members (order is irrelevant to AND). A single leaf and a one-member
  list are *not* equated, and any operator the simulator cannot read makes
  the rule ineligible. Data is compared byte for byte (no case folding):
  conservative. Only enabled rules; managed rules (blocklists, packaged,
  read-only) and `850-profile:` rules never get a finding, and managed /
  profile rules are not group members either (a user rule is never called a
  duplicate of something that is not the user's to act on).
- The decider of a group is what the scan picks among identical rules: the
  first by name when the rules stop the scan (deny, reject, precedence), else
  the last. Every other member gets `Duplicate`, citing the decider.
- **Over-broad**: from the shadow findings. Rule `A` qualifies when it is not
  managed, `action == allow`, fully modelled with no `dest.*` atom (the
  `true` operand qualifies), and at least one shadow finding names it where
  the shadowed rule has a `dest.*` atom. Findings that rest on the regex
  engine become a separate `MayBeOverBroad` entry (text says "appears to").
  Cited rules: up to 3 by name, then "and N more".
- A rule can carry both (a list per rule). Row roles: `overlapKind`,
  `overlapText` (entries joined by a newline), `overlapBy` (first cited rule,
  for "Show rule"). Summary JSON gains `duplicates` and `overBroad` counts;
  `analysisText` adds a separate sentence only when either is non-zero, so
  the existing "never decides" wording and counts are unchanged.
- QML: `RuleOverlapNote.qml` (label + "Show rule") used by `RulesPage.qml`
  below the shadow note; the row's copy text includes it.

Wording avoids "redundant", "removed", "deleted", "disabled", "fixed": e.g.
"Same as 300-b: identical conditions, action, duration and precedence; 300-b
decides." / "Matches any destination and is the rule that takes precedence
over 3 narrower rules: a, b, c, so none of them decides."

## Tests (written first)

`rules/insights/overlap_tests.rs`, `row_tests.rs`, `state_tests.rs`,
`tests/rules_insights_qml.rs`.

- Positive: identical allow pair (later decides, earlier is flagged and
  cites it); identical deny pair (earlier decides); three identicals;
  operator list order irrelevant; differing description still a duplicate.
- Negatives, each alone must give no duplicate: different operand
  (`dest.host` vs `process.path`), direction (`dest.port` vs `source.port`,
  `dest.ip` vs `source.ip`), data, `sensitive` flag, `simple` vs `regexp`
  with the same data, action, duration, precedence, `nolog`; extra atom;
  disabled twin; managed twin (blocklist, packaged, read-only); profile rule;
  unreadable operator; one-member list vs a bare leaf.
- Over-broad: allow-all before/after narrower rules; `true` operand; flagged
  only when the shadow analysis names it; no finding when it has a `dest.*`
  atom, is a deny, is managed, is disabled, narrower rule is not shadowed
  (a deny exception after an allow-all), or the narrower rule has no
  destination atom. Regex-based proof gives `MayBeOverBroad`. Cap of 3 names.
- State: findings cleared on rules change / new run; counts in summary.
- QML: the row shows the finding, the link opens the cited rule, PlainText,
  banned words absent, summary sentence.

## Risks

- A duplicate is flagged only on proof of identity; "no finding" never means
  "no duplicate" (case variants, equivalent regexes, list-vs-leaf).
- Over-broad is only ever stated as a fact about shadowing the analysis
  already proved; it says nothing about what the connections get instead.
- O(n) hashing for duplicates; over-broad is O(findings). The existing
  2 000-rule limit and cancel flag still apply.

## Wire and capability impact

None. The analysis runs client-side over the cached rule list: no new
message, no capability string, and no "older bridge" state (it works with any
bridge that sends rules).

## As shipped (corrections after review, review-leftovers PR)

The design above was written before the code; the shipped design differs:

- `shadow.rs` IS modified: `analyze_until` calls `overlap::find` itself (after
  the shadow scan, with its findings), not `Run::execute`. `state.rs` carries
  the result.
- The QML test is `tests/rules_overlap_qml.rs` (new), not `rules_insights_qml.rs`.
- The sample wording above is indicative; the shipped text is in `overlap.rs`
  (it begins "Same as <rule>: identical conditions, action, duration, ...").
- Timed rules are never duplicates (changed in the review-leftovers PR): the
  duration counts from each rule's own creation, which the identity does not
  hold, so two alike rules expire at different times and the cited decider can
  go first. `identity()` still includes `duration`, but only "always" rules
  reach it now.
- Not verified by this plan: that a "findings cleared on rules change / new run"
  state test and a "banned words" check exist for every path.
- Known gap: no differential test checks a duplicate or over-broad finding's
  cited decider against the simulator (only hand-written unit cases do).
