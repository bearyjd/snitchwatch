# Threat feeds follow-ups (issue #488)

Component A only. Branch `fix/threat-feeds-488`. Builds on the merged slice 1
(`2026-12-19-threat-ip-matcher-slice1.md`) and slice 2
(`...-slice2.md`). The matcher is opt-in and off by default; this PR closes
the findings of the adversarial reviews of #484 and #486 that are about the
threat feeds themselves. (The #481 and #483/#480 leftovers named in the issue
are other work and are not touched here.)

## Wire and capability impact

New capability **`threatFeedsConsentV2`**, pushed next to `threatFeedsV1`
only when the bridge was built with the service. Why: the enable request
gains an optional `feedsDigest`, and `RequestDto` is `deny_unknown_fields`, so
a v1-only bridge would reject it. Rules:

- Bridge to client (additive, no capability needed to read them, ignored by an
  older GUI): status gains `feedsDigest` (digest of the bridge's own feed
  list), `reconsentRequired` (a saved choice exists for another list),
  `maxListAgeSecs`, and per feed `expired`.
- Client to bridge: `threatFeedsEnable {requestId, consentTextId,
  feedsDigest?}`. A GUI sends `feedsDigest` only on a session that advertised
  `threatFeedsConsentV2`, computed by `threat_feeds::consent::feeds_digest`
  from the ids and URLs **it rendered**, never read back from the bridge. The
  bridge refuses a digest that is not its current one with the new outcome
  `consentStale` (status attached, nothing enabled, nothing saved): the user
  is shown the new list and asked again. A request without the field (an older
  GUI) binds to the bridge's current list, which is what that GUI rendered
  from the same bridge's status.
- A new GUI on a v1-only bridge sends no digest, sees no `feedsDigest` /
  `reconsentRequired` and shows no re-consent notice (nothing can be stale:
  that bridge does not bind consent to the list). Tested.
- Consent wording (`consent-text-begin/end`, hash pinned in
  `tests/threat_feeds_consent.rs`) is NOT changed; the "the list changed,
  review it and enable again" text sits outside that block.

## Design decisions (what the issue left open)

1. **Consent digest** (`threat_feeds/consent.rs`, SHA-256, `sha2` already a
   bridge dependency): over the sorted `id` + URL pairs with a domain tag.
   Sorted, so reordering rows is not a change in what is fetched. `Consent`
   gains `feeds_digest` (`#[serde(default)]`). At start a saved
   `enabled: true` whose digest is missing or different is treated as **off**
   and fetches nothing; status says `reconsentRequired`. Every currently
   enabled user (a saved consent has no digest yet) drops to off exactly once
   after this lands; nothing has shipped in a release with the feature, so
   this is the correct, conservative migration. Enabling again saves the new
   digest. `handle()` itself checks `consent_text_id` (defence in depth: the
   decoder checks it too, a caller that builds the message directly must not
   bypass it).
2. **Empty feeds and age.**
   - A body that has comment or metadata lines (or entries) but **no entries**
     is a valid empty list: the feed's list becomes empty, no error. A
     **zero-byte or whitespace-only** body stays a failure
     (`ParseError::Empty`, "The feed was empty"): that is what a broken
     transfer looks like, and the previous list is kept (until it expires).
   - Lists expire: `MAX_LIST_AGE` = **3 days** (well above 6 h + 15 %
     jitter + 4 h backoff, so ordinary failures never trip it). Age is
     monotonic (`Instant`) so a wall clock that goes backwards neither
     extends nor ends a list; at start a cached list whose fetched time is
     in the future or older than the limit is not loaded. `tick()` folds the
     earliest expiry into its next-wake time, drops expired lists and rebuilds
     the matcher without them (not filtered in `observe`: an expired, more
     specific entry would shadow a live one). Status reports `expired` per feed
     and `maxListAgeSecs`; the GUI says "expired, not in use" instead of the
     false "still in use".
3. **GUI `Range::parse`** calls the bridge's `threat_feeds::parse::public_entry`
   (prefix floors, host bits, non-public overlap), so the GUI cannot disagree
   with the bridge. It also keeps its own "shorter than the whole address".
4. **denyChoices** is computed once per reply in `interpret` (pure, bounded
   to `FINDINGS_CAP` = 200 findings, the rest dropped) and attached to each
   finding as `choices`; QML reads `modelData.choices` and no longer calls into
   Rust per delegate. The invokable is removed. The QML `findingKey` no longer
   includes the destination (dedup below).
5. **Display text.** Bridge: findings use `sanitize_plain` (control and
   display-hazard characters out, cap with an ellipsis, **no HTML
   escaping**); `sanitize_for_display` is unchanged for notifications and logs.
   GUI: `threat_deny::clean` uses the bridge's `strip_display_hazards` (one
   definition of "hazard": U+2028/2029, zero-width, every Cf character).
6. **Non-public** gains 192.0.0.0/24 and 198.18.0.0/15. `Matcher::lookup`
   normalises NAT64 `64:ff9b::/96` and 6to4 `2002::/16` to the embedded IPv4
   and looks that up first; IPv6 entries are then tried as before.
7. **attempts.json survives Disable** (chosen over "document only", since the
   issue names the hole): the file holds only per-feed attempt time and
   failure count, no connection data. `forget_all` removes everything else
   and leaves the folder with that one file; construction loads attempts and
   seeds the in-process last-fetch **whether or not consent exists**;
   enable/disable no longer clear the in-memory attempts (or the next save
   would rewrite the file with fewer feeds). So disable, restart, enable
   waits out `MIN_GAP`. `remove_all` (used only by the folder-is-a-link
   refusal path and tests) is split from `forget_all` so a left-over attempts
   file is not reported as `disableIncomplete`.
8. **Findings ring.** Dedup key is `(feed, matched entry, program)`, count
   bumped, latest connection kept: 200 distinct addresses in one listed
   netblock are one finding. Eviction and snapshot order use a monotonic
   sequence (bumped on insert and on each repeat), not `last_seen_ms`, so a
   backwards wall clock cannot make new findings the eviction candidate.
9. **Race tests** need a seam: a `#[cfg(test)]` checkpoint in `refresh_one`
   (two named points: after commit, before the matcher swap; and before the
   final persist). It parks the refresh until the test lets it go. The swap
   test drives disable **and** enable inside the window (only then does the
   epoch comparison alone matter, since `enabled` is true again); the persist
   test drives a full disable inside the window and asserts no file is
   written.
10. **Coverage cap** (1/64) tuning is skipped: no real DROP file is reachable
    from this environment. The cap stays as is and nothing is claimed.

## Files

New: this plan; `threat_feeds/consent.rs` (+ tests);
`threat_feeds/expiry.rs` (the pure age rule); `threat_feeds/service_seam.rs`
(test-only checkpoints for the race tests); new tests in `consent_tests.rs`
and `followup_tests.rs`.
Touched: `parse.rs` (valid empty, `public_entry`, ranges), `matcher.rs`
(NAT64/6to4), `findings.rs`, `service.rs` (kept small: logic in the new
modules), `store.rs`, `bridge_capabilities.rs` and its pinned list test,
`ws_server.rs` (one push), `ws_messages.rs` + `threat_feed_wire.rs` (digest,
status fields, `consentStale`), `translator/display.rs` (`sanitize_plain`,
`is_display_hazard` stays private; GUI uses `strip_display_hazards`),
Kirigami `threat_deny.rs`, `threat_feeds_controller.rs`, `bridge_runtime.rs`
(capability flag), `ThreatFeedsPage.qml`, `threat_deny_qml.rs`; codemaps; the
slice-1 plan text this changes (empty bodies, Disable and `attempts.json`, the
dedup key).

## Tests (written first, each seen failing)

Bridge: parse (valid empty, blank body, 192.0.0.0/24, 198.18.0.0/15,
`public_entry`); matcher (NAT64, 6to4); findings (200 addresses in one
netblock is one row, backwards clock); consent digest (stable, order
independent, changes with a URL); service (re-consent at start, stale digest
refused, `handle` refuses a wrong consent id built directly, empty list
clears matches, expiry drops matches and shows `expired`, a cached expired
list is not loaded, plain text not escaped, disable/restart/enable honours
`MIN_GAP`, the two race tests); wire (digest decode, capability string,
status fields); bridge and bridge-cli WS tests for the capability and the
stale outcome.
GUI: `Range::parse` floors and non-public, `clean` strips U+2028/2029, ZWSP,
Cf; `interpret` attaches bounded `choices` and truncates; a v1-only session
sends no digest; QML test for the re-consent and expired states.

Every new guard is mutation-checked (the check removed or inverted, the test
must fail) and the results are in the PR body.

## Risks

- The new capability is one more thing to keep in step; the GUI treats it as
  optional.
- A stale-digest refusal needs the GUI to refresh the list it shows; the
  outcome carries the status so it can.
- Keeping `attempts.json` after Disable leaves one small file; the Disable
  dialog's promise (lists and findings deleted) stays true and is not widened.
- Nothing here can be seen on a real display; offscreen QML tests only.
