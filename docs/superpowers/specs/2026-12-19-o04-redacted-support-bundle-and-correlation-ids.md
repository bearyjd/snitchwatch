# O04: redacted support bundle and correlation IDs

Status: **Proposed design. Docs only, and no code is authorised by this
document.** Implementation needs its own plan and the owner's answers to the
[owner decisions](#owner-decisions).
Baseline: main `ff568a44` (2026-12-19). Vendored daemon reference:
`vendor/opensnitch` at `a1353848`. The shipped daemon is the v1.8.0 RPM.
Roadmap item: **O04** ("Correlation IDs and redacted support bundle including
GUI lag", [roadmap](2026-10-24-competitive-feature-roadmap.md) line 197;
dependency "export allowlist and diagnostic event schema").
**Depends on C06's redaction pipeline**
([C06 design](2026-12-19-c06-process-tree-and-args.md),
`snitchwatch_bridge::redact`). It builds on O03's Status page (#476) and on the
analysis export's preview-and-save flow.

## Goal

1. **Correlation IDs.** One action, for example "Allow this program always",
   can be followed from the GUI log through the bridge log to the daemon's own
   log line, using IDs that carry no content.
2. **Support bundle.** The user can produce one bounded, redacted JSON file
   describing the GUI, the bridge and the daemon as the bridge sees them,
   including GUI lag. They preview its exact bytes and save it privately. They
   decide themselves whether and where to send it. **Nothing is ever uploaded
   automatically.**

## Non-goals

- **No upload, telemetry, crash reporting service or network code.** The
  Flatpak GUI has no network permission (`--share=network` absence is a
  documented invariant, `docs/RUNBOOK.md:180`), and this design keeps it so.
- **No collection of daemon or journal logs.** The service user and the
  sandboxed GUI cannot read them (see current state). The bundle tells the user
  how to add an excerpt by hand.
- **No connection rows, hosts, IPs, executable paths, rules or history events
  in the bundle** (OD3). Counts and states only.
- **No tracing framework change** (OpenTelemetry etc.) and no persistent trace
  store.
- **No second redactor.** C06's pipeline plus the analysis export's HMAC
  pseudonyms are the only redaction code.

## Current state (main `ff568a44`)

### Correlation

- **There are no correlation IDs.** Searching the crates for
  `correlation_id`, `trace_id` and `span_id` finds nothing.
- **Request IDs exist for reply routing.** Many client messages carry an
  optional `requestId`: 1–64 bytes of `[A-Za-z0-9-]`
  (`valid_request_id`, `crates/snitchwatch-bridge/src/ws_messages.rs:471-473`).
  The GUI builds them as `<prefix>-<pid>-<n>`
  (`crates/snitchwatch-kirigami/src/rule_commands.rs:26-36`;
  `analysis_export_controller.rs:151-157`). They are not logged as a join key.
- **Bridge-to-daemon commands have IDs.** `DaemonCommands` numbers every
  notification from `next_id` (`crates/snitchwatch-bridge/src/daemon_commands.rs:658-660`)
  and correlates the daemon's reply by that ID. The bridge logs the ID only for
  late or unknown replies (`daemon_commands.rs:525`, `:528`).
- **The daemon logs the same ID** for configuration, rule change and rule
  delete notifications (`vendor/opensnitch/daemon/ui/notifications.go:68`,
  `:123`, `:135`, vendored master). **Unverified** for the shipped v1.8.0.
- **AskRule carries no ID.** The proto `Connection` has none
  (`vendor/opensnitch/proto/ui.proto:130-145`). The bridge assigns `ask-<n>`
  row ids (`crates/snitchwatch-bridge/src/translator/connection.rs:31-33`).
  Daemon-decided events get `event-<unixnano>-<seq>` (`translator/connection.rs:14-21`),
  where `unixnano` is the daemon's own event time, a weak join key with the
  daemon log.

### Logs and diagnostics

- **Bridge log.** `tracing` to stderr, so the system unit's output goes to the
  system journal. WebSocket frame logging is hard-capped at info so the token
  can never be logged (`crates/snitchwatch-bridge-cli/src/logging.rs:1-26`).
  The bridge runs as the `snitchwatch` user with `ProtectSystem=strict`
  (`packaging/system/snitchwatch-system-bridge.service:20-21`, `:45`). It cannot
  read the journal or `/var/log/opensnitchd.log`.
- **GUI log.** stderr always. `gui.log` (0600, in the state directory) only
  when `SNITCHWATCH_LOG` is set
  (`crates/snitchwatch-kirigami/src/logging.rs:21-28`). The same frame cap
  applies.
- **Crash log.** `panic_hook.rs` writes to `paths::crash_log_path()`
  (`crates/snitchwatch-kirigami/src/paths.rs:57`). The Diagnostics page reads
  its tail (`crates/snitchwatch-kirigami/src/crash_log.rs:1-26`). Panic text
  can contain paths and attacker-influenced strings.
- **Health.** The O03 Status page shows transport, daemon, monitor, history and
  blocklist health read-only (plan `docs/superpowers/plans/2026-12-19-unified-status-page.md`).
  The diagnostic checks travel as `DiagnosticCheck { kind, status }`
  (`crates/snitchwatch-bridge/src/ws_messages/diagnostic_wire.rs:1-30`).
- **GUI lag.** The only signal is a `warn!` when the GUI's broadcast receiver
  lags, with a missed count (`crates/snitchwatch-kirigami/src/bridge_feed.rs:307-309`).
  There is no measurement of main-thread stalls. **A GUI-lag metric is new work.**

### Export precedent (the analysis export)

- **Bounded artifact.** `MAX_ARTIFACT_BYTES = 1 MiB`, and a capped writer that
  fails rather than truncating silently
  (`crates/snitchwatch-bridge/src/analysis_export/session.rs:17-56`).
- **Per-export HMAC pseudonyms** with a fresh key, so neither raw identities nor
  full digests are serialised (`analysis_export/redaction.rs:1-27`).
- **Explicit private save.** The save goes to a dedicated directory,
  `data_dir()/analysis-exports` (`crates/snitchwatch-kirigami/src/paths.rs:21-24`):
  - an `O_NOFOLLOW` 0600 create;
  - an ownership and mode check;
  - `fsync`;
  - a no-replace `renameat2`;
  - a directory `fsync`.

  (`crates/snitchwatch-kirigami/src/analysis_export/save.rs:45`, `:88-91`,
  `:111`, `:118`, `:127-136`, `:148`). `SavedArtifact` deliberately has no
  `Debug` or serialisation impl (`save.rs:18-22`).

## Threat model and privacy

### What a bundle could expose, and the rule for each

| Source | Risk | Rule |
|---|---|---|
| Versions, modes, capability list | Fingerprinting only | include |
| Health states, counters, timings | Low | include |
| Profile names and network ids | Location (see P07) | **HMAC pseudonyms** per bundle, or counts only (OD5) |
| Connection rows, hosts, IPs, paths | Browsing and activity history | **exclude** (OD3) |
| Bridge or GUI log messages | Anything formatted into a message | include only from the **structured log ring**, with allowlisted fields, every string through the C06 pipeline, and WARN and above only |
| Crash log tail | Paths, user strings in panic messages | the last 50 lines through the C06 pipeline and home-path rule; opt-in checkbox (OD4) |
| `gui.log` | Unbounded free text | **excluded by default**; opt-in, last 200 lines, redacted (OD4) |
| Handshake token, socket paths' secrets | Session takeover | **never**. A canary test asserts the token is absent |
| Environment variables | Secrets | **never**, apart from a fixed allowlist of names with values (`SNITCHWATCH_LOG` set or not, `QT_QPA_PLATFORM`, `XDG_CURRENT_DESKTOP`) |

### Who can ask

- **The GUI half** runs as the desktop user and can read only that user's GUI
  files.
- **The bridge half** is served to any authenticated session (any
  `snitchwatch-ui` member on the system bridge). It therefore contains only
  bridge-wide, non-per-connection facts. Nothing in it is more sensitive than
  what the Status page and live stream already show such a session (OD3 makes
  this true by excluding rows).

### Consent

There is no background collection beyond small in-memory counters and the log
ring. The bundle is built only when the user asks. They see the **exact bytes**
before anything is written, and the file goes only to a private directory.
There is no clipboard copy in v1 (OD6) and no upload ever.

## Proposed design

### Part A: correlation IDs

**A1. Format.**
- GUI-originated actions reuse their **`requestId`** as the correlation ID. It
  is already unique per GUI process and already on the wire.
- The GUI changes the shape to `<prefix>-<session>-<n>`, where `<session>` is
  a random 32-bit hex value chosen at GUI start. This drops the pid from wire
  IDs (OD7).
- For client messages that have no `requestId` (`ActivateProfile`,
  `SetFilteringPaused`, verdicts, …), `ws_server` assigns `b-<connection
  seq>-<n>` on receipt. No wire change is needed.

**A2. Bridge spans.**
- `ws_server` opens a `tracing` span `ws_request{corr, action}` around the
  handling of each client message. `action` is the message's static name.
- `DaemonCommands::send_*` records `notif = <id>` inside the current span when
  it assigns `next_id`, and also logs one INFO line, "daemon command sent",
  with `corr`, `notif` and the notification type.
- The correlated reply logs `notif`, `ok` and the elapsed milliseconds. The
  existing late or unknown warnings keep `id`.
- Prompt handling logs `row = ask-<n>` on arrival, on reply (with `corr` of the
  answering verdict) and on timeout.
- **No payload, path, host or rule name is added to any log line.**

**A3. Daemon join.** The daemon log line `[notification] change rule: <rule>
<id>` (`notifications.go:123`) carries the same `<id>` as the bridge's `notif`.
That is a manual join, honestly labelled "where the daemon logs it". Prompts
have no daemon-side ID. The bundle documents joining them by time and row.

**A4. GUI.** The GUI logs `corr` when it sends a request and when its reply
arrives, at DEBUG, through the existing logger. The GUI log is only on disk
with `SNITCHWATCH_LOG`.

### Part B: the structured log ring (bridge)

- **What it is.** A `tracing_subscriber::Layer` in the bridge that keeps the
  last **500** events at **WARN and above, plus the A2 command INFO lines**,
  in memory only.
- **What an entry holds:**
  - `atMs`, `level`, `target`;
  - the **callsite**: `Metadata::file()` and `line()`, which names the log
    statement without any runtime text;
  - `message`, **only for allowlisted callsites** (see below);
  - allowlisted fields: `corr`, `notif`, `row`, `ok`, `elapsedMs`, `missed`,
    `kind`, `error_kind`.
- **Why the message is not taken wholesale.** In `tracing`, `warn!("x {}", v)`
  records the `message` field as the formatted text, with `v` interpolated.
  The event carries no separate static template string. A layer that stored
  `message` would therefore capture whatever paths, hosts or rule names a call
  formats in. The rule is:
  - **By default the message text is dropped.** The entry is identified by
    callsite, plus allowlisted fields.
  - **A message is kept only for callsites on a fixed allowlist** of log
    statements that format no arguments, such as
    `warn!(id = reply.id, ok, "ignoring a late daemon reply")`
    (`daemon_commands.rs:525`). The allowlist is keyed by target, file and line
    pattern, and is pinned by a test that greps those callsites for `{`.
  - Even then, the text goes through `strip_display_hazards` and the C06
    `redact` pipeline.
- **Bounds.** Other fields are dropped. Each string value goes through
  `strip_display_hazards` and the C06 pipeline and is capped at 200 characters.
- **Placement.** The layer sits in `crates/snitchwatch-bridge-cli/src/logging.rs`,
  next to the existing frame cap, and does not change what reaches stderr.
- **No `Debug` formatting.** Fields recorded with `?value` are dropped unless
  allowlisted.

### Part C: GUI lag counters

These are new counters, in memory only:

- **Main-thread stall detector.** A 100 ms `QTimer` measures its own lateness.
  - Lateness of 250 ms or more counts as a stall.
  - Stalls go into the buckets 250–500 ms, 0.5–1 s, 1–2 s, 2–5 s and over 5 s.
  - The detector also keeps the maximum, a count since GUI start and a count in
    the last 10 minutes.
- **Feed lag.** The count of `RecvError::Lagged` events and the total missed
  messages (`bridge_feed.rs:307-309`).
- **Model update batches.** The count and maximum duration of connections-model
  updates over 50 ms. Implementation must find the hook in the model code. This
  is not yet located, so the counter is optional (OD8).

### Part D: the bundle

**Assembly.** The GUI builds the bundle. It asks the bridge for the bridge
section with a new request. It adds its own section. It runs the whole JSON
through a final allowlist and redaction pass, shows the preview, and saves on
request.

**Bridge request.** The capability string is **`supportBundleV1`**, added to
`advertised()` (`crates/snitchwatch-bridge/src/bridge_capabilities.rs:78-92`).

```json
{"action":"supportBundle","requestId":"sb-3f2a91c0-1"}
```

Reply:

```json
{"action":"supportBundle","requestId":"sb-3f2a91c0-1","outcome":"section",
 "section":{
   "bridge":{"version":"…","mode":"system","capabilities":["…"],"uptimeSecs":12345},
   "daemon":{"connected":true,"version":"1.8.0","policy":{…DaemonPolicy…},
             "monitor":{"configured":"ebpf","active":"proc","fallback":true},
             "checks":[{"kind":"daemon_reachable","status":"ok"}],
             "statistics":{…aggregate Ping counters, no events…},
             "lastPingAgoMs":900},
   "transport":{"guiSessions":2,"grpcPeerTrusted":true},
   "history":{"health":"ready","enabled":true,"retentionDays":30,"budgetMib":64,"gapRows24h":3},
   "profiles":{"count":3,"active":"p:7c1e…","auditPersistent":true,"transitions24h":4},
   "blocklists":{"subscriptions":2,"statuses":{"ok":1,"failed":1}},
   "commands":{"sent24h":17,"refused24h":1,"timedOut24h":0},
   "logRing":[{"atMs":…,"level":"WARN","target":"snitchwatch_bridge::daemon_commands",
               "message":"ignoring a late daemon reply","fields":{"notif":"41","ok":"true"}}],
   "redaction":{"rulesVersion":"redact-v1","redactions":0}
 }}
```

- The section is at most **256 KiB**, and the log ring is cut first (oldest
  first) to fit.
- The reply must arrive within 5 s. A section the bridge cannot build in time
  yields `outcome: "unavailable"`.
- Every value comes from state the bridge already holds. **There is no new
  daemon call.**

**GUI section:** app version; Qt and KF6 versions; Flatpak or native; desktop;
the allowlisted settings keys (names and values for booleans and enums only);
the Part C lag counters; the transport link state history (the last 20
transitions with times); the crash log tail and `gui.log` tail if opted in.

**Envelope:**

```json
{"format":"snitchwatch-support-bundle","version":1,"createdMs":…,
 "notice":"Redacted support information. Review before sharing. Contains no connection history.",
 "redaction":{"rulesVersion":"redact-v1","pseudonymKey":"per-bundle, not included","counts":{…}},
 "gui":{…},"bridge":{…}|{"unavailable":"notConnected|bridgeTooOld|timeout|failed"},
 "omitted":["daemon log (not readable by Snitchwatch; see notice)"],
 "howToAddDaemonLog":"journalctl -u opensnitch --since … | less  (review before attaching)"}
```

**Bounds.** The whole artifact is at most **1 MiB**, reusing
`MAX_ARTIFACT_BYTES` and the capped-writer behaviour: overflow is an error
before preview, never a silent truncation. Each section has its own cap and an
explicit `truncated` marker.

**Redaction pipeline:**
1. Each producer emits only allowlisted keys. A **source-shape guard test**
   pins the key set, like `analysis_export/snapshot_tests.rs:345`.
2. Every free-text string runs through `snitchwatch_bridge::redact` (C06: URL
   credentials, flag values, assignments, header values, token shapes and home
   paths).
3. Profile and network identifiers are replaced by `analysis_export::redaction`
   pseudonyms with a fresh per-bundle key (`fresh_key`, `redaction.rs:11-13`),
   so two bundles cannot be linked by label. Only `fresh_key` is `pub` today.
   `digest`, `Redactor` and `register` are `pub(super)` (`redaction.rs:17`,
   `:34`, `:65`). O04-3 therefore needs a small visibility change, or a
   `pub fn label(key, domain, bytes)` wrapper. Either way the `snitchwatch-
   redaction-v1` context string stays the same.
4. A final pass asserts that no string contains the handshake token. The GUI
   holds the token, so it can check exactly. On failure it refuses to build the
   bundle.

**Preview and save.**
- A sheet modelled on `AnalysisExportSheet.qml` shows the exact plain-text
  JSON, read-only and selectable, with section sizes and the redaction count.
- **Save** writes through `save_artifact` (`save.rs:45`) to
  `data_dir()/support-bundles`, a new `paths::support_bundles_dir()` next to
  `analysis_exports_dir()` (`paths.rs:21-24`): 0600, no-replace, `fsync`ed.
- The sheet shows the saved path and an "Open folder" action.
- There is no upload button, no mail link and no clipboard copy in v1 (OD6).

### Failure and unavailable states

| Situation | Bundle | GUI |
|---|---|---|
| Bridge not connected | GUI section only, `bridge.unavailable: "notConnected"` | Preview notes it |
| Bridge without `supportBundleV1` | `bridgeTooOld`, and the GUI includes the capability list it saw | as above |
| Bridge reply over 5 s | `timeout` | as above |
| Over the 1 MiB cap | not built | "The bundle is too large; turn off the log tails and retry" |
| Token canary found | not built | "Could not build a safe bundle" with a log line naming the section only |
| Save fails | nothing published (`SaveError`, static) | the existing save error texts |

## Alternatives rejected

| Alternative | Why rejected |
|---|---|
| Automatic or one-click upload | Owner rule ("no automatic upload"), no network permission in the Flatpak, and a privacy-first product |
| Tarball of raw logs and journal | Unbounded and unreviewable, it needs privileges Snitchwatch lacks, and it would contain every host and path |
| The bridge writes the bundle to disk | `/var/lib/snitchwatch` is 0700 and owned by the service user, so the desktop user could not retrieve it |
| A new `correlationId` field on every message | `requestId` already exists, is validated and is unique per process. Server-assigned IDs cover the rest without a wire change |
| OpenTelemetry trace context | A heavy dependency and a collector model for a desktop app. Plain span fields give the same manual join |
| Capturing formatted log messages | Format arguments carry paths and hosts. `tracing` interpolates them into `message`, so the ring keeps the callsite and allowlisted fields, and message text only for allowlisted no-argument callsites |
| Including connection rows pseudonymised (as the analysis export does) | Duplicates the analysis export. A support bundle should not need activity data. The user can attach an analysis export separately |
| A separate redactor for the bundle | Two scrubbers drift. C06's pipeline is the single source |

## Test plan

**Doubles.** `tests/mock_opensnitchd` drives the daemon side:
`spawn_loader_responder` answers `CHANGE_RULE`
(`tests/mock_opensnitchd/src/loader.rs:274`), and `ask_rule` and
`ping_with_stats` supply prompts and events (`tests/mock_opensnitchd/src/lib.rs:285`,
`:210`). Tracing capture uses a buffer subscriber
(`crates/snitchwatch-bridge-cli/src/storage_tests.rs:526-529`). Saving uses
the save-test patterns (`crates/snitchwatch-kirigami/src/analysis_export/save_tests.rs`).
There is no live daemon or journal.

1. **Correlation join** (protocol test with an isolated `XDG_RUNTIME_DIR`). Send
   a rule change over WS with `requestId: "t-abc-1"`. In the captured bridge
   log:
   - one span with `corr=t-abc-1`;
   - "daemon command sent" with `notif=N`;
   - the reply line with the same `notif`.

   The mock received a notification with id `N`.
2. **Server-assigned IDs.** `ActivateProfile` without a `requestId` gets a
   `b-…` corr in the log, unique across two connections.
3. **No content in logs.** A canary host, path and rule name in the scenario
   never appear in captured log output (WARN and above, and the command INFO
   lines).
4. **Log ring.** Bounds (501 entries leave 500), the field allowlist, the
   200-character cap, redaction of a canary token in an allowlisted field, and
   `?Debug` fields dropped. **A callsite that formats an argument**
   (`warn!("failed for {}", "/home/CANARYUSER/x")`) yields an entry with its
   callsite and **no message text**, and the canary is absent. An allowlisted
   no-argument callsite keeps its message.
5. **Bundle redaction canaries.** Seed the token, `ARGSECRETCANARY`, a home
   path with a username, `ENVCANARY`, a profile name and a network id. Assert
   that none appears verbatim in the artifact, that pseudonyms differ between
   two bundles, and that the token check refuses a planted token.
6. **Shape guard.** The serialised key set equals a pinned list. A new key fails
   until it is reviewed, as with `snapshot_tests.rs:345`.
7. **Bounds.** A 1 MiB overflow fails before preview, per-section truncation
   markers appear, and the bridge section stays under 256 KiB with a full ring.
8. **Unavailable states.** No bridge, an old bridge (capability absent) and a
   timeout (paused tokio time).
9. **Save.** 0600, no-replace, the directory checks and `Durability`
   reporting, reusing `save_tests.rs` cases with the new directory.
10. **Lag counters.** Unit-test the bucket logic with injected timestamps.
    Separately, a headless QML smoke test that blocks the main thread for
    600 ms records one stall in the 0.5–1 s bucket. That test is exploratory
    under `QT_QPA_PLATFORM=offscreen` (CLAUDE.md).
11. **No network.** A packaging-shape check that the Flatpak manifest still
    lacks `--share=network`. That check probably already exists, and the
    implementation should confirm before adding one.

## Risks

- **Redaction gaps** in free text (crash lines, log fields). Mitigations:
  message text only from allowlisted no-argument callsites, allowlisted fields, the C06 pipeline, an exact preview
  and user review.
- **The daemon log join** depends on the daemon logging notification IDs, which
  is verified in the vendored master and unverified in v1.8.0. The bundle says
  "where available".
- **Log volume.** The A2 INFO line per daemon command adds journal lines.
  Commands are user-driven or profile-driven and rare, but blocklist refreshes
  can send many. OD9 covers rate-limiting or using DEBUG for bulk paths.
- **Ring memory** is at most 500 × ~1 KiB. That is negligible.
- **The stall detector itself** costs one 100 ms timer. Negligible, but it
  must not keep a suspended laptop awake (stop the timer while the window is
  hidden?). That is an implementation detail to verify.
- **Merge order.** It depends on C06-1 (redactor) and touches
  `bridge_capabilities.rs` and `ws_messages.rs` like C06, P07 and H03.

## Phased PR breakdown

| PR | Scope | Files | Conflict hotspots |
|---|---|---|---|
| O04-1 | Correlation: GUI request-id shape, `ws_request` span, server-assigned IDs, `notif` logging, prompt row logging | `crates/snitchwatch-kirigami/src/rule_commands.rs` (and the other `request_id` helpers, `analysis_export_controller.rs:151`, `rules_io_controller.rs:153`); `crates/snitchwatch-bridge/src/ws_server.rs`; `daemon_commands.rs` (around `:658`, reply handling around `:480-530`); `grpc_server.rs` (prompt path) | `ws_server.rs` and `grpc_server.rs` are shared with C06-2 and P07-1 |
| O04-2 | Bridge log ring layer | `crates/snitchwatch-bridge-cli/src/logging.rs` and its tests; a small ring module in `snitchwatch-bridge` | `logging.rs` |
| O04-3 | `supportBundleV1` bridge section (needs C06-1's `redact` merged) | new `crates/snitchwatch-bridge/src/support_bundle/{mod,section}.rs`; new `ws_messages/support_bundle_wire.rs`; `ws_messages.rs`; `bridge_capabilities.rs` and its test; protocol test | the capability list and `ws_messages.rs` enums |
| O04-4 | GUI lag counters | new `crates/snitchwatch-kirigami/src/gui_lag.rs`; `bridge_feed.rs` (`:307`); a timer hook in application start-up | `bridge_feed.rs` |
| O04-5 | GUI bundle assembly, preview sheet, save, Diagnostics/Status entry point | new `src/support_bundle_controller.rs`; new `qml/SupportBundleSheet.qml`; `paths.rs`; `qml/DiagnosticsPage.qml` or `StatusPage.qml`; generalise `save_artifact`'s directory use (no behaviour change) | `StatusPage.qml` (#476), `paths.rs` |

O04-2, O04-3 and O04-5 handle secrets and filesystem writes, so they get the
Codex second review on top of the adversarial review.

## Owner decisions

| # | Decision | Recommendation |
|---|---|---|
| OD1 | Correlation ID source | **Reuse `requestId`**, with server-assigned `b-…` IDs where absent. No new wire field |
| OD2 | Include the bridge log ring | **Yes**: WARN and above plus command INFO lines, 500 entries, callsite plus allowlisted fields; message text only for allowlisted no-argument callsites |
| OD3 | Connection, host or path data in the bundle | **None.** Point users to the analysis export if activity data is needed |
| OD4 | Crash log and `gui.log` tails | **Crash tail: an opt-in checkbox, default on, last 50 lines, redacted. `gui.log`: opt-in, default off, last 200 lines, redacted** |
| OD5 | Profile and network names | **Pseudonymise per bundle** (HMAC, fresh key) |
| OD6 | Clipboard copy of the bundle | **No in v1.** Save only, so the user handles a file they can inspect again |
| OD7 | Drop the pid from GUI request IDs | **Yes**, replaced by a random session value. The pid adds nothing and leaks a little |
| OD8 | Model update timing counter | **Optional**, only if a clean hook exists. Stalls and feed lag are the required pair |
| OD9 | Logging of bulk daemon commands | **INFO for single commands, one summary line per bulk batch** (blocklist refresh) |
| OD10 | Daemon log collection | **Not collected.** The bundle carries instructions for a manual, reviewed excerpt |
