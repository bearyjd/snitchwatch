# System bridge integration (the only shipped flavour)

This overlay is the deployment of Snitchwatch, and the only shipped, deny-safe
one (owner decision 2026-10-16, #35). The earlier per-user
`snitchwatch-bridge.service` on TCP `127.0.0.1:50051` is gone: any local process
could bind that port first. TCP gRPC survives only as a dev option behind
`SNITCHWATCH_DEV_TCP=1`; the system bridge is socket-activated only. A host that
still has the old per-user unit: see the "Host still has a per-user unit" row in
[`../RUNBOOK.md`](../RUNBOOK.md).

## Trust boundary

`opensnitchd` runs as root and connects only to
`/run/snitchwatch/opensnitchd.sock` (root:root, `0600`). systemd creates that
socket and its root-owned, non-writable parent; the unprivileged
`snitchwatch` bridge receives an already-open descriptor and cannot replace
the pathname. There is no production TCP fallback.

The GUI receives a separate socket, `/run/snitchwatch/bridge.sock`
(root:`snitchwatch-ui`, `0660`). Administrators opt a desktop account in with
`usermod -aG snitchwatch-ui <user>` and the user must start a new login
session. Membership grants authority to make firewall decisions through the
GUI; it is deliberately not a per-user isolation boundary.

The temporary token in `/run/snitchwatch-auth/token` is group-readable only
for compatibility with existing GUI clients. It is not an additional factor:
any member that can connect to the GUI socket can read it. The socket's group
mode is the authorization boundary; a future protocol revision can remove the
token handshake in system mode.

## Unattended requests

The reviewed follow-up tracks authenticated external WebSocket sessions,
registered after token validation and a successful authentication
acknowledgement. Internal broadcast subscribers do not establish GUI presence.
An Ask without an authenticated session returns gRPC `Unavailable` before
creating a pending row, so OpenSnitch applies its own configured default
action. This holds while filtering is paused too: a pause only auto-allows
while at least one GUI is authenticated. A pause always lasts 5 minutes, 30
minutes or 1 hour and then ends on its own. The bridge also clears it when
the last authenticated session ends, and it ignores a pause request whose
sender's session generation has ended: each request is stamped with the
generation its WebSocket session authenticated under, so a pause still queued
from a GUI that just left doesn't apply even if another GUI authenticates
first. The bridge logs the uid of each session that changes the pause. The
bridge does not duplicate policy or translate reject into deny.

When the last client disconnects, existing pending requests are canceled even
if a new client immediately reconnects. RPC cancellation removes its pending
row and broadcasts removal; late verdicts cannot create a rule or history
entry. An authenticated but silent GUI
still uses the daemon's existing RPC deadline.

These runtime changes are reviewed uncommitted work on base `2690109`; they
are not in the existing published release. Disposable-VM no-GUI and
last-external-client checks, a fresh headless boot, and synthetic protected-IPC
RPC cancellation passed with `DefaultAction: allow` and enforcing SELinux.
Conditional runtime and authorization checks passed on the exact new artifacts;
default KDE startup
also exited with `QWidget: Cannot create a QWidget without QApplication`
(the GUI uses `QGuiApplication`). The reviewed bundle rendered with guest-only
Wayland, software Qt Quick, Basic controls and generic platform-theme overrides;
the exact sole GUI's disconnect then completed real daemon/curl fallback within
76 ms of kill initiation and returned pending to zero within 75 ms. Those
conditional tests do not establish a default startup fix. This startup defect
and OpenSnitch 1.8.0's observed `nfq_close` shutdown crash remain unresolved
rollout gates.

In that conditional environment, independently reviewed rendered Allow
completed the exact daemon/curl request in 521 ms with a matching allowed row
and zero pending; the observer sent no verdict. The same GUI also survived
bridge restart/token change and authenticated again. Those results are separate
from the helper-only token-rotation timing.

The reviewed GUI binary also rejected a nonmember's token access in a bounded
probe. Both tested accounts had read-only IPC/auth mounts, with denied mutation
attempts. Resolved, pending and interrupted daemon-stop samples were captured;
the pending sample retained both queue watchdog warnings and an unsuccessful
`nfq_close` message despite exit zero. The final resolved stop after actual GUI
Allow also retained one queue watchdog warning, the `nfq_close` message and an
nftables netlink `operation not permitted` error despite no live Ask.
These results do not resolve the known
daemon shutdown race. The retained KDE 6.9 runtime also produced an end-of-life
warning at guest installation; a supported SDK/runtime needs build and runtime
validation before release.


## Stage into an image

Use `packaging/system/stage.sh`, not a live installer. It validates a
previously verified SHA-256, checks that the selected binary advertises
`SNITCHWATCH_SYSTEM_BRIDGE=1`, then writes only beneath the supplied staging
root:

```bash
packaging/system/stage.sh /path/to/image-root \
  /path/to/verified/snitchwatch-bridge-cli <verified-sha256>
```

The staged overlay supplies sysusers, tmpfiles, one system service, two
socket units, and the one packaged opensnitchd rule.

Both shipped opensnitchd configs set `"ProcMonitorMethod": "ebpf"` and
`"Ebpf": {"ModulesPath": "/usr/lib/opensnitchd/ebpf"}`, and stage.sh does not
change either. (Superseded, 2026-11-08: an earlier version of this paragraph
said the bazzite-tower image overwrites the method to `"proc"` because eBPF
failed to load on the owner's laptop kernel, snitchwatch#6. That failure was
later shown to be a rootless-container permission artifact; the baked daemon
runs as root and ebpf loads, see `packaging/bluebuild/recipe.yml` and
`docs/superpowers/specs/2026-10-22-ebpf-groundwork.md`. Because `ModulesPath` is pinned, modules added under `/usr/local/lib/opensnitchd/ebpf`
need a config edit to be found. Whether a given image
actually has the module files installed is a separate question; the load-test
runbook is `docs/superpowers/research/2026-11-07-ebpf-load-test-runbook.md`.) The BTF
requirement is explained in
`docs/superpowers/specs/2026-07-14-daemon-kernel-diagnostics-design.md`; the
modules are not CO-RE, so matching kernel headers matter more than BTF.

`/etc/opensnitchd/rules/000-snitchwatch-bridge-fetch.json` lets this
account's bridge download blocklists over HTTPS (TCP 443), which a
`DefaultAction: deny` opt-in would otherwise block. Denies and blocklists still win; see
[`../../packaging/README.md`](../../packaging/README.md#the-packaged-fetch-rule).
After the first boot, confirm that
`sudo grep 'Error compiling list rule' /var/log/opensnitchd.log` (the shipped config sets `LogFile: /var/log/opensnitchd.log`, so the journal won't show it) finds nothing for it. Enable the two `.socket` units in the image/preset; do not
enable the service directly.

The overlay also stages the daemon's config and its drop-in, as one artifact
with the socket they dial (PR #166 H1):

- `/etc/opensnitchd/default-config.json` (source:
  `packaging/system/opensnitchd-default-config.json`): `DefaultAction: allow`
  (owner decision 2026-10-25; `deny` is an operator opt-in) and
  `Server.Address: unix:opensnitchd.sock`. The BlueBuild recipe carries the
  same config. Copy the staged tree after the recipe's `files` module so
  the staged config and its systemd drop-in ship together.
- `/usr/lib/systemd/system/opensnitch.service.d/snitchwatch-system-bridge.conf`
  (source: `packaging/system/opensnitch-snitchwatch-system-bridge.conf`), so
  the relative address resolves inside the protected runtime directory, after
  systemd has created the listener:

```ini
[Unit]
Wants=snitchwatch-system-bridge-grpc.socket
After=snitchwatch-system-bridge-grpc.socket

[Service]
WorkingDirectory=-/run/snitchwatch
```

Whether the absolute `unix:///run/snitchwatch/opensnitchd.sock` URI works
with OpenSnitch 1.8.0 is **unverified**. Commit 2690109 recorded that it
didn't; a PR #166 review reads `config_utils.go` as stripping only `unix:`
and gRPC's passthrough dialing the absolute path, as upstream's own default
`unix:///tmp/osui.sock` does. On a test VM, try the absolute address first;
if the daemon connects through it, switch the config to it, so the address
no longer depends on the drop-in's working directory. Either way, verify the
daemon connects before rolling the image out.

### Missing socket, and console recovery

`Wants=` (not `Requires=`) and the `-` on `WorkingDirectory` are deliberate
(owner decision 2026-10-16): if the socket or `/run/snitchwatch` is missing,
`opensnitch.service` still starts, has no UI to dial, and applies its
`DefaultAction`. As shipped that is `allow`, so unmatched traffic keeps
flowing. If you opted into `deny`, nothing outside the rules gets out, so the
desktop may have no network until the bridge is back, and the recovery steps
below apply.
The bridge can't report this itself: without its socket it isn't running,
so neither the GUI nor its diagnostics can see it. From a console (a VT
login works without network), in this order:

```bash
# 1. Look.
systemctl status snitchwatch-system-bridge-grpc.socket snitchwatch-system-bridge.service
ls -ld /run/snitchwatch /run/snitchwatch-auth   # root root 0711; snitchwatch snitchwatch-ui 2750
ls -l /run/snitchwatch/                         # opensnitchd.sock: root root, srw-------
journalctl -b -u snitchwatch-system-bridge.service -u snitchwatch-system-bridge-grpc.socket

# 2. Recreate the runtime directories (the overlay's
#    /usr/lib/tmpfiles.d/snitchwatch.conf); a no-op if they exist.
sudo systemd-tmpfiles --create snitchwatch.conf

# 3. Clear the failed state and start both sockets.
sudo systemctl reset-failed snitchwatch-system-bridge.service \
  snitchwatch-system-bridge-grpc.socket snitchwatch-system-bridge-gui.socket
sudo systemctl start snitchwatch-system-bridge-grpc.socket snitchwatch-system-bridge-gui.socket
ls -l /run/snitchwatch/opensnitchd.sock         # must exist now

# 4. Restart the daemon. Required, not optional: its working directory is
#    fixed when it starts, so a daemon that started while /run/snitchwatch
#    was missing stays in / and keeps dialing /opensnitchd.sock until it is
#    restarted, even with the directory and socket back.
sudo systemctl restart opensnitch.service
```

The bridge service has `StartLimitIntervalSec=0` (PR #166 L1): a crash loop
keeps retrying every 2 s (`RestartSec`) instead of hitting systemd's start
limit and leaving the bridge and its sockets failed until someone runs the
`reset-failed` above. A bridge that crashes on every start still needs the
journal and a fix; under `deny` the network stays closed meanwhile.

#### Restoring the `allow` default

If the bridge can't be brought back (missing binary, crash on every start),
undo a `deny` opt-in from the console instead. The Unix transport stays as is.
The daemon saves this file root-only (0600), so build and check the
replacement as root, swap it in only if `jq` succeeded, and restart only then:

```bash
sudo sh -c 'set -e; f=/etc/opensnitchd/default-config.json
  jq -e ".DefaultAction = \"allow\"" "$f" > "$f.new"
  chmod 600 "$f.new"; cp -p "$f" "$f.deny"; mv "$f.new" "$f"' \
  && sudo systemctl restart opensnitch.service
sudo jq .DefaultAction /etc/opensnitchd/default-config.json   # "allow"
```

### Before rebooting into the image: the `/etc` merge

An image update keeps a locally edited `/etc` file: ostree's three-way merge
leaves an `/etc/opensnitchd/default-config.json` changed on the host (for
example by the old per-user setup, or by the daemon saving a CHANGE_CONFIG)
as it was, on `127.0.0.1:50051`, instead of taking the image's. Before
rebooting into the new deployment:

```bash
sudo ostree admin config-diff | grep opensnitchd
sudo jq .Server.Address /etc/opensnitchd/default-config.json
sudo jq .DefaultAction /etc/opensnitchd/default-config.json
```

A locally modified file keeps its `DefaultAction` too: an r15 host can carry
`deny` forward without anyone opting in (the daemon saves CHANGE_CONFIG to
this file). Unless you chose `deny`, expect `"allow"`.

If `config-diff` lists `M etc/opensnitchd/default-config.json` (locally
modified), the merge will keep it. Undo the local change before rebooting:

```bash
sudo cp /usr/etc/opensnitchd/default-config.json /etc/opensnitchd/default-config.json
sudo ostree admin config-diff | grep opensnitchd   # now lists nothing
```

`/usr/etc` holds the booted deployment's pristine copy; with `/etc` equal to
it again, the merge at reboot (rpm-ostree finalizes staged deployments at
shutdown) takes the new image's file. After the reboot,
`sudo jq .Server.Address /etc/opensnitchd/default-config.json` must print
`"unix:opensnitchd.sock"`. If it doesn't (the change was made after the
check, or deployments weren't staged), repeat the `cp` from the new
deployment's `/usr/etc` from a console and `sudo systemctl restart
opensnitch.service`. Never leave `127.0.0.1:50051` with `deny`: that is the
squattable transport (#35).

## Connection history on disk

Connection history is opt-in and off until a user enables it in the GUI
(Connection history page, "Enable recording…"). It needs **no packaging
change**: the unit already carries everything it uses, and the bridge never
creates anything for history until it is enabled.

### Where it lives

| Item | Value | Source |
|---|---|---|
| State directory (system bridge) | `/var/lib/snitchwatch`, created by `StateDirectory=snitchwatch` with `StateDirectoryMode=0700`, owned by `snitchwatch` | `packaging/system/snitchwatch-system-bridge.service`; `history::SYSTEM_STATE_DIR` |
| History directory | `/var/lib/snitchwatch/history/`, 0700, owned by the bridge account; created on first enable | `history::DIR_NAME`, `history::locate` |
| Database | `/var/lib/snitchwatch/history/history.db`, 0600 | `history::DB_FILE` |
| Settings and consent record | `/var/lib/snitchwatch/history/settings.json`, 0600: the enabled flag, retention, budget and the consent record. It sits beside the database so clearing the database keeps it; deleting history removes it | `history::SETTINGS_FILE` |
| Writer lock | `history.lock` in the same directory (the single-writer `flock`); clear and delete never remove it | `crates/snitchwatch-bridge/src/history/control_lock.rs` |
| Transient files | `history.db.deleting` (a delete in progress) and `history.db.new` (a clear in progress), plus `history.db-journal` while a commit is open (journal mode is DELETE). The bridge uses no `-wal` or `-shm`; clear and delete refuse to run while any SQLite sidecar of the store exists | `crates/snitchwatch-bridge/src/history/control_files.rs`; `crates/snitchwatch-bridge/src/sqlite_file.rs` |

The hardening is unchanged by history: `ProtectSystem=strict` with
`ReadWritePaths=/run/snitchwatch-auth` as the only writable path.
`StateDirectory=` is what makes `/var/lib/snitchwatch` writable under
`ProtectSystem=strict`. The system bridge accepts no other state directory
(`STATE_DIRECTORY` must be `/var/lib/snitchwatch`).

There is no per-user unit since #35. A bridge started by hand for development
finds its state directory from `STATE_DIRECTORY` or `SNITCHWATCH_STATE_DIR`
(`docs/ENV.md`) and keeps history in `<state dir>/history/`; with neither set
it has no state directory and history reports
`unavailable: no persistent state directory`.

Nothing here is a setting of the history feature itself: there is no variable
or file that turns recording on. Only the GUI's enable action, with the
consent text shown, writes `settings.json`.

### Backups

The database is unencrypted and holds raw application paths, destination hosts
and IP addresses. A backup of it retains what the user later deletes, and a
restore would bring deleted history back. Exclude the history directory, and
only that: blocklist subscriptions and profiles live beside it in the same
state directory and are worth backing up.

```bash
# Illustrative and not run on a real host: check the exclude syntax of your own
# tool and version. Each line excludes only the history directory.
restic backup /var/lib/snitchwatch --exclude=/var/lib/snitchwatch/history
borg create --exclude=/var/lib/snitchwatch/history ::snitchwatch-{now} /var/lib/snitchwatch
```

For a backup tool that works from a list of paths, drop
`/var/lib/snitchwatch/history` from the list. A filesystem or LVM snapshot
cannot exclude one directory; treat its contents as containing history.
This matches the opt-in text, which tells the user to exclude the database's
parent directory from backups.

### Several users on one host

The system bridge keeps **one** store in `/var/lib/snitchwatch/history/` for
the whole host. It does not tag rows by user. Every member of `snitchwatch-ui`
can connect to the GUI socket (`SocketGroup=snitchwatch-ui`, `SocketMode=0660`)
and so can read, enable, disable, clear and delete all users' history. Adding a
user to the group therefore gives that user the whole history. This is the
design (decisions 1 and 14 of the history plan). The opt-in text tells the user
that authorized GUI users can *read* the history; the control powers (enable,
disable, clear, delete) are documented here, not in that text. Membership in `snitchwatch-ui` is the only
boundary: there is no polkit step or per-user filter for history in v1.

### History removal and clock changes

A date-range deletion must leave at least one event. If the selected range
would remove every stored event, use Clear history and review its preview.
Clear history erases the stored events while keeping the recording settings.

The system bridge starts without waiting for time synchronization. A large
wall clock step after startup can make retention reduction refuse. Once the
host clock is correct and stable, restart `snitchwatch-system-bridge.service`
and request a fresh retention preview.

### Removing history, and uninstalling

Removing the Flatpak GUI does **not** stop recording: the host bridge keeps
writing history while it is enabled, and history stays on disk until it is
deleted. In this order:

1. In the GUI, choose "Disable recording (keep history)". Recording stops;
   nothing is deleted yet.
2. Choose "Delete history…", read the preview and confirm. This removes the
   database and `settings.json`, turns recording off and revokes the consent
   record, so history needs a fresh opt-in to start again. The empty
   `history/` directory and `history.lock` stay behind (the bridge never
   removes them); they hold no connection data.
3. Remove the Flatpak GUI:
   `flatpak uninstall org.snitchwatch.Snitchwatch`.

If the GUI is already gone, delete history by hand, with the bridge stopped.
Both packaged sockets can start the service on a connection, so a daemon reconnect could start an enabled writer in the middle
of the delete. Stop both sockets **and** the service, check that all three stay
stopped, remove only the history directory, then start the sockets again:

```bash
sudo systemctl stop snitchwatch-system-bridge-grpc.socket snitchwatch-system-bridge-gui.socket snitchwatch-system-bridge.service
systemctl is-active snitchwatch-system-bridge-grpc.socket snitchwatch-system-bridge-gui.socket snitchwatch-system-bridge.service   # all three: inactive
sudo rm -r -- /var/lib/snitchwatch/history
sudo systemctl start snitchwatch-system-bridge-grpc.socket snitchwatch-system-bridge-gui.socket
systemctl is-active snitchwatch-system-bridge-grpc.socket snitchwatch-system-bridge-gui.socket   # both: active
```

Then check that the daemon reconnected. Socket activation starts the service
on the daemon's next dial, so `systemctl is-active snitchwatch-system-bridge.service`
reads `active` after a few seconds (run it again until it does), the GUI
reconnects, and the Connection history page reports history off. If the service
stays inactive, the daemon did not re-dial: follow step 4 of "Missing socket,
and console recovery" above (restart `opensnitch.service`).

`settings.json` is inside the removed directory, so history comes back off
after the restart. **Never delete the whole `/var/lib/snitchwatch`**: it also
holds blocklists, profiles and curated state. While the sockets are stopped
the daemon has no UI to dial and applies its `DefaultAction` (`allow` as
shipped; see "Missing socket, and console recovery" above); start the sockets
again promptly, and read that section first if you opted into `deny`.

A per-user (development) bridge has no unit and no sockets to stop. Stop the
process you started, confirm it has exited, remove `<state dir>/history`, and
start it again.

What was and was not checked: the paths, modes and file names above are read
from the unit files and the bridge code and are guarded by
`just package-check` (`crates/snitchwatch-bridge/tests/packaging_shape/history_docs.rs`). The commands
were **not** run against a real system bridge; that is the tower's
acceptance step, in `docs/RUNBOOK.md`.

## GUI profile, migration, and verification

Build/install the
`packaging/flatpak/org.snitchwatch.Snitchwatch.system.yml` profile, the only
shipped one (the per-user profile with its `xdg-run/snitchwatch` bridge is gone,
#35). An older per-user install of the same app-id is replaced by it. It
grants read-only `/run/snitchwatch` and `/run/snitchwatch-auth`, and sets `SNITCHWATCH_SYSTEM_BRIDGE=1` for the GUI.

The reviewed manifests declare checksum-pinned protoc 29.3 and the Rust SDK
extension's mold linker, with compiler and debug tooling removed before export.
Both profiles retain their existing runtime permissions. See
[`../../packaging/flatpak/README.md`](../../packaging/flatpak/README.md) for
pinned Cargo-source generation and clean build preparation. An isolated x86_64
system-profile source build passed with Qt 6.9.3 and Rust 1.89.0 from reviewed
snapshot SHA-256 `851f3a5647c373fe88477b0dddb63b5bc980084611f1d0b934f5ae82dd50cf07`.
That snapshot includes the reviewed uncommitted runtime/tool changes; it does
not establish release publication or immutable image installation. Guest
installation reported the retained KDE 6.9 runtime as end-of-life; rebuild and
repeat release validation with a supported SDK/runtime before publication.

For a native GUI launch instead, select the same profile explicitly:

```bash
SNITCHWATCH_SYSTEM_BRIDGE=1 snitchwatch-kirigami
```

Its process still needs host `snitchwatch-ui` group membership to connect.
Before relying on this setup, test the actual Flatpak on the target image: a
group member must connect and a non-member must receive `EACCES`; the sandbox
must not be able to create or replace either socket path. Do not add
`--share=network` as a workaround.

This is an overlay until a bridge release packages these files and the daemon
configuration migration together. The bridge release tarball carries only the
binary and manifest; the units live here in `packaging/system/`.

Broad recommended DNS uses the authenticated ticket and durable consent protocol
documented in [curated broad opt-in](../bridge/curated-broad-opt-in.md).
