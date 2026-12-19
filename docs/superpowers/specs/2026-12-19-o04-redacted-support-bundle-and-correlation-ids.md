# O04: redacted support bundle and correlation IDs

Status: **Proposed design. Docs only, and no code is authorised by this
document.** Implementation needs its own plan and the owner's answers to the
[owner decisions](#owner-decisions).
**O04-1 (correlation ids, Part A) is implemented**; plan in
[2026-12-19-o04-1-correlation-ids.md](../plans/2026-12-19-o04-1-correlation-ids.md).
O04-2 to O04-5 are still proposed.
Baseline: main `ff568a44` (2026-12-19). Vendored daemon reference:
`vendor/opensnitch` at `a1353848`. The shipped daemon is the v1.8.0 RPM.
Roadmap item: **O04** ("Correlation IDs and redacted support bundle including
GUI lag", [roadmap](2026-10-24-competitive-feature-roadmap.md) line 197;
dependency "export allowlist and diagnostic event schema").
**Depends on C06's redaction pipeline**
([C06 design](2026-12-19-c06-process-tree-and-args.md),
`snitchwatch_bridge::redact`, PR C06-1): its `redact_text(line, owner_home)`
entry point, which is the one for free text with no argv. It builds on O03's Status page (#476)
and on the analysis export's preview-and-save flow. Its `profiles.auditPersistent`
and `transitions24h` keys exist only if
[P07](2026-12-19-p07-profile-transition-audit-log.md) is merged (see the bridge
section below).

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
  in the structured sections** (OD3). Counts and states only. The two optional
  log tails (OD4, default off) are free text and **can** contain hosts, IPs and
  paths. The notice and the preview say so plainly.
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
| Bridge log messages | Anything formatted into a message | only events a callsite has **explicitly marked ring-eligible** (Part B), allowlisted fields, no free text. The field shape filter is a second line of defence, not a proof (Part B) |
| Crash log tail | Paths, hosts and user strings in panic messages | **opt-in, default off** (OD4). When on: the last 50 lines, each through C06's `redact_text(line, Some(home))` (URL credentials, `key=value` secrets, headers, token shapes and the user's home path), which removes secrets and the user's home path, **not hosts, IPs or other paths** |
| `gui.log` | Unbounded free text, hosts, IPs, paths | **opt-in, default off**, last 200 lines, same limits as the crash tail (OD4) |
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
- A GUI-originated action uses its **`requestId` as the correlation ID, but
  only when `valid_request_id` holds for it** (`ws_messages.rs:471`: 1 to 64
  bytes of `[A-Za-z0-9-]`; the decoder treats anything else as absent). A
  missing or invalid `requestId` gets a bridge-assigned ID, below. So `corr`
  is always a short, plain value that is safe to log.
- The GUI changes the shape to `<prefix>-<session>-<n>`, where `<session>` is
  a random 32-bit hex value chosen at GUI start. This drops the pid from wire
  IDs (OD7).
- For client messages that have no valid `requestId` (`ActivateProfile`,
  `SetFilteringPaused`, verdicts, …), `ws_server` assigns `b-<conn>-<n>` on
  receipt. No wire change is needed. **There is no per-connection sequence
  today**: `handle_socket` (`ws_server.rs:254`) receives only the socket, the
  state and the peer uid. O04-1 adds one `AtomicU64` connection counter in the
  accept path (`conn`) and a plain per-connection message counter in the
  receive loop (`n`).
- `ws_server` finds the client's `requestId` through a new accessor,
  `ClientMessage::request_id(&self) -> Option<&str>`, whose `match` has **no
  wildcard arm**, so a new variant does not compile until it says whether it
  carries one.
- **`corr` is a log-join hint, not an identity.** A client chooses its own
  `requestId`, so it can reuse another session's value or a predictable one,
  and it can put any 64 characters of `[A-Za-z0-9-]` in it. Nothing may use
  `corr` for an access or routing decision, and the bridge's lines also carry
  the connection's number (`conn`), so two sessions that choose the same ID
  stay distinguishable.

**A2. Carrying `corr` to the daemon command.** A tracing span entered in
`ws_server` does **not** reach the place where the notification ID is
assigned, so the design does not rely on spans crossing anything:
- `ws_server` queues each message on the `handles.inbound` mpsc
  (`ws_server.rs:428-433`) and moves on.
- The consumer is the loop in `crates/snitchwatch-bridge-cli/src/lib.rs`
  (the channel at `:252`, the `try_route` chain at `:562-578`), which hands the
  message to workers and spawned tasks.
- `next_id` is assigned later still, and in exactly one place:
  `dispatch_via_checked` (`daemon_commands.rs:597`, `:658-659`). Every public
  sender funnels into it: `send` (`:566`), `send_blocklist`
  (`daemon_commands/blocklist_command.rs:169`), `send_leftover_delete` (`:180`),
  `send_curated` (`daemon_commands/curated_command.rs:192`),
  `send_curated_toggle` (`:257`, which calls it directly at `:277`), the
  `send_curated_guarded*` family (`:203`, `:219`, `:244`, through
  `send_curated_guarded_as` at `:227`, which calls it at `:234`) and
  `send_profile` (`daemon_commands/profile_command.rs:104`).

So `corr` travels **as data**:
1. **Stamp at the channel.** `ws_server` computes `corr` (A1) and queues it
   with the message. Two options, for the plan to choose:
   - *(a) An envelope* `Inbound { corr, message }` as the channel's item type.
     One place stamps it, no message variant changes, and a new variant cannot
     forget it. Recommended. **Cost, all mechanical:**
     - `WsHandles.inbound`'s type (`ws_server.rs:51`) and its construction at
       `bridge-cli/src/lib.rs:382`;
     - `serve_with_blocklists` (`ws_server.rs:735-760`, whose consumer at `:759`
       must unwrap it);
     - the six `inbound: inbound_tx` constructions in `ws_server/tests.rs`
       (`:18`, `:49`, `:183`, `:512`, `:555`, `:622`) **and** the assignment
       `handles.inbound = inbound_tx` at `:1128`;
     - `RunningBridge.inbound_tx` (`bridge-cli/src/running.rs:33`, built at
       `lib.rs:738`), which tests and the `live_rule_change` example send
       through: 45 use sites besides declarations, in 19 files under
       `crates/snitchwatch-bridge-cli` and `tests/`, nearly all
       `.inbound_tx.send(msg)`. An `Inbound::local(msg)` constructor (corr
       `b-local-<n>`) keeps each of them a one-line change. The Kirigami crate's
       own `inbound_tx` (`bridge_runtime.rs:29`) is a different channel and does
       not change.
   - *(b) A `#[serde(skip)] corr` field* stamped like `SetFilteringPaused`'s
     `sender_uid` (`ws_messages.rs:692-696`), on every variant that can lead to
     a daemon command. No channel change, but it touches every such variant
     and is easy to forget on a new one.
2. **Enter in the consumer.** The loop at `lib.rs:562-578` opens
   `info_span!("ws_request", corr, action)` and instruments the routing of
   that message. That only covers log lines emitted synchronously during
   routing. Spawned tasks must be `.instrument`ed or log `corr` as an explicit
   field.
3. **Pass it explicitly, and make the compiler enforce it.** The `try_route`
   handlers receive `corr` as an argument (`try_route(msg, &Corr)`). **`corr:
   &Corr` is a required parameter of `dispatch_via_checked` and of every public
   sender listed above. There is no default and no thin wrapper that keeps the
   old signature**, so a send site that forgets it does not compile. A caller
   that has no client `corr` passes `Corr::internal(kind)` (item 4)
   **explicitly**. When `dispatch_via_checked` assigns `next_id` it logs one
   INFO line, "daemon command sent", with **explicit** `corr`, `notif` and the
   notification type. It does not read `Span::current()`. The in-flight entry
   keeps `corr`, so the reply line can name it too.

   **The send sites to change**, each sorted by what it has:
   - *From a client message (pass its `corr`):* in `snitchwatch-bridge-cli`,
     `rule_commands.rs:244` (through `send`, `:283-288`), `:270` (a spawned
     task), `:288`, `:319` (`send_managed_toggle`) and `:320`
     (`send_curated_toggle`), `rule_commands/steps.rs:25`, `rule_effect.rs:31`
     and `rules_import/apply.rs:264` (a spawned task). In `snitchwatch-bridge`,
     the curated manager, entered from `try_route` (`curated/manager.rs:195`):
     `manager.rs:518` (`send_curated_guarded`), `:520` and `:688`
     (`send_curated`), `curated/manager_intent.rs:436` (`send_managed_toggle`,
     which calls `send_curated_toggle` at `:460`), `:524` (guarded) and `:556`
     (the undo toggle), and `curated/manager_upgrade.rs:75` (guarded replace) and
     `:77` (`send_curated`).
   - *Started by the bridge (pass `Corr::internal(...)`):*
     `profiles/enforcer.rs:165` (`send_profile`), `blocklists/daemon_sink.rs:222`
     (`send_blocklist`), `blocklists/leftover.rs:129` (`send_leftover_delete`)
     and `curated/manager_orphans.rs:166` (guarded delete). The plan sorts each
     curated site above by its entry point: a call made from a startup or timer
     path takes an internal tag, not a client `corr`.
   - *Tests:* a required parameter changes the test callers too, for example
     `daemon_commands/version_gate.rs:124` and `:151` (inside the `#[cfg(test)]`
     module that starts at `:86`), `daemon_commands/send_policy_tests.rs`,
     `curated_command.rs:451`, `:467` and `:702`, and the `send_leftover_delete`
     calls in `blocklist_command.rs:337-430`. They pass `Corr::internal("test")`.
4. **Commands the bridge starts itself** (profile enforcement, blocklist
   refresh, leftover delete, the curated orphan clean-up) have no client `corr`.
   They get an internal tag `i-<kind>-<n>`, where `kind` is a static name such
   as `enforce`, `blocklist`, `leftover` or `orphan`.
5. The correlated reply logs `corr`, `notif`, `ok` and the elapsed
   milliseconds. The existing late or unknown warnings keep `id`.
6. Prompt handling logs `row = ask-<n>` on arrival, on reply (with the `corr`
   of the answering verdict) and on timeout.
7. **No payload, path, host or rule name is added to any log line.**

**A3. Daemon join.** The daemon log line `[notification] change rule: <rule>
<id>` (`notifications.go:123`) carries the same `<id>` as the bridge's `notif`.
That is a manual join, honestly labelled "where the daemon logs it". Prompts
have no daemon-side ID. The bundle documents joining them by time and row.

**A4. GUI.** The GUI logs `corr` when it sends a request and when its reply
arrives, at DEBUG, through the existing logger. The GUI log is only on disk
with `SNITCHWATCH_LOG`.

### Part B: the structured log ring (bridge)

- **What it is.** A `tracing_subscriber::Layer` in the bridge that keeps the
  last **500** events in memory only. An event enters the ring **only if its
  callsite marks it ring-eligible** with a static field, for example
  `warn!(ring = true, notif = reply.id, ok, "ignoring a late daemon reply")`.
  An unmarked event is never stored, whatever its level or target. The marked
  set is the A2 command INFO lines plus a short reviewed list of WARN and
  ERROR callsites. The `ring` field itself is not stored.
- **What an entry holds:**
  - `atMs`, `level`, `target`;
  - the **callsite**: `Metadata::file()` and `line()`, which names the log
    statement without any runtime text;
  - `message`, which is a **literal** by rule (see below);
  - allowlisted fields: `corr`, `conn`, `notif`, `row`, `ok`, `elapsedMs`,
    `missed`, `kind`, `error_kind`.
- **Field values: literal or enum only for `kind` and `error_kind`.** The
  fields `kind` and `error_kind` hold text, so at a marked callsite their value
  must be a **string literal, or a call of the sealed trait method
  `RingStr::ring_str(&self) -> &'static str`** (implemented only in the logging
  module, for the reviewed enums, so its result is always a static name; an
  `as_str()` on any other type is **not** accepted, because the guard cannot
  prove where its text comes from). A value computed from a path, a host, a rule name, an error
  message or any other runtime text is refused by review and by the guard
  below. The other allowlisted fields are numbers and bools (`notif`, `ok`,
  `elapsedMs`, `missed`), or IDs the bridge builds itself (`conn`, `row`) or
  validates (`corr`, from A1). Fields recorded with `?value` or `%value` are
  dropped.
- **The shape filter is a second line of defence, not the rule.** At record
  time a field value is kept only if it is a number, a bool, or a string
  matching `[A-Za-z0-9_-]{1,64}`; anything else is dropped, not redacted and
  kept. That excludes **paths and dotted host names** (`/home/x`,
  `example.org`). It does **not** exclude a single-label host, a user name or a
  rule name (`alice`, `deny-telemetry`), which match the shape. `corr` is
  client-chosen (A1) and can hold any 64 characters of that alphabet. So the
  guarantee comes from the callsite rule above, and the shape filter only
  limits the damage of a mistake.
- **Why the message is a literal.** In `tracing`, `warn!("x {}", v)` records
  the `message` field as the formatted text, with `v` interpolated, so a layer
  that stored every message would capture whatever paths, hosts or rule names a
  call formats in. A marked callsite must therefore have a literal message
  that formats no arguments.
- **The guard is syntax-aware.** `rustfmt` splits a `warn!` over several lines,
  so a line-based grep cannot see a whole callsite. The guard test parses the
  sources of the crates that hold marked callsites with `syn` (a dev-dependency;
  O04-2 checks whether it is already in `Cargo.lock` through another crate),
  finds every `tracing` macro whose arguments contain `ring = true`, and fails
  when: the message is not a string literal or contains `{`; a field name is
  outside the allowlist; a field uses the `?` or `%` sigil; or `kind` or
  `error_kind` is anything but a literal or a `.ring_str()` call; or **a `ring`
  token appears anywhere the guard cannot attribute to a parsed `tracing`
  macro**, notably inside a `macro_rules!` body or another macro's token
  stream it does not expand. Such a marker is a failure, not a skip. Adding
  the marker to a callsite is the review point.
- **Bounds.** The message is cut at 200 characters and passes through
  C06's `redact_text(message, None)` (which includes `strip_display_hazards`
  per word) as a second line of defence. The bridge does not know a user's home,
  so `owner_home` is `None` and the shape rule hides any `/home/<x>`.
- **Placement.** The layer sits in `crates/snitchwatch-bridge-cli/src/logging.rs`,
  next to the existing frame cap, and does not change what reaches stderr.
- **The ring handle's path to the bundle handler.** A **process-wide**
  `LogRing`: a `OnceLock<LogRing>` in the ring module of `snitchwatch-bridge`,
  read through `LogRing::global()`. `logging::init` (`logging.rs:12`, called
  from `run_bridge`, `main.rs:91`, before either `run_system` or
  `run_with_options`) builds the layer on it. The support-bundle router takes
  it where it is built, in `run_with_incoming` (`lib.rs:229`), which **both**
  flavours reach: the system bridge through `run_system` (`lib.rs:183`, calling
  it at `:185`) and the user and dev bridges through `run_user_unix` and
  `run_dev_tcp` (`:139`, `:169`). It is **not** a new `RunOptions` field:
  `RunOptions` (`storage.rs:120`) is built as a struct literal in about 30
  places (`main.rs:103`, `run_system` at `lib.rs:191`, and tests), and
  `run_system` is pinned by source-text tests (`lib_tests.rs:644`,
  `tests/blocklist_wiring.rs:460`). A test that needs an isolated ring builds a
  `LogRing::new()` and passes it to the router's constructor. A process with no
  `init` (the in-process tests) has an empty global ring.
- **Existing callsites** such as `daemon_commands.rs:525` use field names
  outside the allowlist (`id`). Marking them means renaming the field to
  `notif`, which is part of O04-2.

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
- The reply goes to the asking connection only, through its `ReplyTo`
  (`ws_messages/reply_to.rs:10`, stamped in `stamp_reply`, `ws_server.rs:656`),
  never the broadcast.
- **It never runs on the inbound loop.** That loop (`lib.rs:562-`) also carries
  prompt verdicts (`upstream::apply`, `VerdictApplied` at `:698`), and with
  `DefaultAction: allow` a loop held up by a slow section lets prompts through
  unanswered. `supportBundle` gets its own router, `support_bundle.try_route(msg)`,
  in the `try_route` chain (`lib.rs:562-579`), placed next to the other routers
  and, like `RuleCommands::try_route` (`snitchwatch-bridge-cli/src/rule_commands.rs:183`,
  "Never waits"), returning at once after `tokio::spawn`ing one task per
  request. It is **not** routed through `is_profile_message` or any inline
  branch. It lives in the `snitchwatch-bridge` crate, beside `ReplyTo`'s
  crate-private slot reservation.
- **A 5 s timer on the whole build.** The task wraps the section build in
  `tokio::time::timeout(5 s)`. **Every wait inside it is under that timer**: the
  history count (the reader registry, `spawn_blocking`), the log ring snapshot
  and the command counters. A section that is not built in time yields
  `outcome: "unavailable"`. A `spawn_blocking` job cannot be cancelled, so the
  in-flight guard (next item) is **moved into the blocking closure** and is
  released when the job really ends, not when the timer fires; otherwise a
  flood of requests against a slow database would pile up blocking jobs.
- **In-flight cap, per connection and per uid.** At most **one** `supportBundle`
  request per connection and **two per peer uid**. A further request gets
  `outcome: "busy"`. The cap is per uid and **not bridge-wide**, so one
  `snitchwatch-ui` member cannot use up a shared allowance and make everyone
  else's request `busy`. `SupportBundle` gains a `#[serde(skip)] sender_uid:
  Option<u32>` stamped in `stamp_sender` (`ws_server.rs:702`), and a `reply`
  field stamped in `stamp_reply` (`ws_server.rs:656`). A message whose peer uid
  is `None` (no `SO_PEERCRED`, the dev TCP path) counts in **one shared
  bucket**, so an unknown peer is limited, not exempt. The per-connection count
  is a new **`bundle_in_flight: Arc<AtomicUsize>`** that `ReplyTo` carries
  beside `stalled` (`reply_to.rs:10-13`), separate from P07's `audit_in_flight`.
  The router reserves the reply slot first with `try_reserve_slot`
  (`reply_to.rs:43`; precedent `ws_server/history_control.rs:216`). **With no
  slot the request is dropped and gets no reply**: the router runs in the
  bridge-cli consumer and cannot end the connection's loop.
  The per-uid counts live in a small map in the router whose entries are
  removed when they return to zero. `requestId` is client-chosen (A1), so the
  caps, not the ID, are what bound the work.
- **Where the values come from.** Most come from state the bridge already
  holds: version, mode, capabilities, daemon policy, monitor, checks,
  statistics and transport. Some do not:
  - `history.gapRows24h` needs a count query through the history reader
    registry, which takes a reader slot (bounded). It runs in `spawn_blocking`
    under the 5 s timer above. It is `null` when history is off or no slot is
    free.
  - `commands.sent24h`, `refused24h` and `timedOut24h` are **new counters** in
    `DaemonCommands` (O04-1).
  - `profiles.auditPersistent` and `transitions24h` exist only once P07 is
    merged. Without it the keys are absent, and the shape guard pins both
    variants.
  - `logRing` is new (Part B).

  There is **no new daemon call**.
- **Debug is a fixed string.** `ClientMessage`'s `Debug` falls back to
  `redacted_message_debug`, which prints the whole serialised payload
  (`ws_messages.rs:807-866`), and the section carries the log ring. The new
  variants get explicit arms, `ClientMessage(SupportBundle)` and
  `ServerMessage(SupportBundle)`, so a stray `{:?}` cannot print it.

**GUI section:** app version; Qt and KF6 versions; Flatpak or native; desktop;
the allowlisted settings keys (names and values for booleans and enums only);
the Part C lag counters; the transport link state history (the last 20
transitions with times); the crash log tail and `gui.log` tail if opted in.

**Envelope:**

```json
{"format":"snitchwatch-support-bundle","version":1,"createdMs":…,
 "notice":"Redacted support information. Review before sharing. Contains no connection history. Optional log tails, if included, can contain host names, IP addresses and file paths.",
 "tailsIncluded":[],
 "redaction":{"rulesVersion":"redact-v1","pseudonymKey":"per-bundle, not included","counts":{…}},
 "gui":{…},"bridge":{…}|{"unavailable":"notConnected|bridgeTooOld|timeout|busy|failed"},
 "omitted":["daemon log (not readable by Snitchwatch; see notice)"],
 "howToAddDaemonLog":"Not included. A daemon log lists the hosts, IP addresses and programs of your connections, and Snitchwatch cannot redact it. Add an excerpt only if you must: read it and cut anything private first (journalctl -u opensnitch --since '1 hour ago' | less)."}
```

**Bounds.** The whole artifact is at most **1 MiB**, reusing
`MAX_ARTIFACT_BYTES` and the capped-writer behaviour: overflow is an error
before preview, never a silent truncation. Each section has its own cap and an
explicit `truncated` marker.

**Redaction pipeline:**
1. Each producer emits only allowlisted keys. A **source-shape guard test**
   pins the key set, like `analysis_export/snapshot_tests.rs:345`.
2. Every free-text string runs through C06's `snitchwatch_bridge::redact::redact_text(line,
   owner_home)` (URL credentials, flag values, assignments, header values,
   token shapes and home paths; no per-program table, because a log line has
   no argv). The GUI half passes `Some($HOME)`, the bridge half `None`.
3. Profile and network identifiers are replaced by `analysis_export::redaction`
   pseudonyms with a fresh per-bundle key (`fresh_key`, `redaction.rs:11-13`),
   so two bundles cannot be linked by label. Only `fresh_key` is `pub` today.
   `digest`, `Redactor` and `register` are `pub(super)` (`redaction.rs:17`,
   `:34`, `:65`). O04-3 therefore needs a small visibility change, or a
   `pub fn label(key, domain, bytes)` wrapper.
   - **The context string is the export's and stays untouched.** `digest`
     mixes in `b"snitchwatch-cache-summary\0redaction-v1"` (`redaction.rs:19`).
     Changing it would change every analysis export digest.
   - **The bundle uses its own domains**, through the `domain` argument that
     `digest` already takes (`redaction.rs:17`): for example
     `b"bundle-profile"` and `b"bundle-network"`. A bundle pseudonym can then
     never equal an export pseudonym for the same input, even if a key were
     reused.
4. A final pass asserts that no string contains the handshake token. The GUI
   holds the token, so it can check exactly. On failure it refuses to build the
   bundle.

**Preview and save.**
- A sheet modelled on `AnalysisExportSheet.qml` shows the exact plain-text
  JSON, read-only and selectable, with section sizes and the redaction count.
  When a log tail is on, it shows a plain warning line: "This includes log text
  that may contain host names, addresses and file paths." A second line says
  that a daemon log excerpt added by hand is not redacted either.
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
| Bridge answers `busy` (the per-connection or per-uid cap) | `busy` | "Another support bundle is being built, try again in a moment" |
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
| Capturing formatted log messages | Format arguments carry paths and hosts. `tracing` interpolates them into `message`, so the ring keeps the callsite and allowlisted fields, and message text only from callsites marked ring-eligible, whose messages are literals |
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

1. **Correlation join** (an isolated `XDG_RUNTIME_DIR`). This test **cannot use
   `serve_with_blocklists`**: its consumer (`ws_server.rs:759`) only calls the
   blocklist worker's `try_route`, so a rule change sent there never reaches
   `DaemonCommands`. It needs the bridge-cli orchestrator (`run_with_options`,
   `lib.rs:100`, as the tests in `crates/snitchwatch-bridge-cli/tests/` do)
   with the mock daemon. Send a rule change over WS with `requestId:
   "t-abc-1"`. In the captured bridge log, assert **explicit fields**, not
   span nesting:
   - the "daemon command sent" line has `corr=t-abc-1`, `notif=N` and a `conn`;
   - the reply line has the same `corr` and `notif`.

   The mock received a notification with id `N`. A second case: a request
   whose `requestId` is **invalid** (65 characters, or one with a space) gets a
   `b-…` corr, and the invalid text appears in no log line. A third case: a profile
   enforcement command carries an `i-enforce-…` tag, and a command sent from a
   spawned task (a rules import) still carries its `corr`.
2. **Server-assigned IDs.** `ActivateProfile` without a `requestId` gets a
   `b-…` corr in the log, unique across two connections (they get different
   `conn` values from the new accept-path counter). `ClientMessage::request_id`
   has no wildcard arm: a compile-time check, no test needed.
3. **No content in logs.** A canary host, path and rule name in the scenario
   never appear in captured log output (the command INFO lines and every
   ring-marked callsite).
4. **Log ring.** Bounds (501 entries leave 500), the field allowlist, the
   200-character cap and `?Debug` fields dropped. **Field shape:** a string
   field such as `/home/CANARYUSER/x` or `canary.example.invalid` is dropped,
   while `b-3-1` and a number are kept. **Marking:** an **unmarked** `warn!`
   that formats a canary yields no entry at all, and a marked literal callsite
   keeps its message. **Syntax guard (`syn`):** a test parses the sources and
   fails if any `ring = true` callsite, **including one that `rustfmt` split
   over several lines**, has a message that is not a literal or contains `{`, a
   field outside the allowlist, a `?` or `%` sigil, or a `kind` or `error_kind`
   that is not a literal or a `ring_str()` call, **and a `ring` token inside a
   `macro_rules!` body**. Self-test: the guard flags a deliberately bad fixture
   file for each of these. **Shape filter:** a single-label canary
   (`alice`) **passes** the shape filter; the test pins that, so nobody
   mistakes the filter for the guarantee.
5. **Bundle redaction canaries.** Seed the token, `ARGSECRETCANARY`, a home
   path with a username, `ENVCANARY`, a profile name and a network id. Assert
   that none appears verbatim in the artifact, that pseudonyms differ between
   two bundles, and that the token check refuses a planted token.
   **Tail canaries.** Seed the crash log and `gui.log` with a host
   (`canary.example.invalid`), an IP (`203.0.113.77`) and a non-home path
   (`/srv/CANARYDIR/x`) next to a secret canary **and a URL-credential canary**
   (`https://user:URLSECRETCANARY@host/x`, which `redact_text` must hide while
   the host stays), **a header line** (`Authorization: Basic HEADERCANARY`)
   **and a quoted assignment** (`password='QUOTEDCANARY a b'`), none of which
   may leave a trace (C06's `redact_text` table pins the same two). With the tails **off** (the
   default) none appears. With them **on**, the secret canary is redacted and
   the test **pins that the host, IP and path remain** (so the notice cannot
   quietly become untrue), and that `tailsIncluded` and the notice name them.
   If the owner picks the scrubbing alternative in OD3, this assertion flips
   to "absent".
6. **Shape guard.** The serialised key set equals a pinned list. A new key fails
   until it is reviewed, as with `snapshot_tests.rs:345`.
7. **Bounds.** A 1 MiB overflow fails before preview, per-section truncation
   markers appear, and the bridge section stays under 256 KiB with a full ring.
8. **Unavailable states.** No bridge, an old bridge (capability absent) and a
   timeout (paused tokio time).
8b. **Reply path, caps and Debug.** The `supportBundle` reply reaches only the
   asking connection (a second session sees no frame). A second concurrent
   request on one connection, and a third from the same uid (over two
   connections), get `busy`. **A different uid is not affected** by the first
   uid's two in-flight requests (the cap is not bridge-wide), and two requests
   from peers with no uid share one bucket.
   `format!("{message:?}")` of the request and of the reply is exactly
   `ClientMessage(SupportBundle)` and `ServerMessage(SupportBundle)` (model:
   `history_control_wire.rs:267` and `:284`).
8c. **A slow bundle does not delay a verdict.** With the real orchestrator
   (`run_with_options`), an isolated `XDG_RUNTIME_DIR` and the history count
   blocked in its `spawn_blocking` job, send `supportBundle` up to the caps and
   then a prompt verdict (an `ask_rule` answered over WS). Assert **in real
   time** (paused tokio time auto-advances while a job sits in
   `spawn_blocking`) that the verdict is applied within a fixed bound while the
   build is still blocked, and that a further request is `busy` until the
   blocking job really ends (the guard moved into the closure). A variant that
   awaits the build on the inbound loop must fail it. **The 5 s timeout is a
   router unit test** with paused time and a fake section builder that never
   finishes: the reply is `unavailable`, and the guard stays held until the
   fake blocking job is released.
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

- **Redaction gaps** in free text (the optional tails). Mitigations: the tails
  are off by default, the ring takes only marked literal callsites and
  allowlisted fields (checked by a syntax-aware guard; the shape filter only
  limits a mistake), C06's `redact_text`, an exact preview with a warning
  that hosts, IPs and paths can remain, and user review. The C06 redactor
  removes secrets, not browsing history.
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
- **Merge order.** O04-3 depends on C06-1 (redactor) and touches
  `bridge_capabilities.rs` and `ws_messages.rs` like C06, P07 and H03.
- **Merge order across C06, P07 and O04 (the `try_route` signature).** O04-1
  changes every router in the `try_route` chain (`lib.rs:562-579`) from
  `try_route(msg)` to `try_route(msg, &Corr)`, through the `Inbound { corr,
  message }` envelope. **O04-1 lands first**, and C06-2's process-details router
  and P07-2's `profile_audit` router are then written with the final
  signature. If O04-1 slips, they land with `try_route(ClientMessage)` and
  O04-1 converts them too (its file list says "every router that exists"). The
  `bridge_capabilities.rs` list and the `ws_messages.rs` enums still go in one
  after another, never in parallel.
- **A client-chosen `corr`.** Another session's `requestId` can show up in the
  ring, and so in a bundle. It is limited to 64 characters of `[A-Za-z0-9-]`
  and is a client's own value; the notice and OD1 already say `corr` is a hint.

## Phased PR breakdown

| PR | Scope | Files | Conflict hotspots |
|---|---|---|---|
| O04-1 | Correlation: the `Inbound { corr, message }` envelope, `ClientMessage::request_id`, the accept-path connection counter, GUI request-id shape, `ws_request` span, `try_route(msg, &Corr)` for **every router that exists**, a **required** `corr` on `dispatch_via_checked` and every public sender, `notif` logging, prompt row logging. **Lands first** among the C06, P07 and O04 PRs that touch the `try_route` chain | `crates/snitchwatch-kirigami/src/rule_commands.rs` (and the other `request_id` helpers, `analysis_export_controller.rs:151`, `rules_io_controller.rs:153`); `crates/snitchwatch-bridge/src/ws_server.rs` (the `inbound` channel type, `:51`, `:428-433`, `handle_socket` `:254`, and `serve_with_blocklists`, `:735-760`) with `ws_server/tests.rs` (the six `inbound: inbound_tx` constructions at `:18`, `:49`, `:183`, `:512`, `:555`, `:622`, and `handles.inbound = inbound_tx` at `:1128`); `crates/snitchwatch-bridge-cli/src/lib.rs` (`:252`, `:382`, `:738`, the `try_route` chain `:562-578`); `bridge-cli/src/running.rs:33` (`RunningBridge.inbound_tx`) and its 45 use sites in 19 test, example and source files under `crates/snitchwatch-bridge-cli` and `tests/`; `ws_messages.rs` (`ClientMessage::request_id`); **the send sites listed in A2 item 3**: `bridge-cli/src/rule_commands.rs`, `rule_commands/steps.rs`, `rule_effect.rs`, `rules_import/apply.rs`, and in `snitchwatch-bridge` `daemon_commands.rs` (`dispatch_via_checked` `:597`, `:658-659`), `daemon_commands/{blocklist_command,curated_command,profile_command}.rs`, `curated/{manager,manager_intent,manager_upgrade,manager_orphans}.rs`, `blocklists/{daemon_sink,leftover}.rs`, `profiles/enforcer.rs`, and the test callers (`daemon_commands/version_gate.rs`, `send_policy_tests.rs`); `daemon_commands.rs` reply handling around `:480-530` and the new counters; `grpc_server.rs` (prompt path) | `ws_server.rs`, `lib.rs` and `grpc_server.rs` are shared with C06-2 and P07-2; the channel type change touches every `WsHandles` and `RunningBridge` construction, and the required parameter touches every send site. Landing it first keeps the later routers from being rewritten |
| O04-2 | Bridge log ring layer on a process-wide `LogRing`, the `ring = true` marking of the reviewed callsites, and the `syn` guard. No `RunOptions` change | `crates/snitchwatch-bridge-cli/src/logging.rs` (`init`, `:12`) and its tests; a small ring module in `snitchwatch-bridge` (`LogRing::global()`); the marked callsites; a `syn` dev-dependency | `logging.rs` |
| O04-3 | `supportBundleV1` bridge section (needs C06-1's `redact_text` merged): the `support_bundle.try_route` router (built in `run_with_incoming`, `lib.rs:229`, so both flavours get it) and its spawned, 5 s-timed handler, the per-connection and per-uid caps, `sender_uid` and `reply` stamping | new `crates/snitchwatch-bridge/src/support_bundle/{mod,section}.rs`; new `ws_messages/support_bundle_wire.rs`; `ws_messages.rs` (enums, the skipped `sender_uid`, and the fixed-string `Debug` arms, `:807-866`); `ws_messages/reply_to.rs` (the in-flight counter, `:10-13`); `ws_server.rs` (`stamp_sender` `:702`, `stamp_reply` `:656`); **`snitchwatch-bridge-cli/src/lib.rs` (the router goes into the `try_route` chain at `:562-579`; it is not an inline branch)**; `bridge_capabilities.rs` and its test; protocol test, including the slow-build verdict test (8c) | the capability list, the `lib.rs` chain and the `ws_messages.rs` enums |
| O04-4 | GUI lag counters | new `crates/snitchwatch-kirigami/src/gui_lag.rs`; `bridge_feed.rs` (`:307`); a timer hook in application start-up | `bridge_feed.rs` |
| O04-5 | GUI bundle assembly, preview sheet, save, Diagnostics/Status entry point | new `src/support_bundle_controller.rs`; new `qml/SupportBundleSheet.qml`; `paths.rs`; `qml/DiagnosticsPage.qml` or `StatusPage.qml`; generalise `save_artifact`'s directory use (no behaviour change) | `StatusPage.qml` (#476), `paths.rs` |

O04-2, O04-3 and O04-5 handle secrets and filesystem writes, so they get the
Codex second review on top of the adversarial review.

## Owner decisions

| # | Decision | Recommendation |
|---|---|---|
| OD1 | Correlation ID source | **Reuse `requestId` when it is valid** (`valid_request_id`), with server-assigned `b-<conn>-<n>` IDs where it is absent or invalid. No new wire field |
| OD2 | Include the bridge log ring | **Yes**: only events a callsite marks ring-eligible (the command INFO lines and a reviewed list of WARN/ERROR callsites), 500 entries, callsite plus allowlisted fields (`kind` and `error_kind` literal or the sealed `ring_str()` only, checked by a `syn` guard; the shape filter is a second line of defence); messages are literals |
| OD3 | Connection, host or path data in the bundle | **None in the structured sections.** The optional tails (OD4) are free text: they can contain hosts, IPs and paths, and the notice and the preview say so. Alternative: also scrub hosts, IPs and non-home paths in the tails (`[host]`, `[ip]`, `[path]`), at the price of less useful tails. Point users to the analysis export if activity data is needed |
| OD4 | Crash log and `gui.log` tails | **Both opt-in, both default off.** Crash tail: last 50 lines. `gui.log`: last 200 lines. Both redacted by C06's `redact_text` of secrets, URL credentials and home paths only (not hosts, IPs or other paths), with the warning shown when either is on |
| OD5 | Profile and network names | **Pseudonymise per bundle** (HMAC, fresh key) |
| OD6 | Clipboard copy of the bundle | **No in v1.** Save only, so the user handles a file they can inspect again |
| OD7 | Drop the pid from GUI request IDs | **Yes**, replaced by a random session value. The pid adds nothing and leaks a little. `corr` stays a spoofable log-join hint (A1) |
| OD8 | Model update timing counter | **Optional**, only if a clean hook exists. Stalls and feed lag are the required pair |
| OD9 | Logging of bulk daemon commands | **INFO for single commands, one summary line per bulk batch** (blocklist refresh) |
| OD10 | Daemon log collection | **Not collected.** The bundle carries instructions for a manual, reviewed excerpt |
