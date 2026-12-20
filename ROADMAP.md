# Snitchwatch roadmap

The 2026-12-20 source snapshot covers main through [`5e036ecd`](https://github.com/bearyjd/snitchwatch/commit/5e036ecd17ef3a0078c2e86d0fe539418c610e4a).
The Connections section also covers IP research in the r17 source.
See the [changelog](CHANGELOG.md) for published release history.

## Publication and deployment

- The latest [stable GUI](https://github.com/bearyjd/snitchwatch/releases/tag/r16.2)
  is the r16.2 Flatpak from `552eb6f8`. It raises the existing window on a
  second launch and follows the connected daemon's policy for source-network rules.
- Source on main includes the [Host Firewall page](https://github.com/bearyjd/snitchwatch/pull/452).
  A native build or a newer Flatpak built from that source can show firewalld
  zones and preview and apply service and port edits to Live or Saved settings.
  Availability and authorization come from the host's firewalld.
- The Bazzite Tower system image uses a separately reviewed source pin for
  the bridge. The accepted pin is `468425c1`. The GUI Flatpak has its own
  build and release process. [Tower source pin](https://github.com/bearyjd/bazzite-tower/commit/7e81ad4e1f9e40b2e50fcd4bc78dcaa0d9388a34)
- The root-only daemon socket is deployed and verified. Loopback TCP remains
  available for local development behind `SNITCHWATCH_DEV_TCP=1`. [#35](https://github.com/bearyjd/snitchwatch/issues/35)

## Connections in r17 source

- In grouped results, collapsing a group keeps it closed while the filter
  stays the same. Changing the filter can expand matching groups. A matching
  pending decision can expand its host under open parent groups.
  [#503](https://github.com/bearyjd/snitchwatch/pull/503)
- **Research…** previews a lookup for a concrete public IPv4 connection.
  All providers start off. Hurricane Electric, rdap.org, and custom providers
  require an explicit **Open in browser** click in the preview. AbuseIPDB
  remains preview-only pending manual verification. [IP research](README.md#privacy)

## Connection history

- Main has opt-in SQLite capture, retention, gap accounting, a paged reader
  and a control gate exposed over the authenticated WebSocket. Recording is
  off by default. Schema v5 distinguishes eviction marker kinds. The bridge
  migrates older supported stores when opening them for recording. Older
  bridge versions refuse v5.
- The authenticated WebSocket supports `historyControlV1` with
  `historyPreview`, `historyClear` and `historyDelete`. Preview tokens
  belong to one connection. Replies distinguish a confirmed change from
  partial cleanup and an unknown outcome. [#462](https://github.com/bearyjd/snitchwatch/pull/462)
- The bridge can also shorten retention and delete a time range, each as a
  preview and then a confirm, advertised as `historyScopedDeleteV1`
  ([#477](https://github.com/bearyjd/snitchwatch/pull/477), hardened in
  [#481](https://github.com/bearyjd/snitchwatch/pull/481)). The desktop does
  not use these requests yet, and reducing the storage budget stays refused.
- The History page uses `historyFilterV1` for server-side filtering and time
  ranges. It shows parsed search chips, a range picker and the time span
  actually scanned, even when a page finds no matches. Older bridges keep
  the existing page filters and paging controls.
  [Protocol #499](https://github.com/bearyjd/snitchwatch/pull/499) ·
  [Controller #501](https://github.com/bearyjd/snitchwatch/pull/501) ·
  [History search bar #502](https://github.com/bearyjd/snitchwatch/pull/502)
- The r17 source adds `historyV1` status, consent, paging, and selected-event rule
  evidence. The desktop shows redacted recorded and current rule snapshots,
  supports page filters and bounded older-page search, and labels gap loss
  totals as estimates. Plain-language gap-cause labels, a Clear action with a
  preview, and a raise-only retention picker are also in the source; shortening
  retention stays in the bridge interface. Tower's accepted pin supports
  `historyV1`. Scoped deletion and server-side filtering need a later pin.
  [Connection-history implementation plan](docs/superpowers/plans/2026-10-28-connection-history-implementation.md)
- The r17 Host Firewall comparison uses the Live and explicitly loaded Saved
  snapshots to show differences in services, ports, and one-sided zones.

## Known-malware IP feeds

- Source on main has an opt-in, off-by-default matcher: the bridge fetches
  three public lists, matches new connection destinations in memory, and the
  desktop shows hits on a read-only Threat Feeds page, advertised as
  `threatFeedsV1`. A finding can open the rule editor prefilled to deny the
  address or range, and one rate-limited notice is posted. Nothing is blocked
  automatically. [#484](https://github.com/bearyjd/snitchwatch/pull/484) ·
  [#486](https://github.com/bearyjd/snitchwatch/pull/486)
- With `threatFeedsConsentV2`, consent is tied to the displayed feed list.
  Changing the set of feeds requires renewed consent. Lists expire
  after three days. [#489](https://github.com/bearyjd/snitchwatch/pull/489)
- Not yet decided or verified: the Spamhaus terms for this use and the 6 hour
  refresh interval, and a download from the real hosts. Tower needs a new
  bridge pin to ship it.

## Profiles and diagnostics

- **Recent changes** shows a paged profile audit through `profileAuditV1`. It
  covers startup and profile transitions and keeps up to 200 records for
  90 days. Confirmed Clear and optional network-name recording report when
  saved data could not be erased. The page explains how named profiles can
  reveal location even with network names off.
  [Audit protocol #508](https://github.com/bearyjd/snitchwatch/pull/508) ·
  [Transition records #510](https://github.com/bearyjd/snitchwatch/pull/510) ·
  [Profile history #514](https://github.com/bearyjd/snitchwatch/pull/514)
- A rule-installation summary records counts when an activation settles or
  reaches 30 seconds. A switch or Clear retires an unfinished summary.
  [#515](https://github.com/bearyjd/snitchwatch/pull/515)
- The Connections inspector exposes `processDetailsV1` with opt-in,
  owner-scoped redacted command lines, working directories and parent
  processes in bounded memory. Settings & Diagnostics shows whether the
  setting is on and whether the choice was saved.
  [Private capture #512](https://github.com/bearyjd/snitchwatch/pull/512) ·
  [Process inspector #516](https://github.com/bearyjd/snitchwatch/pull/516)
- **Support bundle** on Status previews a bounded, redacted diagnostic
  snapshot and saves it locally. The bridge section uses `supportBundleV1`.
  The GUI section can also be saved on its own. Optional GUI and crash
  logs start unchecked. The bundle omits connection records, captured
  process details and daemon logs.
  [Bridge snapshot #511](https://github.com/bearyjd/snitchwatch/pull/511) ·
  [Preview and save #513](https://github.com/bearyjd/snitchwatch/pull/513)

## Work that depends on the daemon or Tower

- The system bridge supports refreshed rule snapshots and blocklist failure
  counts from a matching Tower daemon. Older daemons still provide only the
  rule-count hint. Verify both features on the target image. The OS updater
  already has a reserved rule. Confirm chronyd traffic and capture fwupd
  prompts before changing the recommendations.
  [#178](https://github.com/bearyjd/snitchwatch/issues/178)
- A matching daemon identifies its process across connections. Legacy peers
  keep the three-second fallback grace period. The upstream request and
  patch remain separate from the Tower implementation.
  [#356](https://github.com/bearyjd/snitchwatch/issues/356) · [Upstream request](https://github.com/evilsocket/opensnitch/issues/1713) · [Upstream patch](https://github.com/evilsocket/opensnitch/pull/1714)
