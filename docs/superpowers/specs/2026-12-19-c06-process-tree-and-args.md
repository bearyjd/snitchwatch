# C06: process tree, arguments and working directory in the inspector

Status: **Proposed design. Docs only, and no code is authorised by this
document.** Implementation needs its own plan under `docs/superpowers/plans/`
and the owner's answers to the [owner decisions](#owner-decisions).
Baseline: main `ff568a44` (2026-12-19). Vendored daemon reference:
`vendor/opensnitch` at `a1353848` (upstream master). The shipped daemon is still
the v1.8.0 RPM (CLAUDE.md, settled decision 2).
Roadmap item: **C06** ("App details: helpers/parents, recent endpoints,
package and unit identity", [roadmap](2026-10-24-competitive-feature-roadmap.md)
line 121). This document covers the parent chain, the arguments and the working
directory. Package and unit identity belong to C07 and are out of scope here.
This design is a **prerequisite for O04**
([support bundle](2026-12-19-o04-redacted-support-bundle-and-correlation-ids.md)),
which reuses its redaction pipeline.

## Goal

When the user selects a connection, the inspector can show:

1. **Started by**: the process and its parent chain (path and pid of each).
2. **Command line**: the process arguments, with common secrets hidden.
3. **Working directory**, with the home directory shortened.

The feature is opt-in, and the details are fetched on demand. The bridge keeps
them only in memory, already redacted, for a bounded time. They go only to the
GUI session whose uid owns the process.

## Non-goals

- **The environment (`process_env`) is never forwarded, stored or logged**,
  under any option. It is dropped at intake, as it is today.
- **No persistence.** Details never enter connection history. History design D4
  stays as it is
  ([connection history design](2026-10-27-connection-history-design.md) line 29),
  and so does its canary test.
- **No broadcast.** The details are not added to `ConnectionRow`, and they do
  not reach notifications, alerts, the analysis export, the tray or logs.
- **No checksums** (`process_checksums`). Binary identity is D05.
- **No `/proc` reading** by the bridge or the GUI. The daemon already did the
  reading. See [alternatives](#alternatives-rejected).
- **Not a secrets scanner.** Redaction is best-effort. The GUI says so, and
  the opt-in exists because redaction cannot be complete.
- **No rule conditions on arguments** (OpenSnitch's `process.command`). That
  is rule-editor work, and the history design refuses to store such
  conditions anyway.

## Current state (main `ff568a44`)

- **The daemon sends everything.** The vendored proto's `Connection` has
  `process_id`, `process_path`, `process_cwd`, `process_args`, `process_env`,
  `process_checksums` and `process_tree`
  (`vendor/opensnitch/proto/ui.proto:130-145`). A tree entry is
  `StringInt { key, value }` (`ui.proto:108-111`). The daemon fills every field
  from its process cache (`vendor/opensnitch/daemon/conman/connection.go:334-340`).
- **What the tree contains.** `BuildTree` appends the process itself first,
  then walks `p.Parent` upward (`vendor/opensnitch/daemon/procmon/details.go:59-80`).
  The resulting order is self, parent, grandparent, and so on, ending at pid 1.
  `TreeInsertItem` *prepends* (`details.go:82-89`), so code paths that insert
  directly can produce a different order. **Unverified:** whether the v1.8.0
  RPM fills the tree at all, and how fresh it is under eBPF versus `/proc`.
  Implementation must check this against the mock and on the owner's host, and
  must not assume it.
- **The bridge drops them.** `connection_to_row` copies the path, the
  destination, the protocol and the source address, and nothing else
  (`crates/snitchwatch-bridge/src/translator/connection.rs:42-97`). The test
  fixture already carries `process_cwd`, `process_args` and `process_tree`
  (`translator/connection.rs:192-196`), but no production code reads them.
  The pid is dropped too.
- **The wire row has no slot for them.** `ConnectionRow` is at
  `crates/snitchwatch-bridge/src/ws_messages/verdict_wire.rs:92-152`. It is
  broadcast, cached (`cache/connections.rs`) and consumed by the GUI's
  alert, notification and pending-row code (`snitchwatch-kirigami/src/alert_row.rs:7`,
  `notification_actions.rs:25`, `bridge_runtime/pending_rows.rs:14`).
- **Two guards would catch a new field.** The analysis export destructures
  `ConnectionRow` exhaustively, with a comment that new fields require review
  (`crates/snitchwatch-bridge/src/analysis_export/snapshot.rs:61-83`). A
  source-shape test pins the field list (`analysis_export/snapshot_tests.rs:345`).
- **Written invariants this design keeps.**
  - The history recorder never reads args, env, cwd, checksums or the tree
    (`history/capture.rs:20-26`; `history/record.rs:1-4`).
  - A byte canary keeps `process_args` out of the history store
    (`crates/snitchwatch-bridge-cli/tests/history_capture.rs:138`, `:348`).
  - The endpoint-events packaging test forbids all five fields from leaving the
    computer (`crates/snitchwatch-bridge/tests/packaging_shape/endpoint_events.rs:31-38`).
- **Where rows are made.** AskRule rows come from `grpc_server.rs:463`, and
  ping event rows from `grpc_server.rs:370`. Both receive the full `Connection`.
- **Who is asking is known.** The WS server records the peer uid with
  `SO_PEERCRED` at accept time (`crates/snitchwatch-bridge/src/ws_server.rs:70-74`,
  `:190`), and passes it into the authenticated pump (`ws_server.rs:254`,
  `:300-309`). There is a precedent for stamping it onto a client message
  without putting it on the wire: `SetFilteringPaused.sender_uid`, marked
  `#[serde(skip)]` (`crates/snitchwatch-bridge/src/ws_messages.rs:692-696`).
  `Connection.user_id` carries the uid that owns the socket (`ui.proto:137`).
- **Display safety exists, secret redaction does not.**
  - `sanitize_for_display` and `strip_display_hazards` remove control and
    bidi-hazard characters, escape markup and cap length
    (`crates/snitchwatch-bridge/src/translator/display.rs:16-40`). They make
    text **safe to show**, not **safe to disclose**.
  - The analysis export's `redaction.rs` builds HMAC pseudonyms for identities
    (`analysis_export/redaction.rs:1-27`). It does not scrub free text.
  - Nothing in the tree recognises a password in a command line.
- **The inspector today** shows host, IP, port, protocol, verdict and matched
  rule (`crates/snitchwatch-kirigami/qml/InspectorPanel.qml:85-132`).

## Threat model and privacy

### What would be exposed

| Field | Typical sensitive content | Who can already see it on the host |
|---|---|---|
| Arguments | `mysql -pS3cret`, `curl -u me:pw`, `https://user:tok@host/…`, `--token=…`, `-H 'Authorization: Bearer …'`, `env AWS_SECRET_ACCESS_KEY=… cmd`, file names that reveal activity | `/proc/<pid>/cmdline` is mode 0444. Any local user can read it unless `/proc` is mounted with `hidepid` |
| Working directory | Project names, user names, mount points | `/proc/<pid>/cwd` needs ptrace-read access: the owner or root |
| Parent chain | Which shell, terminal, IDE or service launched the program | Paths and pids are visible through `/proc` like the cmdline |
| Environment | Tokens, keys, session cookies | `/proc/<pid>/environ` is mode 0400 and ptrace-gated. **Never forwarded** |

These modes were checked on the development host:
`/proc/1/cmdline` is `-r--r--r--`, `/proc/1/environ` is `-r--------`, and
`readlink /proc/1/cwd` is refused for a non-owner. **Forwarding the cwd to
another user therefore discloses more than `ps` does.** Forwarding arguments
to another user discloses no more than `ps` on a default mount, but more on a
`hidepid` mount.

### Who can ask

- **System bridge (the only shipped flavour).** The GUI socket is
  `root:snitchwatch-ui 0660`, and the token directory is
  `2750 snitchwatch:snitchwatch-ui` (`packaging/system/snitchwatch-system-bridge-gui.socket`;
  `packaging/system/snitchwatch.conf`). **Every member of `snitchwatch-ui`
  sees every user's connection rows.** History made the same choice (D10).
  Arguments and cwd are more sensitive than rows, so this design does **not**
  inherit D10's "every authorised client sees everything".
- **Dev bridge:** a per-user socket, so there is a single uid anyway.
- **Adversarial local programs** choose their own argv. They can embed bidi
  overrides, newlines or markup to spoof the inspector, or a 2 MiB argv to
  exhaust memory. They can also try to make the redactor run slowly.

### Rules this design commits to

1. **Off by default.** Enabling it is an explicit action with a stored consent
   text id, as history does (`HISTORY_CONSENT_TEXT_ID`,
   `crates/snitchwatch-bridge/src/ws_messages/history_wire.rs:9`).
2. **Owner-scoped.** Arguments and cwd are served only when
   `Connection.user_id` equals the requesting session's `SO_PEERCRED` uid.
   The parent chain (paths and pids only) may go to any authenticated session
   while the feature is on (owner decision OD2).
3. **Redacted at intake.** The bridge redacts once, when the daemon message
   arrives, and keeps only the redacted form. It never holds raw argv or cwd
   past the translation call, so a later bug cannot serve raw text.
4. **Memory only, bounded.** The bridge keeps them in no file, no log and no
   history.
5. **Display-safe.** Every string also passes `strip_display_hazards`.

## Proposed design

### Data flow

```
daemon Connection ──► translator ──► ConnectionRow (unchanged, broadcast)
                         │
                         └─► ProcessDetailsIntake (only when enabled)
                               bound → display-safe → redact → ProcessDetails
                               └─► ProcessDetailsStore (memory, keyed by row id)
GUI ── processDetails{rowId} ──► ws_server stamps peer uid ──► store lookup
    ◄── processDetails{outcome, details} ── scoped by uid
```

When the feature is off, intake never runs: the translator ignores the fields,
as it does today.

### Bounds (constants, not settings)

| Bound | Value | Over the bound |
|---|---|---|
| Arguments kept | 64 | `argsOmitted` counts the rest |
| Characters per argument (after redaction) | 1024 | cut with `…`, `argsTruncated: true` |
| Total argument characters | 8192 | later arguments omitted |
| Input bytes examined per argument | 16 KiB | the rest is not examined and is omitted, so redaction cost is linear and bounded |
| Tree entries | 32 | `treeTruncated: true` |
| Tree path characters | 4096 (`history::caps::PROCESS_PATH`) | cut |
| Cwd characters | 4096 | cut |
| Store entries | 512 | oldest evicted |
| Store bytes (sum of redacted strings) | 2 MiB | oldest evicted |
| Entry age | 15 minutes | evicted; reply `notRetained` |

An entry is also evicted when its row leaves `ConnectionCache`. That is the
cache's own capacity eviction (`cache/connections.rs`, "Evict oldest
non-pending rows"). The hook is part of the implementation plan.

### Redaction pipeline (`snitchwatch_bridge::redact`, shared with O04)

This is a new pure module with no I/O. It is placed in `snitchwatch-bridge`
because the Kirigami crate already depends on that crate
(`snitchwatch-kirigami/src/alert_row.rs:7`), so O04's GUI half can call the
same code. Each stage is a pure function, and stages run in order.

1. **Bound.** Apply the input caps above before any other work.
2. **Display safety.** Run `strip_display_hazards` on each argument.
3. **URL credentials.** Replace the userinfo in `scheme://user[:pass]@host`
   with `[redacted]@`. Replace the values of query parameters whose names
   match the sensitive-name list (below) with `[redacted]`.
4. **Flag values.** For `--name=value` and `-name=value`, when `name` matches
   the list, replace `value` with `[redacted]`. For the separated form
   `--name value`, the next argument is replaced, but only for long flags
   (`--…`).
5. **Known short flags.** A small per-program table, matched on the basename of
   `argv[0]`:

   | Program | Flags |
   |---|---|
   | `mysql`, `mariadb`, `mysqldump` | attached `-p<pw>` |
   | `sshpass` | `-p <pw>` |
   | `curl` | `-u`/`--user <user:pw>` (password part only), `-H`/`--header` (through stage 7) |
   | `wget` | `--password`, `--http-password`, `--ftp-password` |
   | `git` | `-c http.extraHeader=…` (through stage 7) |

   Generic `-p` is **not** redacted: it is a port for `ssh`, `scp`, `nc` and
   others.
6. **Assignments.** For `NAME=value` arguments (from `env`, `sudo` or shell
   wrappers), redact the value when `NAME` matches the list.
7. **Header-like text.** In any argument, redact the value after
   `Authorization:`, `Proxy-Authorization:`, `Cookie:`, `Set-Cookie:` and
   `X-Api-Key:`, matched case-insensitively.
8. **Token shapes.** Redact whole tokens with known secret prefixes: `ghp_`,
   `gho_`, `github_pat_`, `glpat-`, `xoxb-`, `xoxp-`, `sk-`, `AKIA`, and JWTs
   (`eyJ…​.…​.…`). Owner decision OD4 covers an optional high-entropy rule:
   any run of 24 or more `[A-Za-z0-9+/_=-]` characters with at least
   4.0 bits/char Shannon entropy becomes `[redacted: looks like a secret]`.
9. **Home paths.** In the cwd and in arguments:
   - `/home/<u>/…`, `/var/home/<u>/…` and `/root/…` become `~/…` when `<u>` is
     the requester's own account. They should be the only ones served under
     rule 2.
   - Any other user's home becomes `/home/[user]/…`.
   - The bridge resolves account names through `crate::accounts`. It does not
     guess from the path.

**Sensitive-name list** (matched case-insensitively as a whole word or a
`_`/`-` segment): `password`, `passwd`, `pass`, `pwd`, `secret`, `token`,
`apikey`, `api-key`, `api_key`, `key` (only as a segment, so `keyboard` does not
match), `auth`, `authorization`, `credential(s)`, `cookie`, `session`, `bearer`,
`private`, `signature`, `sig`.

**Output.** Each argument becomes a string with `[redacted]` markers.
`redactions` counts the replacements, and `rulesVersion` names the rule set
(`"redact-v1"`). The pipeline **fails closed**: if a stage returns an error,
the field is omitted and `withheld` gains `"redactionFailed"`. The pipeline
never panics on any input (fuzz test). Its cost is linear in the bounded input:
literal matching and simple scanners, with no backtracking regex.

### Store

`ProcessDetailsStore` is a `Mutex<…>` holding a bounded `VecDeque` plus a
`HashMap<row id, index>`. It has no `Debug` and no `Serialize` impl, following
the precedent of `SavedArtifact` (`snitchwatch-kirigami/src/analysis_export/save.rs:18-22`).
That way a stray `{:?}` cannot log it. Values are dropped on eviction, with
best-effort zeroing. Rust gives no guarantee here and the design does not claim
one.

### Settings

- The setting lives in `<state>/process_details.json`, written and read with
  `crate::state_file` (0600, `O_NOFOLLOW`, temp file, rename and directory
  sync; `crates/snitchwatch-bridge/src/state_file.rs:1-17`, `:104`).
- Shape: `{ "v": 1, "enabled": true, "consentTextId": "process-details-v1", "acceptedMs": … }`.
- A missing or unreadable file means **off**.
- Any authenticated session may change the setting. That is acceptable because
  of rule 2: enabling it never shows another user's arguments.

### Wire messages

The capability string is **`processDetailsV1`**. It is advertised with the
other always-on capabilities in `bridge_capabilities::advertised()`
(`crates/snitchwatch-bridge/src/bridge_capabilities.rs:87-101`). The feature
exists even when the setting is off, so it is advertised, and the replies say
`off`.

Client to server. The camelCase JSON follows the existing `rename_all_fields`
convention, and `requestId` follows `valid_request_id`
(`ws_messages.rs:471-473`).

```json
{"action":"processDetails","requestId":"pd-7","rowId":"ask-42"}
{"action":"processDetailsSettings","requestId":"pd-8"}
{"action":"processDetailsEnable","requestId":"pd-9","consentTextId":"process-details-v1"}
{"action":"processDetailsDisable","requestId":"pd-10"}
```

- `rowId` is 1–96 bytes of `[A-Za-z0-9-]`, which covers `ask-N` and
  `event-<unixnano>-<seq>` (`translator/connection.rs:14-21`).
- Unknown fields are refused (`deny_unknown_fields`), as `historyQuery` does.
- `ws_server` stamps the peer uid into a `#[serde(skip)] sender_uid` field,
  exactly like `SetFilteringPaused`.

Server to client:

```json
{"action":"processDetails","requestId":"pd-7","outcome":"details",
 "details":{
   "pid":4242,
   "observedMs":1766140000000,
   "source":"prompt",
   "tree":[{"path":"/usr/bin/curl","pid":4242},{"path":"/usr/bin/bash","pid":4100},
           {"path":"/usr/lib/systemd/systemd","pid":1}],
   "treeOrder":"selfFirst",
   "treeTruncated":false,
   "args":["curl","-u","me:[redacted]","https://example.org/"],
   "argsTruncated":false,
   "argsOmitted":0,
   "cwd":"~/src/demo",
   "redactions":1,
   "rulesVersion":"redact-v1",
   "withheld":[]
 }}
```

- `source` is `"prompt"` or `"event"`.
- `withheld` lists the fields left out and why: `"args:otherUser"`,
  `"cwd:otherUser"`, `"args:notSent"` (the daemon sent nothing),
  `"tree:notSent"` and `"args:redactionFailed"`.
- `treeOrder` is `"selfFirst"` when the first entry's pid equals `pid`, and
  `"unknown"` otherwise. The GUI then lists the entries without saying which is
  the parent.

Other outcomes carry no `details`:

| `outcome` | Meaning |
|---|---|
| `off` | The setting is off |
| `notRetained` | Unknown row, evicted, or captured before the setting was turned on |
| `invalidRequest` | Malformed |
| `busy` | More than 8 requests in flight on this connection |

`processDetailsSettings` and its enable/disable replies return
`{"outcome":"settings","enabled":bool,"consent":{"textId","acceptedMs"}|null,"persistent":bool}`.

### Failure and unavailable states

| Situation | Bridge | GUI |
|---|---|---|
| Daemon sends empty fields (likely on some versions) | `withheld: ["args:notSent", …]` | "The firewall service did not report this" |
| Row from before enabling | `notRetained` | "Details are kept only for connections seen after you turned this on" |
| Another user's process | args and cwd withheld | "Belongs to another user (uid N); only its launch chain is shown" |
| Older bridge (no capability) | n/a | the section is hidden |
| Settings file unreadable | treated as off; one `warn!` with no content | toggle shows off with "could not read the saved setting" |

### GUI surface

- **Inspector.** A collapsible "Process" section below the existing
  `FormLayout` (`InspectorPanel.qml:85`), shown only with `processDetailsV1`.
  - **Started by:** an indented list of names. The full path shows on hover.
    The pid appears as secondary text.
  - **Command line:** monospace `SelectableText` in `Text.PlainText`. Each
    `[redacted]` marker is styled, and the section ends with "N values hidden.
    Snitchwatch hides common secrets but cannot recognise every one."
  - **Working directory.**
- **Fetching.** The GUI fetches when the selection changes and the feature is
  on. A new selection cancels interest in the old reply, which is matched by
  `requestId`.
- **Settings.** A "Show process details" switch on the settings page opens a
  consent sheet. The consent text names what is shown, the owner scoping,
  memory-only retention and best-effort redaction.
- **Copy.** "Copy details" (`ConnectionDetailsCopy.qml`) may include the
  redacted command line only when the section is expanded. The bridge never
  had raw text to give.

## Alternatives rejected

| Alternative | Why rejected |
|---|---|
| Add `args`, `cwd` and `tree` to `ConnectionRow` | Broadcast to every `snitchwatch-ui` session, and copied into notifications, alerts, the pending-row cache and the analysis export input. The guards at `snapshot.rs:61` and `snapshot_tests.rs:345` exist to stop exactly this |
| Redact in the GUI | Raw secrets would cross the socket and live in GUI and QML memory, and any second client would receive them raw |
| GUI reads `/proc` | The Flatpak GUI has its own pid namespace and cannot see host processes. Short-lived processes are gone by the time anyone looks |
| Bridge reads `/proc` | The service user cannot read other users' `cwd` (ptrace-gated), the read races process exit, and the daemon already collected the data at connection time |
| Redact on request, keeping raw text in memory | Raw secrets would sit in bridge memory for 15 minutes. Intake redaction costs microseconds per event and only runs when the feature is on |
| Store the details in history | Contradicts D4 and its canary test, and would need its own consent and security review |
| Serve every user's arguments to every session (D10 style) | Discloses cwd beyond what `ps` shows, and argv beyond it on `hidepid` hosts |
| A regex engine for redaction | Avoidable backtracking cost on attacker-chosen input. Literal scanners suffice for the listed rules |

## Test plan

**Doubles.** `tests/mock_opensnitchd` (`MockOpensnitchd::ask_rule`,
`ping_with_stats`, `default_action_event`; `tests/mock_opensnitchd/src/lib.rs:285`,
`:210`, `:409`) sends a `Connection` with any `process_args`, `process_cwd`,
`process_env` and `process_tree`. No live daemon and no real `/proc`.

1. **Redactor unit tests** (`redact_tests.rs`). The corpus is table-driven:
   every example in the threat model, each rule in both attached and separated
   form, URL userinfo with and without a password, query keys, header values,
   known prefixes, JWT, and assignments. Negative cases: `ssh -p 22`,
   `--keyboard`, `--passive`, `/home/<self>` versus another user's home.
2. **Canary property test.** Generate argv with a canary in every sensitive
   position the rules cover, and assert the output never contains the canary.
   Assert also that positions the rules do not cover survive unchanged, which
   catches over-redaction.
3. **Fuzz/robustness.** Arbitrary bytes, a 2 MiB single argument and 100,000
   arguments: there is no panic, the time is bounded (an assert on a
   step/iteration counter, not wall time), and the output respects every cap.
4. **Store bounds.** 513 entries, entries totalling over 2 MiB, age expiry, and
   eviction together with the row.
5. **Protocol round trip** (`tests/bridge_protocol_test/process_details.rs`,
   following `ask_rule.rs`). A real bridge in-process, a WS client over the Unix
   socket and the handshake token, and an isolated `XDG_RUNTIME_DIR` (CLAUDE.md;
   learning `2026-11-19-bridge-tests-use-the-per-user-...`).
   - Off: the reply is `off`.
   - Enable, then `ask_rule` with `ARGSECRETCANARY` in a `--token=` argument
     and `ENVCANARY` in `process_env`. Assert:
     - the `processDetails` reply has the redacted token;
     - **no frame** on the socket (rows, notifications, replies) contains either
       canary;
     - the `ConnectionRow` frame is byte-identical to the feature-off run.
6. **Owner scoping.** The same scenario with `Connection.user_id` set to the
   test uid plus one: args and cwd are withheld as `otherUser`, and the tree is
   present or absent per OD2.
7. **Log canary.** Capture tracing during test 5 with a buffer subscriber
   (precedent: `crates/snitchwatch-bridge-cli/src/storage_tests.rs:520-529`)
   and assert neither canary appears.
8. **Unchanged invariants.** The `ARGSCANARY` history test, the
   `FORBIDDEN_FIELDS` packaging test and the `ConnectionRow` source-shape guard
   stay green and **unchanged**. Implementation review should treat any edit to
   them as a red flag.
9. **Kirigami.** A QML test for the section with demo data
   (`SNITCHWATCH_DEMO=1`) covers redaction markers, withheld states and
   keyboard reachability. A `just kirigami-screenshots` capture goes in the PR.
   Run it headless with `QT_QPA_PLATFORM=offscreen` and treat a first headless
   run as exploratory (CLAUDE.md).
10. **Real host** (owner, before release). Run `curl -u user:pw` and
    `mysql -pX` against a denied host, and check the inspector shows redacted
    values. Record whether v1.8.0 fills `process_tree`.

## Risks

- **False negatives.** A secret in a shape the rules do not know is shown to
  its own owner. Mitigations: owner scoping, opt-in, the GUI caveat, and the
  entropy rule (OD4).
- **False positives.** Useful text gets hidden (a `--key` that is a file path).
  This is accepted. The count of hidden values is shown.
- **Daemon field population.** The vendored master fills the fields, but v1.8.0
  is unverified. The tree order differs between `BuildTree` and
  `TreeInsertItem`. `treeOrder: "unknown"` keeps the GUI honest.
- **Pid reuse.** Tree pids can name a process that has since exited, or a reused
  pid. `observedMs` and the copy text say "at connection time".
- **The uid in a Flatpak.** `SO_PEERCRED` should report the host uid for a
  Flatpak client, since Flatpak does not remap uids. This is to be **verified**
  by the owner on hardware. The protocol test can only cover the non-sandboxed
  path.
- **`user_id` semantics.** It is the socket owner uid reported by the daemon,
  which can differ from the euid of a setuid program. In that case details are
  withheld (fail closed).
- **Hot-path cost.** Ping batches carry many events. The intake is bounded per
  event and is skipped entirely when the feature is off.

## Phased PR breakdown

| PR | Scope | Files | Conflict hotspots |
|---|---|---|---|
| C06-1 | Redactor only: pure module, corpus, property and fuzz tests. No wiring | new `crates/snitchwatch-bridge/src/redact.rs`, `redact_tests.rs`; `lib.rs` (one `pub mod`) | `lib.rs` module list (trivial) |
| C06-2 | Intake, store, setting file, wire, capability, protocol tests | `translator/connection.rs`; `grpc_server.rs` (around `:370`, `:463`); `cache/connections.rs` (eviction hook); new `process_details/{mod,store,settings}.rs`; new `ws_messages/process_details_wire.rs`; `ws_messages.rs` (client/server enums, decode routing); `ws_server.rs` (uid stamping); `bridge_capabilities.rs` and its pinned list test (`:115-140`); new `tests/bridge_protocol_test/process_details.rs` | `ws_messages.rs` enums and `bridge_capabilities.rs` are touched by P07, H03 and O04 too. Land them one after another and rebase. `grpc_server.rs` is shared with any history capture work |
| C06-3 | GUI: inspector section, settings switch, consent sheet, demo data | `qml/InspectorPanel.qml`; new `qml/ProcessDetailsSection.qml`; `src/bridge_dispatch*`; a small controller; settings page QML; `src/demo.rs` | `InspectorPanel.qml` (recent C04/D01 work); `bridge_dispatch` |

Each PR gets the repo's adversarial review on its exact head. C06-1 and C06-2
touch input handling and secrets, so they also get the Codex second review
(global rule: security-sensitive changes).

## Owner decisions

| # | Decision | Recommendation |
|---|---|---|
| OD1 | Default and consent | **Off by default**, consent text id `process-details-v1`, stored by the bridge |
| OD2 | Scope of the parent chain | Arguments and cwd only to the owning uid (rule 2). **Tree visible to every authenticated session while on**: paths and pids are `ps`-visible and the row's own path is already broadcast. Alternative: owner-scope the tree too |
| OD3 | Forward the cwd at all | **Yes, owner-scoped, home shortened to `~`.** It answers "which project ran this?" |
| OD4 | Entropy heuristic | **On**, at 24 or more characters and 4.0 bits/char. It hides some hashes and ids, which is accepted for a security tool |
| OD5 | Retention bounds | **512 entries / 2 MiB / 15 minutes**, memory only |
| OD6 | Per-program short-flag table | **Yes, small and fixed** (the table above). No user-editable rules in v1 |
| OD7 | Who may toggle the setting | **Any authenticated session**, because owner scoping makes enabling it harmless to other users. Alternative: only the bridge admin (a new privilege model, not recommended) |
| OD8 | Root-owned processes | **No exception.** Shown only to a uid-0 session, so effectively never in the GUI. Their chain is still shown per OD2 |
| OD9 | Shared redactor for O04 | **Yes.** `snitchwatch_bridge::redact` is the single pipeline. O04 adds no second scrubber |
