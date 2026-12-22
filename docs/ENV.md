# Environment variables

The variables the program code and shipped units read, plus the notable build, release and
test knobs, with the file and line that reads each (line numbers are for commit 55a41edc;
re-run the greps if they drift). Not exhaustive: Cargo-provided `CARGO_*` variables, GitHub
Actions context variables (`GITHUB_*`, `RUNNER_TEMP`) and generic shell variables are not
listed one by one. Never
put a secret value in this file, in a unit, or in a shell history: the bridge
handshake token is a generated file, not a variable (see `docs/RUNBOOK.md`).

Required column: "no" means the code has a default or tolerates absence.

## Runtime: bridge (`snitchwatch-bridge-cli`)

Help text source: `crates/snitchwatch-bridge-cli/src/cli.rs:61-83`.

<!-- AUTO-GENERATED: crates/snitchwatch-bridge-cli/src/{config,main,storage,activation,logging}.rs, crates/snitchwatch-bridge/src/auth.rs, crates/snitchwatch-spike/src/main.rs -->
| Variable | Read at | Required | Purpose / values / default |
|---|---|---|---|
| `SNITCHWATCH_DEV_TCP` | `crates/snitchwatch-bridge-cli/src/config.rs:72`, `main.rs:95`; `crates/snitchwatch-spike/src/main.rs:286` | no | Exactly `1` allows loopback TCP gRPC (**dev only**, #35); any other set value is an error before any I/O. Also used by the test suites and by `snitchwatch-spike` for TCP. Combined with `SNITCHWATCH_SYSTEM_BRIDGE=1` it is an error. Without it the bridge listens on the per-user Unix socket `$XDG_RUNTIME_DIR/snitchwatch-grpc/opensnitchd.sock` (dir 0700, socket 0600; the spike uses `spike.sock` in the same directory) and refuses to start if `XDG_RUNTIME_DIR` is unset, empty or relative (`config.rs:155-165`). |
| `SNITCHWATCH_GRPC_BIND` | `crates/snitchwatch-bridge-cli/src/config.rs:73` | no | gRPC TCP bind address, **only with `SNITCHWATCH_DEV_TCP=1`**; default `127.0.0.1:0`, must be loopback (`0.0.0.0` is refused). Set without the flag it is a hard error naming the flag (a stale unit or script). |
| `SNITCHWATCH_WS_SOCKET` | `crates/snitchwatch-bridge-cli/src/config.rs:78` | no | WS Unix socket path. Default `$XDG_RUNTIME_DIR/snitchwatch/bridge.sock`. |
| `SNITCHWATCH_SYSTEM_BRIDGE` | `crates/snitchwatch-bridge-cli/src/main.rs:93` | no | Exactly `1` selects system mode (strict systemd socket activation); any other set value is an error (`main.rs:98`); unset selects the dev/per-user mode (Unix gRPC socket, or loopback TCP with `SNITCHWATCH_DEV_TCP=1`). |
| `STATE_DIRECTORY` | `crates/snitchwatch-bridge-cli/src/storage.rs:146` | no | Set by systemd `StateDirectory=`; wins over `SNITCHWATCH_STATE_DIR`; empty counts as unset (`storage.rs:188-191`). System mode accepts only `/var/lib/snitchwatch` (`storage.rs:208-213`, `cli.rs:78-80`). |
| `SNITCHWATCH_STATE_DIR` | `crates/snitchwatch-bridge-cli/src/storage.rs:147` | no | Used when `STATE_DIRECTORY` is unset. With neither, blocklists and profiles are kept in memory only. |
| `XDG_RUNTIME_DIR` | `crates/snitchwatch-bridge/src/auth.rs:93`; `crates/snitchwatch-bridge-cli/src/config.rs:74` | no | Base of the `snitchwatch/` socket and token directory (and `snitchwatch-grpc/`). If unset, `auth::runtime_dir` falls back to `<OS temp dir>/snitchwatch` for the WS socket and token: kept for bridge-cli dev-TCP mode, but `auth::write_token_file` now refuses a `snitchwatch` directory that is a symlink or one not owned by the euid, and tightens its own to 0700 (#378), so a pre-planted `/tmp/snitchwatch` is rejected rather than chmodded/written through; the per-user gRPC socket guards against it by refusing to start; the shipped system bridge sets its own paths. |
| `LISTEN_PID`, `LISTEN_FDS`, `LISTEN_FDNAMES` | `crates/snitchwatch-bridge-cli/src/activation.rs:35-37` | system mode only | systemd socket-activation protocol; missing values are an error (`.context("... missing")`). Set by systemd, not by hand. |
| `RUST_LOG` | `crates/snitchwatch-bridge-cli/src/logging.rs:13` | no | `tracing` EnvFilter; default `info` when unset or unparsable. The shipped system unit uses that default. WebSocket frame loggers are capped at `info`. |
| `PATH` | `crates/snitchwatch-bridge/src/diagnostics/kernel_probe.rs:19` | no | Searched for `nft` by the kernel probe; unset means "not found". (`scanner-core/src/inspector.rs:127` does the same lookup for `SystemInspector::which`.) |
<!-- /AUTO-GENERATED -->

Variables fixed by the shipped units (not read from your shell):

| Unit | Sets | Source |
|---|---|---|
| system unit | `SNITCHWATCH_SYSTEM_BRIDGE=1`, `SNITCHWATCH_WS_SOCKET=/run/snitchwatch/bridge.sock`, `SNITCHWATCH_WS_TOKEN_PATH=/run/snitchwatch-auth/token`, `HOME=/var/lib/snitchwatch`, `XDG_STATE_HOME=/var/lib` | `packaging/system/snitchwatch-system-bridge.service:20-24` |
| system Flatpak | `SNITCHWATCH_SYSTEM_BRIDGE=1` (`--env=`) | `packaging/flatpak/org.snitchwatch.Snitchwatch.system.yml:77` |

Connection history has no variable of its own. It lives in `<state dir>/history/`, where
`<state dir>` is the directory resolved from `STATE_DIRECTORY` or `SNITCHWATCH_STATE_DIR` above
(`/var/lib/snitchwatch` for the system unit), and with neither set it is `unavailable`. See
`docs/packaging/system-bridge-integration.md` "Connection history on disk".

## Runtime: GUI (`snitchwatch-kirigami`)

<!-- AUTO-GENERATED: crates/snitchwatch-kirigami/src/*.rs -->
| Variable | Read at | Required | Purpose / values / default |
|---|---|---|---|
| `SNITCHWATCH_WS_SOCKET` | `crates/snitchwatch-kirigami/src/bridge_runtime.rs:270` | no | Client socket override. |
| `SNITCHWATCH_SYSTEM_BRIDGE` | `.../bridge_runtime.rs:271` | no | Exactly `1` selects `/run/snitchwatch/bridge.sock`; otherwise `$XDG_RUNTIME_DIR/snitchwatch/bridge.sock`. |
| `SNITCHWATCH_WS_TOKEN_PATH` | `.../bridge_runtime.rs:289` | no | Token file override; custom sockets default to a sibling token, the system socket to `/run/snitchwatch-auth/token` (`cli.rs:88-90`). |
| `SNITCHWATCH_LOG` | `.../logging.rs:110` | no | EnvFilter for the GUI log; when set to a non-blank value, also writes `gui.log` in the state dir (`logging.rs:21-28,66-69`). Takes priority over `RUST_LOG`. A blank or whitespace-only value counts as unset (`logging.rs:60-76`). |
| `RUST_LOG` | `.../logging.rs:111` | no | Used if `SNITCHWATCH_LOG` is unset or blank; no file log. Default `info`; an unparsable filter falls back to `info`. |
| `SNITCHWATCH_SCANNER_BIN` | `.../scanner.rs:124` | no | Scanner binary for the native transport; default `scanner_broker::SCANNER`. Ignored inside a Flatpak (`/.flatpak-info` selects the broker, `scanner.rs:120`). |
| `SNITCHWATCH_GEOIP_DB` | `.../geo/resolver.rs:423` | no | Explicit country DB path; highest priority, even when stale (`resolver.rs:432-435`). |
| `SNITCHWATCH_GEOIP_CITY_DB` | `.../geo/resolver.rs:436` | no | Explicit city DB path (ignored if `SNITCHWATCH_GEOIP_DB` is set). |
| `HOME` | `.../paths.rs:133,141`, `.../app_icons.rs:408,504` | no | Base for per-user paths. In `paths.rs`, unset or empty falls back to a checked per-user root under `/tmp` (`paths.rs:121-127`); `app_icons.rs` has no such fallback and simply skips the HOME-derived dirs (`app_icons.rs:408,417`). |
| `XDG_STATE_HOME` | `.../paths.rs:14` | no | State dir (crash log, `gui.log`); default under `HOME`. |
| `XDG_DATA_HOME` | `.../paths.rs:18`, `.../geo/resolver.rs:425`, `.../geo/install.rs:34`, `.../app_icons.rs:413` | no | Data dir (GeoIP databases, `.desktop` icon lookup). |
| `XDG_CONFIG_HOME` | `.../paths.rs:27,31,39,44,50` | no | Config dir (settings, autostart file, learned data). |
| `XDG_DATA_DIRS` | `.../app_icons.rs:418` | no | `.desktop` search dirs; default `/usr/local/share:/usr/share`. |
| `XDG_RUNTIME_DIR` | `crates/snitchwatch-bridge/src/auth.rs:93` via `.../bridge_runtime.rs:272`; `.../single_instance.rs:125` | no | Base of the GUI's default socket path (`<dir>/snitchwatch/bridge.sock`) and of the session-bus fallback below. |
| `DBUS_SESSION_BUS_ADDRESS` | `.../single_instance.rs` (`session_bus_address`) | no | Session bus for the single-instance name; if unset, `$XDG_RUNTIME_DIR/bus` when that is a socket; with neither, the check is skipped and the GUI starts normally. |
| `QT_QPA_PLATFORM` | `.../main.rs:57` | no | Only compared with `offscreen` to decide whether to default `QT_QUICK_CONTROLS_STYLE`. |
| `QT_QUICK_CONTROLS_STYLE` | `.../main.rs:56` | no | Defaulted to `Basic` only when `QT_QPA_PLATFORM=offscreen` and it is unset (`main.rs:56-59`). |
<!-- /AUTO-GENERATED -->

## Debug flags (GUI)

| Variable | Read at | Rule |
|---|---|---|
| `SNITCHWATCH_DEMO` | `crates/snitchwatch-kirigami/src/demo.rs:24` | Exactly `1` enables demo mode (fake rows, bridge never started); anything else, including `true`, is off (`demo.rs:18-20`). |
| `SNITCHWATCH_ALLOW_MULTIPLE` | `.../single_instance.rs` (`EnvSnapshot::from_process`) | Exactly `1` skips the single-instance check, so a second GUI starts beside a running one (for running two builds); anything else, or unset, keeps one GUI per session. `SNITCHWATCH_DEMO=1` skips it too. |
| `SNITCHWATCH_SCREENSHOT_DIR` | `.../demo.rs:33` | Honoured only with `SNITCHWATCH_DEMO=1` and a non-empty value (`demo.rs:27-29`). |
| `SNITCHWATCH_TEXT_TRACE` | `.../bridge_bindings.rs:61` | Exactly `1` turns the on-screen text change log on; `""`, `0`, `true`, `yes` are off (test at `bridge_bindings.rs:71-76`). |

## Scanner (`scanner-cli`)

<!-- AUTO-GENERATED: crates/scanner-cli/src/{lib,main}.rs -->
| Variable | Read at | Required | Purpose |
|---|---|---|---|
| `HOME` | `crates/scanner-cli/src/lib.rs:31` | yes | User whose surfaces are scanned; exit 2 with "HOME is not set" if absent. |
| `SNITCHWATCH_SCANNER_STATE_DIR` | `crates/scanner-cli/src/lib.rs:35` | no | Directory for `scans.db`; overrides the next two. |
| `XDG_STATE_HOME` | `crates/scanner-cli/src/lib.rs:37` | no | `$XDG_STATE_HOME/snitchwatch-scanner`; else `$HOME/.local/state/snitchwatch-scanner`. |
| `RUST_LOG` | `crates/scanner-cli/src/main.rs:28` | no | EnvFilter, default `info`, to stderr. |
<!-- /AUTO-GENERATED -->

## Build and release pins

`packaging/release/pins.env` is the source of truth for the release pins (plain
`KEY=value` lines, sourced by the justfile and release scripts). The eBPF module
build has its own `packaging/ebpf/pins.env`, parsed and never sourced; its
`SW_OPENSNITCH_COMMIT` must equal the release one.

<!-- AUTO-GENERATED: packaging/release/{pins.env,build-bridge.sh,repro-check.sh,check-install.sh,bridge_artifact.py}, .github/workflows/release.yml, packaging/ebpf/{pins.env,build-modules.sh}, packaging/scanner/stage.sh, packaging/endpoint-events/verify.sh, crates/snitchwatch-kirigami/build.rs, justfile -->
| Variable | Where | Value / meaning |
|---|---|---|
| `SW_BUILDER_IMAGE` | `pins.env:1` | `registry.fedoraproject.org/fedora:45@sha256:ea0998f4...`; must equal `container.image` in `release.yml` (`docs/packaging/bridge-release-artifact.md` "Maintaining the pins"). |
| `SW_RUST_VERSION` | `pins.env:2` | `1.100.0`; the build dies if the builder's rustc differs (`build-bridge.sh:103`). |
| `SW_PROTOC_VERSION` | `pins.env:3` | `33.5` (`build-bridge.sh:108`). |
| `SW_ARCH` | `pins.env:4` | `x86_64`. |
| `SW_OPENSNITCH_COMMIT` | `pins.env:5` | Must equal the `vendor/opensnitch` gitlink and checked-out HEAD (`build-bridge.sh:119,123`). |
| `SW_OPENSNITCH_TAG` | `pins.env:6` | `master-a1353848` (a label: upstream master is untagged); recorded as `opensnitch_tag` in the MANIFEST (`bridge_artifact.py:309`), not compared with the gitlink. |
| `RUSTC_WRAPPER`, `RUSTC`, `CARGO_BUILD_RUSTC(_WRAPPER)`, `CARGO_BUILD_RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`, `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_{LINKER,RUSTFLAGS}`, `RUSTC_WORKSPACE_WRAPPER` | `build-bridge.sh:40-42,90-92` | Always unset by the build (logged if they were set) so the MANIFEST's build command stays exact. |
| `TMPDIR` | `packaging/scanner/stage.sh:20` | Parent of the staging snapshot dir; default `/tmp`. |
| `SW_RELEASE_TAG` | `build-bridge.sh:170`, justfile `release-bridge` | Non-empty means release mode: must be `v<crate version>`, clean tree, repo-root `LICENSE`. |
| `ALLOW_DIRTY` | `build-bridge.sh:180` | `1` allows a dirty tree (dev only; recorded as `dirty` in the MANIFEST). |
| `SW_GIT_SHA` | `build-bridge.sh:159` | Commit being built; default HEAD, must equal HEAD. CI sets it in the "Resolve the commit to build" step (`release.yml:99`). |
| `SW_INSTALL_DEPS` | `build-bridge.sh:245` | `1` runs `install-deps.sh` first. |
| `SRC_DIR`, `OUT_DIR`, `CARGO_HOME`, `CARGO_TARGET_DIR` | `build-bridge.sh:10-14,75-81`; `repro-check.sh:59,73` | Defaults: derived from script path, `$SRC_DIR/dist`, `$HOME/.cargo`, `/tmp/sw-target`. |
| `SW_THROWAWAY_CONTAINER` | `check-install.sh:38` | Must be `1`; guard that the install check runs only in a throwaway container. |
| `SW_VERIFY_DNF_CACHE` | `packaging/endpoint-events/verify.sh:57` | Optional podman volume name for the dnf cache. |
| `SNITCHWATCH_BUILD_COMMIT` | `crates/snitchwatch-kirigami/build.rs:239` | Fallback commit id for the About page when git is unavailable; used only if it passes `is_commit_id`. |
| `SW_OPENSNITCH_COMMIT` (eBPF) | `packaging/ebpf/pins.env:7`; checked at `build-modules.sh:142-144` | Pins-file key, parsed by the script, not read from the environment; must equal the `packaging/release/pins.env` value. |
| `SW_EBPF_PROG_TREE_SHA256` | `packaging/ebpf/pins.env:12`; checked at `build-modules.sh:287-288` | Pins-file key: expected sha256 of the extracted `ebpf_prog` tree. |
| `SW_EBPF_CLANG_MAJOR`, `SW_EBPF_LLVM_MAJOR`, `SW_EBPF_LLC_MAJOR` | `packaging/ebpf/pins.env:24-26`; checked at `build-modules.sh:319-327` | Pins-file keys, all `21`: required major versions of `clang`, `llvm-strip` and `llc` (not checked with `--dry-run`). |
| `SW_EBPF_CLEAN` | `build-modules.sh:15-30` | Internal marker for the script's empty-environment re-exec. Do not set it: the script takes flags only and fails on an unexpected environment. |
<!-- /AUTO-GENERATED -->

## Tests and CI

| Variable | Read / set at | Purpose |
|---|---|---|
| `QT_QPA_PLATFORM=offscreen`, `QT_QUICK_CONTROLS_STYLE=Basic` | `crates/snitchwatch-kirigami/tests/smoke.rs:32-37` (set if unset); `.github/workflows/ci.yml` kirigami job; justfile `qml-test` | Headless Qt. Default Kirigami style hangs offscreen (`main.rs:51-55` comment). |
| `QT_FORCE_STDERR_LOGGING=1` | justfile `qml-test`; `ci.yml` qmltestrunner step | QML test output to stderr. |
| `QT_QUICK_BACKEND=software` | justfile `kirigami-screenshots`; `crates/snitchwatch-kirigami/tests/native-tray/run.sh:46,57` | Software Qt Quick renderer for the screenshot recipe and the native tray fixture. |
| `QT_LOGGING_RULES`, `QML_XHR_ALLOW_FILE_READ/WRITE` | `crates/snitchwatch-kirigami/tests/geo_qml.rs:29`, `crates/snitchwatch-kirigami/tests/status_pages_keyboard_qml.rs:219`, `crates/snitchwatch-kirigami/tests/level_rule_unavailable_once_qml.rs:33` | Set inside individual probes. |
| `CI` | `crates/snitchwatch-kirigami/src/notification_signals/bus_tests.rs:33,162`; `ci.yml` kirigami job (`CI: "true"`) | When set, missing `dbus-daemon`/`xdg-dbus-proxy` fails the private-bus tests instead of skipping. |
| `SNITCHWATCH_MOCK_ASK_RULE_DEADLINE_MS` | `tests/mock_opensnitchd/src/lib.rs:77` | Shrinks the mock's AskRule deadline (clamped; cannot exceed the real 120 s). Read once per process. |
| `SNITCHWATCH_DBIP_PROOF`, `SNITCHWATCH_DBIP_CITY_PROOF` | `crates/snitchwatch-kirigami/src/geo/install/tests.rs:158,540`; `crates/snitchwatch-kirigami/tests/geo_validation_worker.rs:177` | Path to a real DB-IP file for proof tests; the tests `expect` it, so leave them unset in normal runs. |
| `XDG_RUNTIME_DIR`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `SNITCHWATCH_WS_SOCKET`, `SNITCHWATCH_WS_TOKEN_PATH` | set to tempdirs by many `crates/snitchwatch-kirigami/tests/*_qml.rs` (e.g. `tray_lifecycle_qml.rs:33-35`, `learning_end_qml.rs:37`) | Test isolation; see `docs/CONTRIBUTING.md` "Test safety". |
| `SNITCHWATCH_TEST_*`, `*_CHILD` | `scanner-privileged/src/{command,containment,main}.rs`, `snitchwatch-bridge/src/history/tests.rs:502`, others | Internal re-exec markers for child-process tests; not user-facing. |
| `SNITCHWATCH_PROBE_ORIGINAL_HOME`, `SNITCHWATCH_PROBE_HOME` | `crates/snitchwatch-kirigami/tests/common/mod.rs:90,92` (set at `:217,219`) | Set by the pre-`main` test isolation constructor: the HOME the process started with, and the throwaway one; not user-facing. |
| `SW_STEPS` | `crates/snitchwatch-kirigami/tests/support/probe_runner.rs:64` | QML probe step limit; default `1000000`. |
| `SNITCHWATCH_TRAY_TEST_SDK` | `crates/snitchwatch-kirigami/tests/native-tray/run.sh:58` | Flatpak SDK for the native tray fixture; default `org.kde.Sdk//6.11`. |
| `R18_CANDIDATE_REVIEWED_SHA` | repository variable (`vars.`), `.github/workflows/candidate-gui.yml` | Owner-set full SHA authorising the candidate build and publish. Not a secret; the owner sets it (see `docs/RUNBOOK.md`). |
| `XDG_{DATA,CONFIG,CACHE}_HOME` | `.github/workflows/candidate-gui.yml:53-55` | Job-local dirs under `runner.temp`. |

No `.env.example` exists in the repo and no `.env` file is read by the code.
