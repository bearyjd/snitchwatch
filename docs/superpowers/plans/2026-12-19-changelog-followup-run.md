# CHANGELOG entries for the 2026-12-19 follow-up run

## Goal

Record the items merged in the follow-up run (#480, #481, #483, #484, #486)
under `## Unreleased` in `CHANGELOG.md`, and fix the `ROADMAP.md` statements
that became false or newly true. Docs only.

## Files

- `CHANGELOG.md`: a bullet each for the hardening of 10b (#481, with the
  10b bridge feature #477 it hardens), the review leftovers (#483), the PR 15
  docs guard (#480), and a new "Known-malware IP feeds" subsection (#484,
  #486).
- `ROADMAP.md`: status line moved to current main, the history section
  (retention reduction and range delete exist on the bridge, not in the GUI),
  and a new threat-feed section.
- This plan.

## Rules

- Only merged PRs are listed, each linked. Wording follows each PR's "NOT
  verified" section: no claim of a real-GUI, real-host or live-feed check.
- #477 had no changelog entry; it is described in one clause because #481
  cannot be read without it. No other unlisted PR is added.

## Tests

No code changes, so no failing test applies. Checks run instead: every PR
number cited is merged on main (`gh pr view`), every capability string and
file named exists in the tree, and no new line exceeds the file's width.

## Risks

- Overstating: slice 2 Deny only opens the rule editor; nothing is blocked
  automatically. The feeds are off by default and findings are local only.
- Spamhaus terms and the 6 h refresh interval are an open maintainer
  decision (see #484); the entry says so.

## Wire and capability impact

None from this PR. The entries describe `historyScopedDeleteV1` (#477) and
`threatFeedsV1` (#484), both already merged.
