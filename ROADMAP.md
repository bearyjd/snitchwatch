# Snitchwatch roadmap

See the [changelog](CHANGELOG.md) for changes and
[GitHub Releases](https://github.com/bearyjd/snitchwatch/releases) for bundles.
Source builds and a host image can expose different capabilities even when both
run the same desktop release.

## Publication and deployment

- **Published GUI.** [r16.2](https://github.com/bearyjd/snitchwatch/releases/tag/r16.2)
  is the latest regular GUI release. It raises the existing window on a second
  launch and follows the connected daemon's policy for source-network rules.
- **Candidate GUI.** [r17-candidate](https://github.com/bearyjd/snitchwatch/releases/tag/r17-candidate)
  is available for evaluation with runtime acceptance pending. It includes
  the Host Firewall page and adds opt-in history and Threat Feeds when the
  bridge advertises support. Built-in IP research providers in this candidate
  are preview-only.
- **Current source.** Main has additional work beyond the r17 candidate,
  including verified browser handoff for selected IP research providers,
  profile audit, a process details inspector and support bundle preview.
- **Tower image.** Tower reviews and pins its bridge and OpenSnitch daemon
  separately from the GUI. Consult the
  [current source manifest](https://github.com/bearyjd/bazzite-tower/blob/main/build_files/firewall/snitchwatch-system-pins.json)
  and [deployment runbook](https://github.com/bearyjd/bazzite-tower/blob/main/docs/RUNBOOK.md#opensnitch--snitchwatch-deployment-status).
  A source pin alone gives no assurance about the image currently booted.
- **Daemon socket.** The verified Tower system deployment uses a root-only
  socket. Local development can opt in to loopback TCP with
  `SNITCHWATCH_DEV_TCP=1`. [#35](https://github.com/bearyjd/snitchwatch/issues/35)

## Connections and Host Firewall in source

- In grouped results, collapsing a group keeps it closed while the filter
  stays the same. Changing the filter can expand matching groups. A matching
  pending decision can expand its host under open parent groups.
  [#503](https://github.com/bearyjd/snitchwatch/pull/503)
- **Research…** previews a lookup for a concrete public IPv4 connection.
  All providers start off. Hurricane Electric, rdap.org, and custom providers
  require an explicit **Open in browser** click in the preview. AbuseIPDB
  remains preview-only pending manual verification. [IP research](README.md#privacy)

- Host Firewall reads firewalld zones and bindings, compares Live and
  explicitly loaded Saved snapshots, and previews supported service and
  port edits. Authorization follows the host's firewalld policy.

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
  [#481](https://github.com/bearyjd/snitchwatch/pull/481)). Current desktop
  source exposes both controls, with explicit confirmation of the UTC range
  or shorter retention. Range deletion refuses to remove every stored event,
  which requires Clear. Reducing the storage budget stays refused.
  [#519](https://github.com/bearyjd/snitchwatch/pull/519)
- The History page uses `historyFilterV1` for server-side filtering and time
  ranges. It shows parsed search chips, a range picker and the time span
  actually scanned, even when a page finds no matches. Older bridges keep
  the existing page filters and paging controls.
  [Protocol #499](https://github.com/bearyjd/snitchwatch/pull/499) ·
  [Controller #501](https://github.com/bearyjd/snitchwatch/pull/501) ·
  [History search bar #502](https://github.com/bearyjd/snitchwatch/pull/502)
- [Saved History searches](README.md#saved-history-searches) are available in
  desktop source. Save query criteria and a time range locally, then reopen
  against the current history on a compatible bridge.
- The desktop uses `historyV1` for status, consent, paging, and selected-event rule
  evidence. The desktop shows redacted recorded and current rule snapshots,
  supports page filters and bounded older-page search, and labels gap loss
  totals as estimates. Plain-language gap-cause labels, a Clear action with a
  preview, and a raise-only retention picker are also in the source.
  Shortening has a separate preview. Check the installed bridge's capability
  flags for server-side filtering and scoped deletion.
  [Connection-history implementation plan](docs/superpowers/plans/2026-10-28-connection-history-implementation.md)
- [What’s Changed](README.md#whats-changed) is available in desktop source.
  Compare opt-in history across adjacent periods, inspect example connections
  and open an editable rule draft. Missing history limits the comparison.
  Activity Digest on the same page summarizes the selected period's recorded
  verdict counts, coverage and gaps. It cites differences between recorded
  versions of named rules when the daemon reported them in that window.
  The published r16.2 and r17 candidate bundles predate this page.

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
  refresh interval, and a download from the real hosts. Check the installed
  bridge's capability before enabling the feature.

## Rule review

- The [Rule Health Inspector](README.md#rule-health-inspector) in main groups
  opposing actions, duplicates, broad allows, shadowed rules and unused rules.
  Open a finding to inspect the rules involved. This desktop feature does
  not require recording connection history.
- The inspector can check exact executable paths in the system bridge's
  `/usr/bin`. Import preview identifies current rules absent from the
  selected file. Both checks are read-only and the import keeps live-only rules.
- Record an executable baseline in the inspector and compare file identity and
  metadata during the same bridge connection. Other paths remain unknown.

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
  counts from a matching Tower daemon. The bridge surfaces failures
  and clears stale warnings when the daemon reports recovery. Older daemons
  provide the rule-count hint. Verify the paired features on the target image.
  Tower already reserves a rule for OS updates, and Snitchwatch ships a
  chronyd recommendation. Confirm its real prompt coverage and collect fwupd
  evidence before expanding the recommendations.
  [Bridge evidence #520](https://github.com/bearyjd/snitchwatch/pull/520) ·
  [Blocklist Status #522](https://github.com/bearyjd/snitchwatch/pull/522)
  [#178](https://github.com/bearyjd/snitchwatch/issues/178)
- A matching daemon identifies its process across connections. Legacy peers
  keep the three-second fallback grace period. The upstream request and
  patch remain separate from the Tower implementation.
  [#356](https://github.com/bearyjd/snitchwatch/issues/356) · [Upstream request](https://github.com/evilsocket/opensnitch/issues/1713) · [Upstream patch](https://github.com/evilsocket/opensnitch/pull/1714)

## Release work

- Complete r17 runtime acceptance and document a repeatable setup and rollback
  for the supported Tower profile. Test the GUI and host bridge as a pair.
- Improve onboarding when the bridge is missing or exposes an older
  capability set. Use early-adopter reports to decide which other Linux hosts
  are practical to document.
- Assess Flathub eligibility with a reproducible candidate and a clear
  explanation of the host dependency.
  [Launch and distribution notes](docs/launch.md)

## Prompt presentation

- [Gaming Mode](README.md#gaming-mode) is available in desktop source.
  The tray can start a timed presentation break or open a waiting prompt.
  Firewall policy and deadlines stay in effect.

## Proposed r18 ideas

These are proposals with no release dates. Upvote ideas you would use and
describe your workflow in [Discussions → Ideas](https://github.com/bearyjd/snitchwatch/discussions/categories/ideas).

- **Saved connection observations.** Reopen a chosen set of records later.
- **Recurring enforcement.** The desktop [Schedules sheet](README.md#schedules)
  shows current profile evidence, estimated rule expiry and a weekly
  transition preview. Enforcing calendar schedules still needs a bridge
  design that preserves manual and network precedence.
- **Per-app traffic research.** The daemon feed supplies connection counts.
  An optional [loopback experiment](docs/traffic-accounting.md) checks
  systemd user-unit sent and received byte accounting and counter resets on
  hosts that support it. Upstream systemd documents accounting for system
  services only. Host validation and application attribution remain open.
