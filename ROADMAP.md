# Snitchwatch roadmap

The 2026-12-20 snapshot of merged work covers main through [`fa601b67`](https://github.com/bearyjd/snitchwatch/commit/fa601b67).
The Connections section also tracks proposals outside that snapshot.
See the [changelog](CHANGELOG.md) for published release history.

## Publication and deployment

- The latest [published GUI](https://github.com/bearyjd/snitchwatch/releases/tag/r16.2)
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

## Proposed Connections changes

- In grouped results, collapsing a group would keep it closed while the
  filter stays the same. Changing the filter could expand matching groups.
  A matching pending decision could expand its host under open parent groups.
  [#503](https://github.com/bearyjd/snitchwatch/pull/503)
- **Research…** would preview a lookup for a concrete public IPv4 connection.
  All providers start off. Enabled built-ins remain preview-only pending
  browser route verification. An enabled custom provider requires an
  explicit **Open in browser** click in the preview. [IP research](README.md#privacy)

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
- The bridge advertises `historyFilterV1` for server-side filtering and time
  ranges. The desktop parser and paging controller are merged. Connecting
  the History page to this search remains open.
  [#499](https://github.com/bearyjd/snitchwatch/pull/499) · [#500](https://github.com/bearyjd/snitchwatch/pull/500) · [#501](https://github.com/bearyjd/snitchwatch/pull/501)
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

## Profile audit and process details

- Caller identification, bounded audit storage and the writer are merged.
  The profile audit interface remains open.
  [#491](https://github.com/bearyjd/snitchwatch/pull/491) · [#494](https://github.com/bearyjd/snitchwatch/pull/494) · [#496](https://github.com/bearyjd/snitchwatch/pull/496)
- Text redaction routines are merged. Process details still need integration
  and a desktop interface. [#493](https://github.com/bearyjd/snitchwatch/pull/493)

## Work that depends on the daemon or Tower

- Rule-file reload notifications and over-budget list acknowledgements need
  daemon support. Additional recommended rules need Tower captures, including
  UIDs where a rule would match on user identity. The system image already
  has its own allow rule for OS updates. [#178](https://github.com/bearyjd/snitchwatch/issues/178)
- A stable per-process daemon identity is needed to distinguish an ordinary
  reconnect from a daemon replacement. The bridge currently uses a three-second
  grace period for fallback alerts. The upstream request and patch are open.
  [#356](https://github.com/bearyjd/snitchwatch/issues/356) · [Upstream request](https://github.com/evilsocket/opensnitch/issues/1713) · [Upstream patch](https://github.com/evilsocket/opensnitch/pull/1714)
