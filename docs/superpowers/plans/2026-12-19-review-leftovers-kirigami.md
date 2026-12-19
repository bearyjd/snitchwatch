# Review leftovers (MEDIUM) from the 2026-12-19 feature run: Kirigami side

## Goal
Fix the MEDIUM findings the adversarial reviews left on the merged Kirigami PRs
(#468, #470-#476) that are cheap and clearly correct. No bridge or wire change.

## Fixed (each with a failing test first, then mutation-checked)
| PR | Finding | Change | Test |
|---|---|---|---|
| #468 | upstream-loss label says "at least this many" but the row shows no number | label is now "The daemon reported dropped events"; a guard rejects "at least"/"this many" in any label | `tests/history_qml.rs` |
| #470 | Clone from the row menu does nothing for a rule the editor cannot express (no readOnlyReason) | `RulesPage.cloneFromRow`: when refused, open the inspector with the Clone reason | `tests/rule_editor_sheet_qml.rs` |
| #471 | `country:` chips never flagged | `chips_with(query, geo_database)`: flags a non-two-letter code, and any country chip when the filter has no GeoIP database, with the summary's own text (`NO_GEO_DB_NOTE`); model passes `ConnectionFilter::geo_database_installed()` | `filter/chips/tests.rs`, `tests/connections_filter_chips_qml.rs` |
| #471 | dedupe was literal: `port:080`, `verdict:allowed` after `port:80`, `verdict:allow` | `same_value` compares ports as numbers, verdicts by meaning | `filter/chips/tests.rs` |
| #472 | identical timed rules were "duplicates" though they expire separately | timed rules are skipped by the duplicate scan; plan corrected | `rules/insights/overlap_tests.rs` |
| #474 | pivot banner says "the domain 192.0.2.7" | no "the domain" prefix when the key is an IP address | `tests/connections_destination_pivot_qml.rs` |
| #475 | a lost reply to Clear/retention (broadcast lag) gave no notice, and a timeout dropped a held outcome | `lost_reply_notice` / `unconfirmed_notice` (Qt-free), used by the lag reset and the 15 s timeout | `history_controller/tests.rs` |
| #475 | "Nothing was cleared" can be false for busy/unavailable/changed/too-many-carried (bridge may have finished an earlier leftover first) | those four say "The current history was not cleared" | `history_controller/tests.rs` |
| #476 | daemon row fails open to Healthy | Healthy only for the model's healthy sentence, else Unknown | `tests/status_page_qml.rs` |
| #476 | History row's permanent "Unknown" reads as a verdict | state word "See page" | `tests/status_page_qml.rs` |
| #476 | state word read bare by a screen reader | `Accessible.name` = "<heading>: <state>" | `tests/status_page_qml.rs` |
| #472, #476 | plan docs disagree with the code | "As shipped" sections appended to both plans | none (docs) |

Method note: several fixes and their tests were written together; each new guard
was then shown to fail by reverting (or neutralising) its fix, not strictly
red-first. Where the bridge decides "nothing was cleared": a stale token and an
invalid request are refused before `finish_leftover()` (`control_clear.rs`
`destructive()`), so they keep "Nothing was cleared".

## Skipped (not cheap, needs an owner decision, or cannot be verified here)
- #471 `verdict:other` for deferred rows and the grouped-mode restore (#474): owner/design call.
- #472 differential test for the new findings; #476 missing branch coverage tests.
- #473 arrow-key navigation for the zone cards, focus on busy toggle, Clear-dialog keyboard probe: needs design and real keyboard runs.
- #474 live-region announcement for the pivot banner: cannot be checked without a screen reader.
- #474 double model reset when pivoting from a flat list.
- #475 session-change/suspend dropping a held clear notice, and the controller wiring (deliver/confirm_clear routing) tests: need a refactor of `deliver` into a Qt-free router.
- #475 HistoryPage keyboard probe for the Clear dialog.
- #473 and the bridge-side MEDIUM/HIGH items (#475 retention continuation, vacuum limit, clock-jump cap, evicted gap merging, history_docs guards): bridge/wire or owner decisions; out of scope here.
- #476 StatusPage test branches (perUserBlocklists, count 0, singular wording, bridge drop after data).

## Risks
- The chips list is bound to `filterText`: if a GeoIP database is installed while a `country:` chip is shown, the chip's note updates on the next query change, not immediately.
- The lag/timeout wiring calls the tested helpers but is itself not exercised (no bridge session in the harness).

## Wire / capability impact
None. No bridge change, no new message or capability string; works unchanged on an older bridge. History consent wording untouched.
