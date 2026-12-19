# Known-malware-IP matcher, slice 2: Deny action and one notification

Component A only. Branch `feat/threat-ip-matcher-slice2`. Builds on
`2026-12-19-threat-ip-matcher-slice1.md` (feeds, matcher, Findings page,
`threatFeedsV1`), which has merged.

## Goal

1. A "Deny this address" action on a finding. It only **opens the existing
   rule editor, prefilled**; the user reviews and presses Save there. It never
   sends a rule, never auto-applies, never auto-blocks.
2. At most one desktop notification per window for new findings, coalesced
   into a count, honoring silent mode.
3. Feed-derived and connection-derived text is untrusted: plain text, length
   capped, control and bidi characters stripped, tested.

Findings stay local-only. **No wire change**: `threatFeedsV1` is unchanged, no
new message, no new field, no new capability. Both features reuse the existing
`threatFeedsFindings` request/reply, which is private to the asking
connection.

## (a) Deny action

- **Exact address (default).** The address is the `connection.dstIp` the
  daemon reported (what the user's connection really went to), not the feed
  entry. It becomes one `dest.ip` exact condition, action `deny`, duration
  `always` (the editor's defaults; the user can change them). No program, no
  port: "the destination" is the address, as the brief says.
- **CIDR, only on an explicit second choice.** Offered only when the matched
  entry is a CIDR wider than /32 (IPv4) or /128 (IPv6). A second button
  "Deny the whole listed range..." first shows what it affects: the number of
  addresses the range covers (exact for IPv4, "2^N" for IPv6, computed in
  `u128`), and how many of the findings currently loaded fall inside it. Only
  then does a button open the editor with one `dest.network` condition.
  There is no existing affected-count preview to reuse: read
  `connections_model/apply.rs` and `rules_model.rs` (the only `affect` hits,
  both unrelated comments) and grepped `src` and `qml` for "would match",
  "would affect", "would block" (only `rules/all_apps.rs` wording about a
  disabled rule). So this is the minimal honest version: it says what it
  counts (addresses in the range, and loaded findings inside it).
- **Existing flow, not a new one.** New pure module `src/threat_deny.rs`
  builds a `RuleDraft`; a new `RuleEditorController.denyDestination(text,
  asNetwork)` invokable starts it through the same `start("", None, &draft)` as
  `prefill` (so a stale `editingName` from an earlier edit cannot turn Save
  into an overwrite; tested). `RuleEditorSheet.startDenyDestination`,
  `RulesPage.openDenyDestination`, then `ThreatFeedsPage` emits
  `denyDestinationRequested(address, asNetwork)` and `main.qml` routes it
  (net zero lines there: the handler is inline on the existing page line).
- **Validation in Rust.** The text is parsed as an IP, or a CIDR with no host
  bits and a prefix below the maximum; anything else gives no draft and a
  fixed status. A hostile bridge cannot put free text into a rule condition.
  An IPv4-mapped IPv6 address is normalised to its IPv4 text (the matcher
  treats it as IPv4, and the daemon prints it that way).
- The editor's own `check` runs on the draft, so the policy the bridge
  enforces is the policy the user sees.

## (b) One rate-limited notification

Why not the bridge: a `Notice` variant would be a wire change (an older GUI
may not decode it), and `Notice` is broadcast to every client, which would put
finding data in a broadcast. Findings are pulled only while the page is open,
so with the page closed the GUI never learns of one. Decision: a GUI-side
background task.

- `src/threat_watch.rs`: a pure gate (`ThreatNotifier`, injected `Instant`)
  plus one async task spawned from `NotificationController::start_bridge_feed`
  (one line there, no QML). Why not reuse `CooldownGate`: its keys are per
  row or flow, and it has no count coalescing; `pending_notice::show_plain` is
  reused for posting. Every 60 s while a session advertises
  `threatFeedsV1` it sends `threatFeedsFindings` with its own request id
  (`threat-watch-N`) and waits for the matching reply on the same private
  `REPLIES` channel (made `pub(crate)`; both consumers ignore ids they did not
  send; a `Lagged` receive is treated as "no reply, try next tick"). While the
  reply says feeds are off, it asks only every 5 minutes (and looks again every 15 s, with no request,
  while no session advertises the capability). Cost when off: one
  tiny request per 5 minutes, only on a bridge that has the capability.
- **Dedupe**: per `(feedId, matchedEntry)`, not the finding id (ids restart
  with the bridge) and not the address (many addresses in one listed range are
  one entry). Bounded memory: 1024 remembered entries, oldest dropped.
- **Rate limit and coalescing**: at most one notification per 10 minutes.
  New entries seen inside the window are not marked as told; once the window
  ends the next poll posts one notification with the count of entries not yet
  told. A finding evicted from the bridge ring before then is not announced.
- **First snapshot**: not a baseline. Findings the user has not been told
  about are exactly what this is for (the GUI may start long after the bridge
  did), so they are announced once, coalesced. The told-set lives in the GUI
  process, so a GUI restart announces still-present findings again; accepted
  (findings are in-memory on the bridge, and it is one notification).
- **Disabled feeds** reset the told-set (the user's Disable forgets findings),
  not the rate-limit clock (toggling cannot be used to spam).
- **Silent mode** (Allow/Deny and record). The existing code holds back only
  prompt notices there (`DaemonAway` and the others still post); holding the
  threat notice too follows the brief ("honoring silent mode") and is new
  behaviour, not a copy of an existing rule. Nothing is posted and nothing is marked told, so the user hears of
  them after leaving silent mode. There is **no separate notifications
  on/off setting** in this app (searched `settings.rs`, `SilentModePage.qml`),
  and none is invented here.
- **Text**: fixed words plus one integer. No address, host, program or feed
  name: desktop servers may render markup and show bodies on a lock screen or
  in history, which would break local-only and (c). Posted through
  `pending_notice::show_plain` on a scratch thread, like the other plain
  notices. No action button ("Review" would need QML wiring and is left out).

## (c) Untrusted text

- `threat_deny::clean` strips control characters and bidi controls
  (U+061C, U+200E/F, U+202A-202E, U+2066-2069) and truncates by characters
  with a `...` marker. Applied in `threat_feeds_controller::interpret` to
  every string in the status and the findings, with per-field caps, before
  the JSON reaches QML.
- Every label that shows such text is `textFormat: Text.PlainText` (already
  true; a source guard now pins it for the whole page). A headless QML test
  feeds `<b>`, `<img src=...>`, an `<a href>` and a very long string through a
  finding and asserts the text shown is verbatim (no markup applied), capped.
- Never in a `PromptDialog` subtitle, `InlineMessage` or passive notification
  (rich text): the CIDR confirmation is a PlainText label.

## Files

New: `docs/.../2026-12-19-threat-ip-matcher-slice2.md` (this),
`src/threat_deny.rs` (+ `threat_deny/tests.rs`), `src/threat_watch.rs`
(+ tests), `tests/threat_deny_qml.rs`, `tests/threat_deny_route_qml.rs`
(runs the real `ThreatFeedsPage` line from `main.qml` in a window and follows
a click through the Rules page to the open editor).
Touched (small): `src/threat_feeds_controller.rs` (clean in `interpret`,
`REPLIES` visibility, `denyChoices` invokable), `src/rule_editor_controller.rs`
(`denyDestination`), `src/notification_controller.rs` (one spawn line),
`src/lib.rs`, `qml/ThreatFeedsPage.qml`, `qml/RuleEditorSheet.qml`,
`qml/RulesPage.qml` (few lines), `qml/main.qml` (net zero),
`tests/threat_feeds_qml.rs`.

## Tests (written first)

1. `threat_deny`: exact draft has exactly one `dest.ip` condition, `deny`,
   `always`, and `editor::check` has no problems; CIDR draft is one
   `dest.network`; garbage, host bits, /0../8 text, `/32`, a rule fragment
   such as `1.2.3.4 or x` are refused; mapped v6 normalised; address counts
   (v4 /20 = 4096, v6 /48 as 2^80); affected-findings count; `clean` caps,
   strips control and bidi, keeps ordinary text.
2. `threat_watch` gate: coalescing burst, window then release, dedupe by entry,
   bounded set, silent mode holds without marking, disabled resets the told
   set but not the clock, first snapshot announces, text has no untrusted
   words.
3. `interpret` cleans findings and status; markup stays literal text.
4. `RuleEditorController`: `denyDestination` after an edit resets
   `editingName` (Save is an add, not an overwrite) - at the sheet level via
   QML probe.
5. QML (`threat_deny_qml.rs`, `threat_feeds_qml.rs`): the Deny button emits
   the exact address and sends nothing; CIDR button hidden for a single
   address and shown with the count text for a range; hostile text is shown
   verbatim; a source guard that no label on the page is not PlainText.

## Risks

- The affected count for a range counts loaded findings (in-memory, capped
  200), not history. It says so.
- The poll adds one request per minute while feeds are on, per GUI. The
  bridge answers a findings request without logging and without any
  one-at-a-time rule per connection (read `ws_server/threat_feeds.rs`), so the
  watcher and the open page do not collide.
- The range choice's open state lives on the page (keyed by feed, entry and
  address), because the page's 5 s refresh rebuilds every delegate; a test
  pins it.
- A notification cannot be seen in this sandbox (no D-Bus notification
  server): only the gate and the fixed text are tested; posting reuses
  `show_plain`. The editor opening from the page is covered offscreen; no real
  display or Plasma session was observed.
- Silent mode suppresses the notice even though a malware hit is the kind of
  thing a user might want to hear about; consistent with the existing design,
  and the finding stays on the page.
- Spamhaus/feed terms: unchanged from slice 1 (nothing is bundled).

## Not in this slice

Auto-block, a notifications setting, a "Review" action on the notification,
persisted findings, scanning history.
