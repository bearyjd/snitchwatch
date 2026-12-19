# Known-malware-IP matcher, slice 1

Component A only (not the scanner). Owner-approved design, 2026-12-19.
Branch `feat/threat-ip-matcher-slice1`.

## Goal

An opt-in, OFF-by-default check of each NEW connection destination against
two public malware-IP feeds, with matches shown on a read-only Findings page.
Slice 1 **only observes**. No Deny action, no desktop notification and no
auto-block (slice 2).

## Feeds (a small data table: `threat_feeds/feeds.rs`)

Fetched at runtime, never bundled, after the user enables the feature. Terms
were read from the official pages on 2026-12-19 (reachable from this session).

| id | name | URL | format |
|----|------|-----|--------|
| `feodo-ipblocklist` | abuse.ch Feodo Tracker (botnet C2 IPs) | `https://feodotracker.abuse.ch/downloads/ipblocklist_recommended.txt` | text: `#` comments, one IP per line |
| `spamhaus-drop-v4` | Spamhaus DROP (IPv4) | `https://www.spamhaus.org/drop/drop_v4.json` | NDJSON: `{"cidr":"1.10.16.0/20","sblid":..,"rir":..}` per line, last line `{"type":"metadata",...}` |
| `spamhaus-drop-v6` | Spamhaus DROP (IPv6) | `https://www.spamhaus.org/drop/drop_v6.json` | same NDJSON (v6 CIDRs). **Format of the v6 file inferred from v4; not fetched. UNVERIFIED.** |

Terms, as read:

- **abuse.ch Feodo Tracker**: `https://abuse.ch/terms-of-use/` s3.4 says Feodo
  Tracker is "free to use without limitations according to Creative Commons
  principles (CC0)", commercial and non-commercial; data is "best effort", no
  liability for false positives. Same page s7.3 bans high-volume scripted
  harvesting: our polling is one GET per 6 h per feed. No attribution
  required. Their page recommends refreshing every 5-15 min; we deliberately
  do not.
- **Spamhaus DROP**: `https://www.spamhaus.org/drop/` and
  `https://www.spamhaus.org/drop/terms/`: free of charge, no licence granted
  (s3.1), usable revocably (s3.3), "Please DO NOT auto-fetch the DROP list
  more than once per hour", "once per day is more than enough"; lists
  "should not be imported into your networks filters without subsequent
  reviews" (s4.2) and the name "Spamhaus" must not be used in marketing
  (s3.2). The legacy `drop.txt` is "still being populated" and will be
  deprecated, so we use the JSON files. **Terms of use for a commercial
  redistribution of this app are not settled and should be reviewed by the
  owner before a release; for slice 1 nothing is bundled or redistributed.**
  6 h refresh is within the hourly limit but above Spamhaus's "daily is
  enough"; the owner chose ~6 h. Flagged in the PR.
- The DNSBL fair-use policy Spamhaus links is separate and not read: UNVERIFIED
  (it concerns DNS queries, which we do not make).

The data table is the only place feeds are named. Adding or removing a feed
is one row (`FeedDef`) plus, for a new format, one `FeedFormat` arm.

## Design

All new code lives in `crates/snitchwatch-bridge/src/threat_feeds/` and
`ws_messages/threat_feed_wire.rs`, `ws_server/threat_feeds.rs`; hotspots get
only hook lines.

- **Fetch reuse, not the subscription pipeline.** Feeds are NOT
  `BlocklistsManager` subscriptions: that would install `lists.*` deny rules
  (that is slice 2's auto-block) and `format::parse` is domain-oriented. We
  split `blocklists::fetcher::fetch_checked` into `fetch_body_checked` (the
  guarded client: https only, redirect guard, address policy, no proxy,
  timeout, streaming size cap) which `fetch_checked` still calls, then
  `process_body`. Existing fetcher tests stay unchanged. A
  `ThreatFeedFetch` trait (`async fn fetch(&self, url) -> Result<Vec<u8>,
  String>`) lets tests inject a fake: no test touches the network. The feed
  GET is plain: no cookies, identifiers or query. User agent is the existing
  `snitchwatch/<version>`.
- **Caps.** Body at most 4 MiB (`MAX_FEED_BODY_BYTES`; real DROP v4 is ~108
  KiB), at most 50,000 entries per feed (`MAX_ENTRIES_PER_FEED`), lines at
  most 512 bytes (`MAX_LINE_BYTES`). Entries broader than /8 (IPv4) or /16 (IPv6)
  are rejected (`MIN_PREFIX_V4`, `MIN_PREFIX_V6`): a corrupt or hostile feed
  must not be able to flag most of the internet, so such a feed fails whole.
- **Parser** (`parse.rs`): strict and bounded. Lines are CRLF-tolerant; `#`
  and `;` comments (whole-line and trailing); blank lines ignored. Text
  format: an IP, or a CIDR. NDJSON: one JSON object per line, `cidr` string
  required, the `{"type":"metadata"}` footer skipped, any other line is an
  error. Any bad line fails the WHOLE feed, so a half-garbage body never
  replaces a good list. Host bits set in a CIDR: **rejected** (a sloppy
  `10.0.0.1/8` would silently widen what we match). Prefix out of range,
  non-UTF-8 and over-cap input: rejected. A body with no entries at all is
  rejected as garbage (a feed that really goes empty keeps the old list and
  shows "last refresh failed"; that is the conservative failure). No panics:
  proptest-style fuzz over arbitrary bytes plus a `garbage.bin`-like fixture
  under `tests/fixtures/threat_feeds/` (Feodo text with CRLF and trailing
  comments, a Spamhaus DROP NDJSON sample with its metadata footer, and a
  binary `garbage.bin`; see the README there). The sample entries use
  documentation ranges, not real listings.
- **Matcher** (`matcher.rs`): per address family, a `Vec` per prefix length
  that is present, sorted by masked network. A lookup masks the address per
  present length (at most 33 for v4, 129 for v6) and binary-searches, most
  specific first. No new dependency; nested CIDRs from several feeds all
  resolve and the most specific wins. `::ffff:a.b.c.d` destinations are
  looked up as IPv4. Empty, hostname or unparsable `dst_ip` is skipped.
  The matcher is immutable behind an `Arc`, swapped whole when a feed
  refreshes (atomic replacement in memory).
- **Storage** (`store.rs`): `<state>/threat-feeds/state.json` (consent: text
  id + time) and `<state>/threat-feeds/<id>.json` (`fetched_ms` + entries),
  written with the existing `state_file::write` (0600, temp file, fsync,
  rename, dir sync) and read with `state_file::read` (no symlink, owner,
  size). A corrupt or oversized cache file is ignored and the feed starts
  empty. Findings are NOT persisted at all (see below).
- **Refresh** (`refresh.rs`): on enable (and at start when already enabled)
  fetch every feed now, then every 6 h + up to 15 % jitter (`rand`, already a
  dependency). A failed feed keeps its previous good list and backs off
  1 h, 2 h, 4 h (`BACKOFF`), in-memory, on `tokio::time` (tests pause the
  clock, no sleeps). No feed is fetched twice within `MIN_GAP` (1 h, the
  Spamhaus rule), including by switching it off and on again: the time of
  the last fetch is kept across disable. A restart with a fresh saved list
  does not fetch. Known limit: a restart right after a FAILED first fetch
  (no saved list, and the attempt time is not persisted) fetches again, so a
  crash-looping bridge on a dead network retries once per restart; systemd's
  start limit bounds that. Feeds are fetched one at a time. Disable stops the loop and clears the in-memory lists, matcher and
  ring; the cached files are deleted.
- **Service** (`service.rs`): `ThreatFeeds` holds enabled flag, per-feed
  status, the matcher and the findings ring. `observe(&ConnectionRow)` is
  synchronous, non-blocking (a short `std::sync::Mutex`, no I/O) and a no-op
  while disabled.
- **Findings ring** (`findings.rs`): capacity **200**. Each is (feed id +
  name, matched entry as text, list-updated time, first/last seen, count,
  connection summary: process, process path, dst ip/host/port, protocol,
  action). Repeats of the same (feed, entry, dst ip, process path) bump
  `count` and `last_seen` instead of adding rows (the count is observations
  of the same program reaching the same listed address, not unique connections) (daemon pings repeat
  events). Oldest by last seen is evicted. Process and host text is
  attacker-influenced and passes through `translator::verdict::sanitize_for_display`
  before it is stored. In memory only: a bridge restart forgets findings.
  That is documented in the page.
- **Hook**: one `observe` per new decided row in `grpc_server` `ping` (after
  the cache and rules locks, before the broadcast send, with no lock held) and one in `ask_rule`
  (prompted connections). Both the same bounded call. Nothing scans the
  history store: slice 1 touches no recorded history and has no rescan mode.
  (Recorded history is only ever scanned if recording is on; slice 1 does not
  scan it.)

## Wire (capability `threatFeedsV1`)

Not in `advertised()`. Pushed in `handle_socket` only when the server was
built with a threat-feed service (`WsServer::with_threat_feeds`), like history.
An older bridge never advertises it, and the GUI then shows "This bridge
doesn't support threat feeds. Update Snitchwatch." and sends nothing.

Client -> bridge, strict (`deny_unknown_fields`, valid `requestId`, no
duplicate keys), decoded in `ws_messages/threat_feed_wire.rs`:

- `threatFeedsStatus {requestId}`
- `threatFeedsEnable {requestId, consentTextId: "threat-feeds-v1"}` (feed
  URLs are NEVER on the wire; the bridge's table is the only source)
- `threatFeedsDisable {requestId}`
- `threatFeedsFindings {requestId}`

Bridge -> client, to the asking connection ONLY (reply channel, never the
broadcast; `forward_outbound` rejects them from the broadcast channel):

- `threatFeedsResult {requestId, outcome}` with `outcome` tag `status`
  (`enabled`, `consentTextId`, `refreshIntervalSecs`, `feeds[]` with id,
  name, url, license note, `lastUpdatedMs`, `entries`, `lastError`,
  `lastAttemptMs`), `findings` (`status` plus `findings[]`, `cap`),
  `invalidRequest`, `unavailable`, `failed`.

A malformed frame gets `invalidRequest` (needs one new `threat_feeds: bool`
on `IntentDecodeError`, set `false` at the existing constructors).

## Findings stay local

Findings are never in a broadcast, never in `analysis_export` (the cache
projection has no field for them) and never in `diagnostics`/the GUI
diagnostics snapshot (the text copied for support). Tests: (1) seed a finding
with a distinctive IP and feed name next to a matching cache row, build the
export document and assert neither string appears; (2) source guards: no file
under `analysis_export/`, `diagnostics/`, the Kirigami `analysis_export*` or
`diagnostics*` sources references `threat_feeds`/`ThreatFeeds`; (3) the
findings reply is rejected from the broadcast path.

## GUI (Kirigami)

New `threat_feeds_controller.rs` (cxx-qt, modelled on `HistoryController`,
JSON properties, replies routed through their own broadcast so they never
hit the shared feed), `ThreatFindingsPage.qml`, and one line each in
`build.rs` (qml file + rs file), `lib.rs`, `main.qml` (controller, component,
page map) and `GlobalDrawer.qml`. The page shows: the exact feed URLs before
enabling and an explicit Enable button (consent text id `threat-feeds-v1`),
an off state, the findings list, the last refresh per feed, a
shared-infrastructure / false-positive warning, and the honest unavailable
state on a bridge without `threatFeedsV1`. Read-only: no action buttons.

## Tests (written first; each fails before its implementation)

1. `parse_tests`: comments, CRLF, v4/v6, CIDR, host bits, junk, NDJSON footer,
   caps, garbage fixture, fuzz (never panics).
2. `matcher_tests`: containment edges, /0, /32, /128, nesting, v4-mapped v6,
   skipped destinations.
3. `findings_tests`: cap and eviction, dedupe count, sanitization.
4. `service_tests` with a fake fetcher and paused clock: off by default (no
   fetch before enable), enable fetches and matches, failed or garbage refresh
   keeps the previous list, 6 h cadence, backoff, disable clears.
5. `threat_feed_wire` tests: strict decode, unknown id/field rejected,
   capability only when built.
6. `tests/threat_feeds_ws.rs` (bridge) and `tests/threat_feeds_ws.rs`
   (bridge-cli, a whole bridge with a persistent state folder and a restart):
   real Unix WebSocket, scripted rows through `observe`, enable/status/findings round trip, privacy of replies, capability.
7. Export / diagnostics exclusion tests (above).
8. Fetcher regression: the existing tests unchanged, plus a new test that
   `fetch_body_checked` enforces the cap, https only.
9. Kirigami: controller JSON decode unit tests and a QML test for the page's
   unavailable / consent / findings states; the full Kirigami suite.

## Risks

- Spamhaus terms of use and v6 file shape are not fully verified (above).
- A feed IP on shared infrastructure (CDN, cloud) produces false positives;
  stated on the page and in each finding.
- DROP lists whole netblocks: a hit means "an address in a flagged range",
  not "this host is malicious".
- Findings are lost on restart and capped at 200 (documented).
- A prompted connection is observed once at `ask_rule` and again when its
  decided event arrives in `ping`, so its finding count can be 2 for one
  connection (counts are observations, not unique connections).
- cxx-qt GUI work cannot be seen in a real display here; only the offscreen
  QML tests are run.

## Not in this slice

Deny action, notifications, auto-block (slice 2); rescanning history;
per-feed toggles; user-added feeds; persisted findings.
