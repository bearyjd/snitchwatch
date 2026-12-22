# GUI Flatpak builds

The system profile builds the Kirigami GUI from source with KDE SDK 6.11 and
its `org.freedesktop.Sdk.Extension.rust-stable` extension. It uses read-only
`/run/snitchwatch` and `/run/snitchwatch-auth` mounts. The per-user profile
was retired with the per-user bridge (#35); the system profile is what ships.

The current source manifest includes
`--system-talk-name=org.fedoraproject.FirewallD1` for **Host Firewall**. The
GUI reads zones, services, ports and policies from the host firewalld service.
Firewalld can request administrator authorization for Saved reads or confirmed
edits. The app still reaches the OpenSnitch bridge via its mounted Unix socket.

Current source also includes grouped Connections filtering and the local
IP research preview. Enabled custom providers open in the desktop browser
after an explicit confirmation. Built-in providers need route verification
before launch. These features use the existing Flatpak permissions.
[IP research usage](../../README.md#privacy)

The stable [r16.2 bundle](https://github.com/bearyjd/snitchwatch/releases/tag/r16.2)
uses source `552eb6f8` and predates this grant. Its internal Flatpak branch
remains `r16.2-candidate`. The Tower bridge image uses a separate source pin.
For the r18 prerelease workflow and acceptance steps, see the
[r18 candidate guide](../../docs/packaging/r13-candidate-gui-ci.md).

The October 5 validation retained KDE 6.9 and reported it as end-of-life.
The manifest now intentionally selects supported stable KDE 6.11 with its
25.08 Rust extension. Record exact SDK/runtime/extension commits and repeat
clean build and default KDE startup validation before publication. Historical
6.9 conditional GUI results remain separate from those new release gates.

The declared compiler inputs currently support **x86_64 only**. The manifests
download protoc 29.3 from the official protobuf release and verify its
SHA256. They install it under `/app/libexec/snitchwatch-build-tools` for
tonic's build script, then remove that directory before export. No protobuf
compiler or Rust compiler belongs in the exported runtime.

The Rust extension supplies mold. GCC needs an `ld.mold` name, so the
manifests create a symlink inside the GUI's temporary build directory and
append `-B` and `-fuse-ld=mold` to the inherited SDK Rust flags. They preserve
the SDK's existing optimization and hardening flags. An unexpected
`CARGO_ENCODED_RUSTFLAGS` causes a build failure because it would override
those flags. This uses GCC's supported linker selection rather than an
external compiler adapter. The pinned SDK must contain GCC 12.1 or newer
and the Rust extension's mold executable. See [GCC link options](https://gcc.gnu.org/onlinedocs/gcc/Link-Options.html),
[SDK mold usage](https://github.com/rui314/mold#how-to-use),
and [CXX-Qt linking](https://kdab.github.io/cxx-qt/book/internals/build-system.html).

## Generate and verify Cargo inputs

Run from the repository root with Python 3.11+, `aiohttp` and `tomlkit`
available in the build-preparation environment. The upstream generator's
dependency requirements are declared in its pinned script; no dependency
installation happens during the app build.

`cargo-generator-pin.json` records the exact upstream revision and script
SHA256. Download that exact URL to a preparation directory, then run:

```sh
python3 packaging/flatpak/generate-cargo-sources.py \
  --generator /path/to/preparation/flatpak-cargo-generator.py
```

The wrapper checks the generator checksum before executing it, invokes it
on the current `Cargo.lock`, and checks every generated crate URL and
checksum plus Cargo source replacement configuration against that lockfile.
It writes `generated-cargo-sources.json` and
`generated-cargo-sources.provenance.json`. Regenerate whenever the lockfile
changes, and retain both outputs with build evidence. The verifier currently
accepts crates.io registry dependencies and local workspace crates; a new
Git dependency requires an explicit verifier update.

## Build and retain evidence

Initialize the pinned `vendor/opensnitch` submodule before preparing source;
the proto crate reads it during compilation. Use a fresh source export and
target directory. Do not include developer `.cargo/config.toml`, `target/`,
cached GUI executables, or external compiler adapters in that export.

After preparing the generated sources, build without installing or launching
the application:

```sh
flatpak-builder --user --disable-cache --keep-build-dirs \
  --state-dir=/path/to/fresh-builder-state \
  --repo=/path/to/fresh-export-repo /path/to/fresh-app-dir \
  packaging/flatpak/org.snitchwatch.Snitchwatch.system.yml
```

Cargo uses `--locked --offline`; source downloads occur before the build.
The build sandbox has no network grant. Install SDK/runtime dependencies in
an isolated Flatpak installation before building and retain their exact
commits; the manifest does not pin a mutable runtime branch to a commit itself.

Record the source commit and patch/snapshot hash, OpenSnitch gitlink,
lockfile and generated source hashes, exact SDK/runtime/extension commits,
tool versions, build log, exported metadata, executable and bundle hashes.
Check the freshly linked build executable's `.comment` section for mold; the
standard export strip can remove it. Verify hardening on the exported executable
and inspect final permissions. A finish/export of an existing GUI binary does not
establish a clean source build. Build/export alone also does not establish
guest runtime acceptance or production rollout readiness.

## GUI logs from a Flatpak run

The GUI logs to stderr. `SNITCHWATCH_LOG` (else `RUST_LOG`, else `info`)
sets the `tracing` filter. When `SNITCHWATCH_LOG` is set, the log also goes
to `gui.log` in the app's state directory:
`~/.var/app/org.snitchwatch.Snitchwatch/.local/state/snitchwatch/gui.log`.

- Each start keeps the previous run's log as `gui.log.1` and starts
  `gui.log` empty, so a restart to reproduce a bug keeps the evidence.
- Both are owner-only (0600, in a directory created 0700). A `gui.log`
  that is a symlink, FIFO, another user's file or a hard link is refused,
  and the GUI logs to stderr only.
- WebSocket frames are never logged, whatever the filter: `tungstenite`
  and `tokio_tungstenite` are capped at `info`, because they log every
  frame's payload at `trace`, and the first frame to the bridge is its
  handshake token. Even so, treat a debug log as private.

```bash
systemd-run --user --unit=snitchwatch-gui-dbg \
  flatpak run --user --log-session-bus \
    --env=SNITCHWATCH_LOG=snitchwatch_kirigami=debug,zbus=info,info \
    org.snitchwatch.Snitchwatch
```

`flatpak run` moves itself into `app-flatpak-org.snitchwatch.Snitchwatch-*.scope`
before starting the app, so journald files the app's stderr (and
`--log-session-bus`'s proxy log) under that scope, not under
`snitchwatch-gui-dbg.service`:

```bash
journalctl --user -u 'app-flatpak-org.snitchwatch.Snitchwatch-*' --since -10min
```

## Candidate publication CI

The clean system-profile candidate builder and fixed prerelease publisher are
specified in [r18 candidate GUI CI](../../docs/packaging/r13-candidate-gui-ci.md).
Primary-reviewed immutable SHA authorization and green native/QML CI precede
the guarded candidate-branch push; the publisher judges the newest exact-head
CI run, skipping only an unfinished first attempt such as the one that push
itself starts (an unfinished rerun holds publication). The
release packet binds bundle bytes and all source/runtime/toolchain identities;
independent runtime acceptance still precedes any stable reuse of those bytes.
