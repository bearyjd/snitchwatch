# Snitchwatch

See which Linux apps connect to the network and decide which connections to
allow. Snitchwatch is an open-source desktop firewall interface for OpenSnitch,
built with KDE Kirigami.

[Project site](https://bearyjd.github.io/snitchwatch/) ·
[Get the desktop app](https://github.com/bearyjd/snitchwatch/releases) ·
[Ask a question or share feedback](https://github.com/bearyjd/snitchwatch/discussions)

![Snitchwatch Connections view, showing outbound app and destination activity](site/media/connections.png)

- Inspect live outbound connections by app and destination.
- Answer prompts and manage the rules that OpenSnitch enforces.
- Keep the desktop app sandboxed. The Flatpak has no network permission and
  talks to the host bridge over a local Unix socket.

## Try Snitchwatch

Snitchwatch is pre-alpha. The desktop app needs a compatible OpenSnitch daemon
and Snitchwatch system bridge on the host. The system image ships with a default
action of **allow**. For setup, start with [Install on Bazzite](#install-on-bazzite-m5--phase-2-packaging)
or the [system bridge integration guide](docs/packaging/system-bridge-integration.md).
The Bazzite scanner is a separate workspace component.

| Track | What you can try |
| --- | --- |
| [Published r16.2 GUI](https://github.com/bearyjd/snitchwatch/releases/tag/r16.2) | Live outbound activity, prompts and rules. The release page supplies the bundle and installation instructions. |
| [r17 GUI candidate](https://github.com/bearyjd/snitchwatch/releases/tag/r17-candidate) | Pre-release with Host Firewall, connection history and Threat Feeds where supported by the host. Runtime acceptance is pending. |
| [Current source](https://github.com/bearyjd/snitchwatch/tree/main) | Additional work beyond the candidate, including browser handoff for verified IP research providers and new diagnostics. Check the [roadmap](ROADMAP.md) for capability and deployment details. |

Bazzite Tower builds its system bridge and daemon independently of the GUI
release. Use its [installation and readiness guide](https://github.com/bearyjd/bazzite-tower#opensnitch-application-firewall)
and check the capabilities reported by the installed bridge. See the
[changelog](CHANGELOG.md) for changes and the [candidate guide](docs/packaging/r13-candidate-gui-ci.md)
for verification, installation and rollback.

The [original design](docs/superpowers/specs/2026-04-10-snitchwatch-design.md)
and [phase plan](IMPLEMENTATION_PROMPT.md) record how the project began.

## Building

Requires: a Rust toolchain (no minimum version is declared in `Cargo.toml`; CI uses
the stable toolchain and release builds pin rustc 1.100.0 in
`packaging/release/pins.env`) and a protobuf compiler (`protoc`).

```bash
git submodule update --init --recursive
just build
```

## Testing

```bash
just test                    # full workspace: unit + integration tests
just test-bridge             # just the bridge crate unit tests
just check                   # cargo check + clippy -D warnings
```

The headline integration test is `ask_rule_round_trip_full` in
`tests/bridge_protocol_test.rs`: it spins up an in-process mock
opensnitchd, boots the bridge, drives a full AskRule → pending row →
setVerdict → NotificationReply round trip through the WebSocket.

## Architecture

The bridge is a Rust workspace member that exposes:

- **gRPC `protocol.UI` server** listens for opensnitchd. The shipped system
  bridge uses a root-only Unix socket. Loopback TCP is a development option.
  The bridge implements `Ping`, `AskRule`, `Subscribe`, `PostAlert` and the
  bidirectional `Notifications` stream. For an `AskRule`, the bridge broadcasts
  a pending connection, waits for the verdict and returns a `Rule` reply.
- **WebSocket server** serves `/stream` over a Unix domain socket. The system
  Flatpak reaches `/run/snitchwatch/bridge.sock` through a read-only mount.
  User-mode development instead uses `$XDG_RUNTIME_DIR/snitchwatch/bridge.sock`.
  The GUI sends the handshake token as its first WebSocket text frame. In
  system mode the token is at `/run/snitchwatch-auth/token`. In user mode it
  is the `token` file beside the socket.

opensnitchd's `Server.Address` config tells it where to dial the gRPC
server. The bridge publishes the socket, token path, and gRPC address on
stdout at startup as `GRPC_LISTEN_ADDR=...`, `WS_SOCKET_PATH=...`, and
`WS_TOKEN_PATH=...`.

## Running the bridge against real opensnitchd

Start opensnitchd in a rootful podman container (it needs `NET_ADMIN`
plus host network and PID namespaces to see syscalls), then run the
bridge:

```bash
podman run -d --rm \
    --name opensnitchd-dev \
    --privileged --network=host --pid=host \
    --cap-add=NET_ADMIN,SYS_ADMIN,BPF \
    docker.io/evilsocket/opensnitch:latest

just run-bridge
```

The bridge prints `GRPC_LISTEN_ADDR=127.0.0.1:NNNNN`,
`WS_SOCKET_PATH=/run/user/<uid>/snitchwatch/bridge.sock`, and
`WS_TOKEN_PATH=/run/user/<uid>/snitchwatch/token` to stdout on startup. Set
opensnitchd's `default-config.json` `Server.Address` field to the bridge's
`GRPC_LISTEN_ADDR` (e.g. `127.0.0.1:50051`) so the daemon dials in. TCP gRPC
exists **for development only** and needs `SNITCHWATCH_DEV_TCP=1` (loopback
addresses only): it is **not deny-safe** (any local process that binds the port
first answers for the daemon, whatever its `DefaultAction`, #35). Without the
flag the bridge listens on a per-user Unix socket
(`$XDG_RUNTIME_DIR/snitchwatch-grpc/opensnitchd.sock`) that nothing packaged
dials. **The system bridge is the only shipped flavour**: the image uses its
root-only Unix socket
([`docs/packaging/system-bridge-integration.md`](docs/packaging/system-bridge-integration.md)).

You can poke the WebSocket with `websocat`'s Unix-socket mode, presenting
the token as the first line so the bridge accepts the connection:

```bash
TOKEN=$(cat "$XDG_RUNTIME_DIR/snitchwatch/token")
{ printf '%s\n' "$TOKEN"; cat; } | websocat --unix-listen -t \
    ws-c:unix:"$XDG_RUNTIME_DIR/snitchwatch/bridge.sock":/stream
```

(the exact `websocat` invocation for dialing a Unix socket as a WS client is
`websocat ws-c:unix:<path>:/stream` — check `websocat --help` for your
installed version's exact Unix-socket flag spelling.)

Environment variables:

- `SNITCHWATCH_DEV_TCP` — `1` allows loopback TCP gRPC (dev only; used by the test suites
  and the spike's TCP mode)
- `SNITCHWATCH_GRPC_BIND` — gRPC TCP bind address, only with `SNITCHWATCH_DEV_TCP=1`
  (default `127.0.0.1:0`, a random port; loopback only; an error without the flag)
- `SNITCHWATCH_WS_SOCKET` — WS Unix domain socket path (default
  `$XDG_RUNTIME_DIR/snitchwatch/bridge.sock`)
- `RUST_LOG` — tracing filter, e.g. `info`, `snitchwatch_bridge=debug`

## Shell features

The settings and diagnostics below apply to the Kirigami shell (see "Try the
Kirigami shell" below). The earlier Tauri shell was retired in #379.

### Host Firewall

On current source builds, open **Host Firewall** from the navigation drawer to
inspect firewalld zones, their interface and source assignments, and configured
services, ports, rules and policies. **Live** is the configuration firewalld
currently uses. Select **Load Saved** to read the on-disk configuration. You can
preview and confirm adding or removing a service or port in the selected zone
and scope. Firewalld can prompt for administrator authorization when loading
Saved settings or applying changes. Saved edits take effect when firewalld
loads that configuration. After loading Saved, the comparison highlights
services, ports, and zones present in only one scope.

### Connection history

The bridge keeps local SQLite history when recording has been enabled. Recording
is off by default. On a desktop build with a compatible bridge, open
**Connection History** to review the storage disclosure and opt in. Filter the
displayed page by application, destination, time, or outcome. **Find older
match** checks up to eight preceding pages at a time. Coverage markings and
estimated gaps describe what the bridge could observe. Select a record to
compare its stored rule snapshot with the current daemon rule. Stopping
recording keeps the database and hides past pages until recording resumes.
Delete uses a separate preview and confirmation.

On current source builds, a bridge with `historyScopedDeleteV1` also offers
**Delete a time range…** and **Preview shorter retention…**. Enter the range
in UTC. Its start is included and its end is excluded. Deletion includes
events hidden by filters. Review the count and confirm the specific removal. For shorter retention, the preview
shows how many events would be removed and the new retention setting.
Use Clear to remove all stored events. A removal can stop partway or fail
to restart recording. Check the result and current status before retrying.
These controls leave the storage budget unchanged.

### What’s Changed

In a desktop build from main, open **What’s Changed** after opting in to
**Connection History**. Choose 24 hours, 7 days or 30 days and select
**Compare periods**. The page compares
that period with the same length of time immediately before it. For example,
a seven-day comparison needs fourteen days of history for full coverage.

**Activity Digest** summarizes only the selected recent period. It counts
stored rows by verdict. One row may represent several connections. It shows
time marked recorded, reported gaps, and time without coverage evidence.
Read the stated limits before relying on the totals.

**Recorded rule evidence** lists rules for which the daemon reported
different recorded versions during the selected period. The times are
observations from matching connection records. History does not date edits
or capture every policy change, withheld conditions, or blocklist contents.
If no records contain rule-version evidence, the page says so.

Look for executable paths, destinations and ports that appear only in the
recent records, or apps with at least three denied connections. Denials include default
denials and blocklist matches. One stored record can represent several
connections. Use **Show sample connections** to see up to three examples
per finding. For a usable app and destination, **Draft a rule…** opens the
rule editor. Check the proposed conditions and action before saving. The
draft may cover more than one protocol.

Marking a finding reviewed changes only this comparison. Refreshing, changing
the period or leaving the page clears those marks.

A difference describes the records available to Snitchwatch. It cannot tell
you when an app was installed, whether it was updated or why its behavior
changed. Read the coverage warnings before drawing conclusions. The comparison
runs locally, writes no additional history and needs no external lookup.

### Saved History searches

On a desktop build from main, open **Connection History → Saved searches**.
Name the current search and choose **Save current search**. Snitchwatch keeps
up to 32 names, search expressions, and range choices in the desktop app's
owner-only configuration file. Search terms can include app paths and
destinations. Saving a search copies no connection rows and makes no change
to recording, retention, or firewall rules.

Opening a saved search queries the current history. Relative ranges are
measured from the time you reopen them. A custom range keeps its original
timestamps, including its exclusive end. A bridge with `historyFilterV1` is
required to save or open a search. You can remove saved searches even when
that capability is unavailable. Removing a search leaves history untouched.

### Rule Health Inspector

In a desktop build from main, open **Rules → Analyze rules**. Filter the
findings and open a named rule to inspect its conditions. Analysis uses
the current rule list and existing hit counts. The inspector never changes rules.

For example, an earlier deny rule may cover every connection matched by
a later allow rule. The inspector shows the opposing actions and names
both rules. A third rule might still decide a particular connection.
Use **Simulate** to check an example before editing your policy.

The inspector also groups duplicate rules, broad allows that take precedence
over narrower rules, and other shadowed rules. Possible matches rely on
regular expressions that the daemon may interpret differently. Analysis
covers at most 2,000 enabled rules and only conditions it can compare.

An **Unused** finding requires zero counted hits and at least 14 days
of eligible, persistent counting. A recent gap or an unknown creation time
can prevent this finding. A rarely needed rule may still be important.
Run the analysis again after the rule list changes.

**Check host executable paths** checks a bounded set of case-sensitive rules
for exact paths directly in the system bridge’s `/usr/bin`. A missing path
describes that host view. Symlinks, other paths, inaccessible files, and
container or sandbox views may be unknown. The result does not establish that
an app was uninstalled.

Use **Record executable baseline** and **Compare with baseline** to review
changes in file identity or metadata for those paths. The bridge compares
regular, trusted executables from its current rules. It reports how much of
the baseline it could compare. It never reads the executable contents or
determines whether an app was updated. A successful recording replaces the baseline.
The baseline is held in memory for this bridge connection and lost on
disconnect.

**Rules → Import** compares a saved rules file with current rules before
applying any changes. It lists current rules absent from the file separately.
Applying the import leaves those rules in place.

### Gaming Mode

In a desktop build from main, use the tray menu’s **Gaming Mode…** to
start a quiet session for 15, 30, or 60 minutes. The menu and dialog show
the remaining time. Use **End Gaming Mode now** to return early. **Review
a waiting prompt** in the tray opens one available prompt without ending
the session.

Gaming Mode hides automatic prompt windows and holds back new
pending-decision notifications. Notifications already delivered can
remain visible, and other daemon notices still appear. Firewall filtering,
Silent Mode choices, and decision deadlines stay in effect. If a prompt
goes unanswered, the daemon’s configured default action applies as usual.

Time spent suspended counts toward the duration. Disconnecting or
reconnecting the bridge leaves the timer running. Quitting and restarting
the desktop app ends the session. For decisions that were recorded, use
Connections or opt-in Connection History. Gaming Mode cannot tally every
unanswered decision because the daemon may omit some default decisions.

### Schedules

Open **Profiles → Schedules…** to see the active profile reported by the
bridge and upcoming estimates for enabled timed rules. The live profile
list gives no activation reason or next switch time. Rule timestamps come
from the reported creation time and duration. The daemon can start a timer
at a different time after a reload, and one-use or until-restart rules have
no scheduled expiry.

The weekly planner previews the next start and end for one window in
**System local time** or **UTC**. A window may end the following day.
Ambiguous or nonexistent local times are skipped, and the preview displays
the UTC offset of local transitions. The preview is temporary and creates
no firewall schedule. A manual profile choice holds on its observed network.
A different settled network clears the override and can trigger a matching
profile. The planner does not alter either behavior.

### Traffic totals

Traffic shows the latest daemon report’s connection and rule totals. The
current daemon feed has no per-app sent or received byte measurements. An
optional [host accounting experiment](docs/traffic-accounting.md) uses two
known loopback transfers to test a possible source on a compatible Linux
desktop.

### Autostart

Snitchwatch can launch at login automatically. Toggle from
**Settings → Start with system**, which writes
`~/.config/autostart/snitchwatch.desktop`. Disabling removes the file.

Only one Snitchwatch window runs per session: launching it again while it is
already running (for example, from the menu after autostart, with the
window closed to the tray) brings the running window to the front instead
of starting a second copy. If the running copy does not answer within a few
seconds, the new launch starts normally rather than doing nothing.

### Grouped Connections in source builds

Collapse a group while filtering to keep it closed as connections update.
Changing the filter can expand matching groups again. A matching pending
decision can also expand its host while the parent groups are open.
[#503](https://github.com/bearyjd/snitchwatch/pull/503)

### Crash log

Panics are written to `$XDG_STATE_HOME/snitchwatch/crash.log` (default
`~/.local/state/snitchwatch/crash.log`). View the last 200 lines from the
**Diagnostics** tab.

### Privacy

**Threat Feeds** in source builds is off by default. With a compatible
bridge, enabling it downloads public IP lists and checks destinations locally.
Review a finding with **Deny this address…** and save the rule to block it. If the set of
feeds changes, review it and enable it again to resume downloads. Lists expire
after three days.
[#484](https://github.com/bearyjd/snitchwatch/pull/484) · [#486](https://github.com/bearyjd/snitchwatch/pull/486) · [#489](https://github.com/bearyjd/snitchwatch/pull/489)

**Research…** on a concrete connection opens a local provider chooser, then a
preview of the IP, provider, initial recipient host, and exact URL. Hurricane
Electric, AbuseIPDB, and rdap.org (an intermediary) are **off by default**.
Once enabled, Hurricane Electric, rdap.org, and custom providers offer
**Open in browser** in the preview. The rdap.org service receives the IP and
redirects your browser to the responsible registry, which also receives it.
AbuseIPDB remains preview-only pending manual verification.
Manage them separately under **Settings & Diagnostics → IP research providers**,
including a minimal custom-provider add/remove form. Enabling a provider sends nothing. This
feature sends nothing without an explicit **Open in browser** click after the
preview; opening a menu, selecting a provider, and cancelling send nothing.
Only the selected IP goes in the URL, not the hostname, app, or connection
history. Your browser may identify you, and the website may contact other
services. Copy IP, hostname, and preview URL use the local clipboard.

Research accepts only canonical public unicast IPs. Private and special-use
addresses are refused; hostnames are copy-only and group headers require a
concrete connection. IPv6 browser routes are unverified and unavailable in
this MVP. Browser handoff adds no GUI HTTP client, API keys, or Flatpak
permissions (`--share=network` is not added). A failed handoff retains the
preview for copying or an explicit retry; it never retries automatically.
The browser research settings are independent of the existing pending-dialog
RDAP option below.

The pending-decision dialog's insight panel can show reverse-DNS and RDAP
(online registration) info for a connection's remote IP. Reverse DNS always
uses the system resolver. RDAP queries a third-party service (`rdap.org`)
with the remote IP, so it is **opt-in and off by default** — enable it from
**Settings → Diagnostics → Online research (RDAP) in decision dialog**. A
Flatpak-sandboxed install has no network access for the GUI at all (see
"Install on Bazzite" below), so that in-process RDAP lookup requires a
non-sandboxed install or an explicit network permission grant.

## Try the Kirigami shell

`snitchwatch-kirigami` (Qt6/QML + Kirigami, via `cxx-qt`) is the shell that
actually ships — the Flatpak manifest builds it. It's the only GUI shell
(the Tauri shell was retired in #379), a native match for Bazzite's default
KDE Plasma desktop, with
autostart/crash-log/RDAP/coexistence-check surfaces (**Settings &
Diagnostics** page) and pending-decision safety behavior
(verified to raise/focus over a fullscreen window on a real Plasma
session).

Requires system Qt6 + KDE Frameworks 6 (Kirigami) dev packages — this is
why `kirigami-spike`/`snitchwatch-kirigami` are excluded from the workspace
`default-members` (a plain `cargo build`/`just build` won't touch them).

```bash
just kirigami-dev
```

The shell is single-instance per session: it owns the D-Bus name
`org.snitchwatch.Snitchwatch` and
serves `org.freedesktop.Application` at `/org/snitchwatch/Snitchwatch`; a
second launch calls `Activate` on it, which only raises the window, and
exits. It fails open: no session bus, a bus error or an owner that does not
answer (2 s, one retry) means the new process runs as an ordinary instance.
`SNITCHWATCH_DEMO=1` and `SNITCHWATCH_ALLOW_MULTIPLE=1` skip the check, e.g.
to run two builds side by side (`crates/snitchwatch-kirigami/src/single_instance.rs`).

To review the look without a bridge or daemon, `SNITCHWATCH_DEMO=1` fills the
Connections list with fake rows (the bridge is never started), and
`just kirigami-screenshots [dir]` renders it offscreen and writes PNGs of the
main pages to `dir` (default `target/screenshots`). Screenshots are captured
with the Basic Qt Quick style; the Flatpak uses the platform style, so
colours and metrics differ slightly. App icons in the connection list come
from the host's `.desktop` files; the Flatpak gets read-only grants for the
Flatpak exports and the user's data dirs only, so apps installed from system
packages show a generic icon there.

Everything else — autostart, crash log, privacy/RDAP opt-in, `opensnitch-ui`
coexistence — is documented under "Shell features" above and is reached from the
**Settings & Diagnostics** page.

## M4 — Subscribe to a blocklist

Snitchwatch ships its own blocklist subscription manager (issue #45). With
the **system** Snitchwatch service (`snitchwatch-system-bridge.service`), each
subscribed list becomes one opensnitchd deny rule per kind,
`z00-blocklist:<id>:domains` (`lists.domains`) and, for lists with IPv4
entries, `z00-blocklist:<id>:ips` (`lists.ips`), reading files the bridge
writes under `<state>/blocklists/<id>/` (directories 0700, files 0600; the
path contract is in `crates/snitchwatch-bridge/src/blocklists/list_dir.rs`).
**The blocklist wins:** a matching deny beats every allow that isn't a
`precedence` rule. Hosts match by exact name, not subdomains. IPs on local,
private, CGNAT, benchmarking, multicast or reserved networks are never blocked, and lists
past 2,000,000 hosts in total (in subscription order) get no rule.

- Blocklist URLs may point at your own network: an address in a private
  range (10/8, 172.16/12, 192.168/16, or IPv6 fc00::/7) is allowed, so a list
  on a Pi-hole or a NAS works. That is deliberate (a decision of the project
  owner). The bridge will fetch whatever URL you subscribe to, so only
  subscribe to a URL you trust. Loopback, link-local, carrier-grade NAT and
  other reserved addresses are always refused.
- A per-user bridge saves subscriptions but installs **no** blocklist rule:
  root opensnitchd would read list files any of your apps could replace. The
  Blocklists page's per-user banner says so once it has a list.

- A list reads "Rule installed" only once opensnitchd answered `OK` to its
  rule(s) or already holds them unchanged; anything else (no daemon, a
  refusal, no state directory, a per-user bridge) reads "Not enforced" or
  "Not confirmed yet" with the reason, and the page warns while any list
  does. Unanswered lists are retried on every refresh tick and daemon
  reconnect. A list the daemon *refuses* is left alone for 15 minutes after
  the first refusal, 1 hour after the second and 4 hours after every one
  after that (a refresh tick a minute early still counts; a reconnect or a
  new rules snapshot tries it again at once), and its reason says when it
  will be tried again. The schedule is kept in memory only, so a restart
  tries every refused list at its first pass.
  "Rule installed" still isn't proof the daemon loaded the hosts: check
  `sudo grep "domains loaded" /var/log/opensnitchd.log` (the shipped config
  logs there, not to the journal).
- These rules are read-only on the Rules page ("Managed on the Blocklists
  page"); no GUI can add, change or delete a rule named `z00-blocklist:…`.
- Unsubscribing deletes the list's rules at once but keeps its files for at
  least five minutes (until the first clean-up after that, and for no more
  than 32 lists at a time): opensnitchd reloads a path at most every 30
  seconds and treats a missing file as an empty list, so subscribing again
  right away finds the files in place. If the rule delete is refused, or the
  firewall service doesn't answer (it is asked once, not twice), the files go
  at once.
- If a system-wide service can't manage blocklist rules (no state directory,
  or saved subscriptions it can't read) but the firewall still holds
  `z00-blocklist:…` rules Snitchwatch made, the Blocklists page counts them
  and offers, after asking, to remove them. When the cause is saved
  subscriptions it can't read, it says the rules are probably lists you
  still subscribe to, that Snitchwatch checks its saved blocklists only when
  it starts, and that removing them turns that blocking off (back on only if
  they can be read after a restart; off for good if they are damaged). A
  removal the firewall service refuses or stops answering is shown under the
  button, with how many rules went first. Rules it didn't make are never
  touched. This removal action requires the system bridge. A user-mode bridge
  cannot check or remove rules left by a system service.

- Subscriptions persist in `blocklists.sqlite3` (mode 0600) under the state
  directory: `$STATE_DIRECTORY` (set by both systemd units), else
  `SNITCHWATCH_STATE_DIR`. With neither, they are kept in memory only and the
  page says so. So they are if the directory isn't the bridge user's own,
  if a database or SQLite's `-journal`/`-wal`/`-shm` file beside it is a
  FIFO, a symlink, a hard link or someone else's file, or if the database
  holds anything the store doesn't create itself (a view, a trigger, a
  virtual table, an extra index or table, or a table defined differently).
  A per-user directory that is yours but writable by group or others
  (a umask of 002 makes it 0775) has that write access removed at startup,
  with a warning in the log, and the bridge carries on. Only that directory
  is checked, not the ones above it: whoever can write to its parent can
  swap it, so point `SNITCHWATCH_STATE_DIR` only at a directory whose parents
  only you and root can write to (anything under your home directory, as
  usual). Profiles and the active-profile choice persist the same way,
  in `profiles.sqlite3` (issue #46). The system bridge applies the active
  profile's rules to the firewall (`850-profile:` rules, which the Rules
  page lists read-only); a per-user bridge applies none, and one that can't
  read its saved profiles changes no profile rule (earlier ones are left in
  place); the Profiles page says which. A profile rule never decides before other rules: blocking
  rules and blocklists win over a profile's allow. A manual choice is saved
  with the network it was made on and holds while the bridge sees that
  network, also after a restart; losing the network doesn't clear it (issue
  #82). Auto-switch acts on a network only once it has stayed the same for
  a few seconds.
- The Rules page shows how often each rule decided a connection (issue
  P2.6, Part 1). opensnitchd reports no per-rule counts, so the bridge
  tallies the events in the daemon's pings: the numbers are approximate and
  can be low (a ping carries at most `Stats.MaxEvents` events, nothing is
  reported while no bridge is connected, and a `nolog` rule is never
  counted). The page says since when it has counted and when hits may be
  missing. The counts are saved every 5 minutes and at shutdown in
  `rule_hits.json` (mode 0600) in the same state directory, and only rules
  that still exist in the daemon's first rule list after a restart keep
  theirs; without a state directory they are kept in memory and the page
  says so. A count belongs to a rule's name: editing a rule keeps it, and a
  deleted or expired rule loses it. Switching profiles deletes the old
  profile's `850-profile:` rules and installs the new one's: that is not a
  gap (nothing else's count is affected), and a rule that comes back counts
  from zero and from the time it came back.
  One limit: a rule with no counted hits that leaves the list and comes
  back from outside Snitchwatch (a rule file restored, say) with its old
  creation time leaves no gap, so after more than 14 days away it reads "Unused"
  at once. Only a rule that had counted hits records a gap when it goes.
  A rule with no counted hits gets a badge: "Unused" only when the counts
  are saved and 14 days have passed since the latest of when counting began,
  when the rule was created and the bridge's last gap in the counting (a
  restart, say); otherwise "No hits since <time>", from that moment. The
  header says "Hits may be missing before <time>" for the last gap. A rule
  edited or re-enabled counts as new (the daemon restamps it), and a counted
  rule that leaves the daemon's rule list records a gap. "Analyze rules" marks
  rules that can never decide a connection because another one matches
  everything they do and takes precedence ("Never decides", or "May never
  decide" when the proof rests on a regular expression). It names that rule and
  says nothing about what the connections get instead, since a third rule can
  decide some of them. It checks only conditions Snitchwatch can
  compare, so no mark is not a guarantee, and it never changes a rule.
- The bridge fetches only `https://` URLs, including every redirect, and
  never a loopback, link-local, carrier-grade NAT or other reserved address
  (LAN addresses, RFC 1918 and ULA, are allowed: owner decision,
  2026-10-08). There is no `http://` or `file://`
  path, so a local plain-HTTP fixture server can't be subscribed to.
- Lists are capped at 64 MiB and 1,000,000 hosts, and at 32 subscriptions.
  The bridge also saves at most 4,000,000 hosts across all lists (twice the
  enforcement limit above, so lists past it can still be browsed), and that
  is a hard bound. Like the enforcement limit it goes to the earliest
  subscriptions: a download that would take the lists up to and including it
  past the limit is refused with the reason shown, and the list keeps its
  earlier hosts; when the lists before one already fill the limit it is not
  downloaded at all. A list refused this way waits its normal refresh
  interval (or until a list before it is removed) instead of being fetched
  every hour. When an earlier list grows, or a store from before the limit
  existed is over it, the later lists that no longer fit have their saved
  hosts cleared (after every save, and at start), with the reason shown: they
  are past the enforcement limit too, so they block nothing already and only
  browsing their hosts is lost. (During a save the total can pass the limit
  by that list's size, at most 1,000,000 hosts.)
  Hosts are sent to GUIs a page at a time, on request
  (`requestBlocklistEntries`), never as a whole list. A page goes only to the
  connection that asked for it; it echoes the request's `requestId` (1 to 64
  ASCII letters, digits or `-`; anything else is treated as absent) and
  carries the list's `lastUpdatedIso8601`, so a GUI that sees two pages of
  one list from different downloads starts over rather than mix them.

To exercise blocklists without the network, use the fixture-fetcher tests:

```bash
just test-blocklists
```

They inject a test `BlocklistFetch` (see
`crates/snitchwatch-bridge/tests/blocklists_e2e.rs`, and
`crates/snitchwatch-bridge-cli/tests/blocklist_wiring.rs` for a whole bridge
started with `run_with_options`). The same approach works for a hand-driven
bridge in an `examples/` binary. The shipped binary never takes a fetcher or
extra trust roots: there is no test hook to switch on in production.

## Install on Bazzite (M5 / Phase 2 packaging)

Snitchwatch installs on Bazzite (or any Universal Blue / immutable Fedora)
host as the **system bridge**, the only shipped flavour (#35): a
socket-activated `snitchwatch-system-bridge.service` running as the unprivileged
`snitchwatch` account. OpenSnitch dials it over
a root-only Unix socket. The GUI is a separate
[Flatpak](packaging/flatpak/org.snitchwatch.Snitchwatch.system.yml).
The image path is a signed custom Bazzite image with `opensnitchd` baked in
(recipe: [`packaging/bluebuild/recipe.yml`](packaging/bluebuild/recipe.yml),
built with the [`bluebuild`](https://blue-build.org) CLI) plus the system
overlay staged by [`packaging/system/stage.sh`](packaging/system/stage.sh). The
earlier DIY rpm-ostree layering walkthrough with a per-user bridge is retired;
[`docs/packaging/rpm-ostree-layering.md`](docs/packaging/rpm-ostree-layering.md)
is now a pointer. The Flatpak reaches the bridge over a Unix socket and holds
**no** network permission. See [`packaging/README.md`](packaging/README.md) for
the full architecture.

### Pre-built bridge for immutable images

Tagged releases (`v*`) publish the bridge as a sha256-pinned tarball —
`snitchwatch-bridge-<version>-x86_64.tar.gz` (binary and MANIFEST) — built in a
digest-pinned Fedora 45 container and rebuilt byte-identically from a second
path before publishing, for a bootc/bluebuild image to install at build time
alongside the system overlay. Contract, install snippet and smoke-test
assertions:
[`docs/packaging/bridge-release-artifact.md`](docs/packaging/bridge-release-artifact.md).
Build one locally with `just release-bridge` (podman).

### Default action: `allow` (deny is an opt-in)

Both packaged daemon configs ship `DefaultAction: allow`, as upstream OpenSnitch
does ([`packaging/system/opensnitchd-default-config.json`](packaging/system/opensnitchd-default-config.json)
for the system bridge, which the bluebuild recipe's config matches). Owner
decision 2026-10-25: the r15 images shipped `deny`, and with no decision client
answering, a deny default blocks every new outbound connection that no rule
covers, which left the system unusable. Prompts and rules still apply; `allow`
only decides connections that no rule matched while nobody answers. So the
daemon fails **open**: during a bridge outage or a failed socket, unmatched
traffic keeps flowing.

Deny enforcement is an explicit operator opt-in. Do it only with the system
bridge's root-only Unix socket (`unix:opensnitchd.sock`), and in this order:

1. Keep a way back at hand before changing anything:
   [restoring the `allow` default](docs/packaging/system-bridge-integration.md#restoring-the-allow-default)
   is a console procedure that works even if the bridge never starts again.
   Read it now; run it only to roll back.
2. Allow DNS. The packaged fetch rule (`000-snitchwatch-bridge-fetch.json`)
   covers only the bridge's TCP 443, so with no GUI attached blocklist refreshes
   also need the system resolver's upstream queries (e.g. `systemd-resolved`)
   and loopback DNS to `127.0.0.53:53` allowed by rules
   ([`packaging/README.md`](packaging/README.md)).
3. Set `DefaultAction` to `deny` in `/etc/opensnitchd/default-config.json`.
4. Run `sudo systemctl restart opensnitch.service`. A running daemon applies a
   changed `DefaultAction` only to its disconnected and error fallbacks; the
   fallback for a connected UI keeps the old value until the daemon restarts.

TCP gRPC (dev only, #35) is not deny-safe: a process that binds the port first
answers for the daemon. The bridge runs as its own service so that *closing the
GUI window* is not mistaken for *the decision channel being down*.

### Coexistence with upstream `opensnitch-ui`

Snitchwatch replaces the upstream OpenSnitch GUI. If `opensnitch-ui` is also
installed and autostarting, the two will contend for the daemon's UI gRPC
channel (and the vendored `ui.proto` may drift from a differently-versioned
upstream). Install only the daemon (`opensnitch`), not `opensnitch-ui`, and
disable any existing `~/.config/autostart/opensnitch_ui.desktop`. The
rpm-ostree walkthrough documents the detect-and-disable step, and the
Kirigami shell's **Settings & Diagnostics** page runs this same check
automatically at runtime (warns if `opensnitch-ui` is installed or its
autostart entry is present) — see `crates/snitchwatch-kirigami/src/coexistence.rs`.

## Workspace layout

```text
crates/
├── snitchwatch-proto/       # generated tonic/prost bindings for opensnitchd's ui.proto
├── snitchwatch-spike/       # M0 spike binary that probes a live daemon
├── snitchwatch-bridge/      # headless bridge library (cache, translator, ws server, grpc client)
├── snitchwatch-bridge-cli/  # thin orchestrator (lib::run + main.rs)
├── snitchwatch-kirigami/    # Qt6/QML + Kirigami desktop shell (cxx-qt) — the shell that ships
├── kirigami-spike/          # throwaway cxx-qt feasibility spike (Phase 3a), not shipped
├── scanner-core/            # Component B: userspace-tier Bazzite security scanner
├── scanner-cli/             # Component B: userspace-tier CLI orchestrator
└── scanner-privileged/      # Component B: on-demand privileged-tier scanner (polkit/pkexec)
tests/
├── bridge_protocol_test.rs  # the round-trip integration test
├── integration/             # crate that owns the integration test
└── mock_opensnitchd/        # in-process gRPC mock with scripted events
```

`kirigami-spike` and `snitchwatch-kirigami` need system Qt6 + KDE Frameworks 6
dev packages and are excluded from `default-members` — see "Try the
Kirigami shell" above and `just build`/`just check` won't touch them.
Component B (the scanner crates) is an unrelated product sharing this repo
and, at most, a design system with Component A — see `CLAUDE.md`'s
"Settled architecture decisions" for why they don't share a daemon.

## License

Snitchwatch's own code is **GPL-3.0-or-later** — see [`LICENSE`](LICENSE).
GPL-3.0 rather than GPL-2.0 because the shipped binaries combine it with
GPL-3.0 OpenSnitch protocol code (`vendor/opensnitch/proto/ui.proto`),
Apache-2.0 crates (e.g. `prost`, `ring`) and, for the Kirigami shell, Qt6
under LGPL-3.0 — none of which a GPL-2.0-only program can combine with.

Third-party code keeps its own license: `vendor/opensnitch` is GPL-3.0.
