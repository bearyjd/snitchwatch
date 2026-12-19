# CHANGELOG entries for the 2026-12-19 feature run

## Goal

Record the nine items merged on 2026-12-19 (#468 to #476) under
`## Unreleased` in `CHANGELOG.md`, and fix the one `ROADMAP.md` statement
that is no longer true. Docs only.

## Files

- `CHANGELOG.md`: new bullets in "Connection history" (gap labels,
  retention picker and Clear, operator docs) and a new "Desktop and rules"
  subsection (Status page, Connections chips and pivot, clone rule, rule
  insights, History and Host Firewall keyboard guards).
- `ROADMAP.md`: the connection-history section.
- This plan.

## Rules

- Only merged PRs are listed. Each entry links its PR.
- Wording follows the PR "NOT verified" sections: no claim of a real-GUI
  check, nothing stronger than the PR body supports.
- No wire change is described as new: every item here is client-side or
  docs, and the retention and Clear controls use the existing
  `historyControlV1` capability.

## Tests

No code changes, so no failing test applies. Checks run instead:
every PR number cited is a merged PR on main (`gh pr view`), every link
target in the new text resolves to an existing file, and the markdown
has no lines over the file's existing width.

## Risks

- Roadmap "main at <sha>" line moved to current main only for the
  statements verified against it (published GUI is still r16.2 per
  `gh release list`; control gate is exposed over WebSocket; retention,
  Clear present in the GUI source).
- Retention shortening (PR 10b) is not implemented in the GUI; the entry
  says raise only.

## Wire and capability impact

None.
