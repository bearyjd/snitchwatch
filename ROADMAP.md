# Snitchwatch roadmap

Status as of 2026-12-07, based on main at [`b69e0429`](https://github.com/bearyjd/snitchwatch/commit/b69e0429).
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
  the bridge. The Tower pin PR records the move to `b69e0429`. The GUI
  Flatpak has its own build and release process. [Tower source pin](https://github.com/bearyjd/bazzite-tower/pull/318)
- The root-only daemon socket is deployed and verified. Loopback TCP remains
  available for local development behind `SNITCHWATCH_DEV_TCP=1`. [#35](https://github.com/bearyjd/snitchwatch/issues/35)

## Connection history

- Main has opt-in SQLite capture, retention, gap accounting, a paged reader
  and an internal control gate. Recording is off by default. Schema v5
  distinguishes eviction marker kinds. The bridge migrates older supported
  stores when opening them for recording. Older bridge versions refuse v5.
- The authenticated WebSocket supports `historyControlV1` with
  `historyPreview`, `historyClear` and `historyDelete`. Preview tokens
  belong to one connection. Replies distinguish a confirmed change from
  partial cleanup and an unknown outcome. [#462](https://github.com/bearyjd/snitchwatch/pull/462)
- Complete PR 11 with the remaining status, paged query, enable and disable,
  and retention messages under `historyV1`. The GUI work that follows covers
  opt-in and health, the history browser and the explanation panel. Gap loss
  totals are estimates. [Connection-history implementation plan](docs/superpowers/plans/2026-10-28-connection-history-implementation.md)

## Work that depends on the daemon or Tower

- Rule-file reload notifications and over-budget list acknowledgements need
  daemon support. Additional recommended rules need Tower captures, including
  UIDs where a rule would match on user identity. The system image already
  has its own allow rule for OS updates. [#178](https://github.com/bearyjd/snitchwatch/issues/178)
- A stable per-process daemon identity is needed to distinguish an ordinary
  reconnect from a daemon replacement. The bridge currently uses a three-second
  grace period for fallback alerts. The upstream request and patch are open.
  [#356](https://github.com/bearyjd/snitchwatch/issues/356) · [Upstream request](https://github.com/evilsocket/opensnitch/issues/1713) · [Upstream patch](https://github.com/evilsocket/opensnitch/pull/1714)
