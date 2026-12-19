# P07: profile transition audit log

Status: **Proposed design. Docs only, and no code is authorised by this
document.** Implementation needs its own plan and the owner's answers to the
[owner decisions](#owner-decisions).
Baseline: main `ff568a44` (2026-12-19).
Roadmap item: **P07** ("Profiles with visible enforcement status, manual
fallback and transition audit", [roadmap](2026-10-24-competitive-feature-roadmap.md)
line 148). This document covers the **transition audit**. Per-rule enforcement
status and manual activation already exist (see current state). It adds one
optional record kind that summarises enforcement after a switch.

## Goal

The user can answer "why is *Public Wi-Fi* active, since when, and did its
rules go in?" from a short, bounded and private log kept by the bridge. Each
entry records one profile transition with its trigger, its time, who caused it
(a GUI session's uid, or the network) and, later, an enforcement summary.

## Non-goals

- **Not a security audit trail against a local attacker.** The bridge's own uid
  can rewrite the file. No hash chain is proposed (see alternatives).
- **No log of profile edits** (create, rename, matcher and rule changes). Those
  are policy changes and belong to R07 (revision history), which needs
  versioned snapshots. Deleting the *active* profile is logged, because it is a
  transition.
- **No scheduler** (P08), no VPN signal source, and no change to how
  auto-switching decides.
- **No daemon-side audit.** The daemon's own logs are not read (the service
  user cannot read them; see O04).
- **No upload or export** in v1, apart from O04's support bundle, which may
  include a pseudonymised count summary (O04's owner decision).

## Current state (main `ff568a44`)

- **The transition sites**, all in `crates/snitchwatch-bridge/src/profiles/mod.rs`:
  - `activate` and `deactivate` (manual, from the Profiles page) take
    `switch_lock` and save a manual choice (`:335-346`). Both run under
    `switch_lock`.
  - `activate_inner` sets the active profile, resets statuses, requests
    enforcement, logs `info!(id, "profile activated")` and broadcasts
    `ActiveProfileChanged` (`:360-371`). It is the only transition with a log
    line.
  - `deactivate_inner` does the same for "none", **with no log line**
    (`:373-384`).
  - `delete_profile` deactivates when the deleted profile was active, and
    clears a manual choice that named it (`:272-289`).
  - `on_network_observed` handles a settled network. It may keep or **clear the
    manual choice** (`:489-506`) and then auto-activate the first matching
    profile through `activate_inner` (`:519`). A network matching no profile
    leaves the active one as it is (module docs, `:19-20`).
- **What enforcement looks like.** `enforce()` runs one pass and records
  per-rule `Enforcement` statuses (`:395-427`). `record_statuses` drops a pass
  whose profile is no longer active (`:430-437`). A pass runs after every
  committed daemon rules snapshot, so passes are frequent and repetitive.
- **Events.** `ProfileEvent::{ProfilesChanged, ActiveProfileChanged}` at
  `:67-73`. They go on the wire as `SetProfiles` and `ProfileChanged`
  (`crates/snitchwatch-bridge/src/ws_messages.rs:203-220`). The client sends
  `ActivateProfile { id }` and `DeactivateProfile`, which carry no sender uid
  (`ws_messages.rs:644-647`).
- **A sender-uid precedent.** `SetFilteringPaused` carries a
  `#[serde(skip)] sender_uid` stamped by `ws_server` from `SO_PEERCRED`
  (`ws_messages.rs:692-696`; `ws_server.rs:70-74`, `:190`).
- **The network identity** is NetworkManager's primary active connection `Id`,
  which for Wi-Fi defaults to the SSID
  (`crates/snitchwatch-bridge/src/profiles/network_watcher.rs:12-19`). A
  network settles after 5 s (`profiles/tasks.rs:16`).
- **Storage today.**
  - Profiles live in `<state>/profiles.sqlite3`
    (`crates/snitchwatch-bridge-cli/src/profile_storage.rs:60`) at schema
    version 2 (`profiles/store.rs:90`).
  - A bridge refuses a newer schema outright with `StoreError::NewerSchema`
    (`store.rs:131-133`).
  - The system bridge's state directory is `/var/lib/snitchwatch`, mode 0700,
    owned by the `snitchwatch` service user
    (`packaging/system/snitchwatch-system-bridge.service:20-21`, `:58-59`).
- **The small-JSON-state-file convention.** `crate::state_file`
  (`crates/snitchwatch-bridge/src/state_file.rs:1-17`):
  - Reading: open `O_NOFOLLOW | O_NONBLOCK`, then `fstat`. The file must be
    regular, owned by the bridge, have a single link, not be group- or
    world-writable, and fit a byte cap.
  - Writing: an exclusive 0600 temp file, `fsync`, `rename`, and a directory
    `fsync` (`write` at `:104`).
  - Users: `cache/rule_hits_file.rs` (cap at `:56`, read at `:78`), the curated
    store (`curated/store.rs:341`, `:474`) and history settings
    (`history/settings.rs:263`).
  - The precedent for an unreadable file is in `rule_hits_file.rs:1-14`: the
    caller keeps working in memory and **leaves the file alone**. The same
    doc gives "one file with no schema and nothing here needs queries" as the
    reason not to use SQLite.
- **The GUI** (`crates/snitchwatch-kirigami/qml/ProfilesPage.qml`) shows
  profiles, rules and per-rule status (`:419`). It shows no transition history.

## Threat model and privacy

### What a record exposes

| Data | Sensitivity |
|---|---|
| Profile ids and names | User-authored labels ("Home", "Client X office") |
| **Network id (SSID or connection name)** | **Effectively a location history**: home, workplace, cafés, travel. The most sensitive field, and **not recorded unless the owner turns it on** (OD1) |
| Actor uid | Which local account switched profiles |
| Timestamps | Daily pattern (arrive home, leave for work) |
| Enforcement summary | Counts and one capped refusal reason (daemon text, already shown on the Profiles page) |

### Who can read and write

- **Writer:** the bridge only, and only in its own state directory (0700
  directory, 0600 file).
- **Readers:** any authenticated GUI session, which on the system bridge means
  every `snitchwatch-ui` member. They can already see the profiles, the active
  profile and its statuses live. The audit adds **history over time**, and, if
  the owner opts in, network names: things they could otherwise reconstruct
  only by watching continuously. The owner decisions below say whether network
  ids are recorded (OD1) and whether reading should be restricted (OD6).
- **Tampering:** a process running as `snitchwatch` or root can rewrite the
  file. That is outside the protection this feature offers, and the GUI must
  not call the log "tamper-proof".

### Consent

The log is on whenever profiles are used (default **on**, OD2), **without
network ids** (default off, OD1). What the bridge holds today is the profiles,
the active one and the saved manual choice with at most one network (the
current, last settled or choice-time network). It keeps **no timeline** of
networks or switches, so the audit does record something new: times, triggers
and who switched. Network ids add a location history, so they are recorded
only after a consent-gated opt-in. The Profiles page says plainly that recent
changes are kept, how many, whether network names are included, and that they
can be cleared.

## Proposed design

### Storage

- **File:** `<state>/profile_audit.json`, next to `profiles.sqlite3`.
- **Access only through `crate::state_file::read` and `state_file::write`:** 0600,
  owner, single link, `O_NOFOLLOW`, temp file, rename and directory sync. No new
  file primitive.
- **Caps:**

  | Cap | Value |
  |---|---|
  | Records kept | 200, oldest dropped first |
  | Record age | 90 days, dropped at load and at each append |
  | File size | **512 KiB**, the read cap (`max_bytes`), **and enforced on write** (below) |
  | Profile name per record | 64 characters, through `strip_display_hazards`, then cut |
  | Network id (only when recording is on, OD1) | 64 characters, same treatment |
  | Enforcement reason sample | 200 characters, matching `MAX_DAEMON_TEXT_CHARS` in `profiles/enforcer.rs` |

  **Worst-case arithmetic.** Each value is capped in characters, so its byte
  size depends on encoding and escaping:

  | Part of one record | Worst case in bytes |
  |---|---|
  | Two profile ids (1–64 of `[A-Za-z0-9_-]`) | 128 |
  | Two names (64 characters, at most 4 bytes each in UTF-8, or 2 bytes each for an escaped `"` or `\`) | 512 |
  | Network id | 256 |
  | `reasonSample` (200 characters, `enforced` records only) | 800 |
  | Keys, numbers, enums and punctuation | about 250 |
  | **Total** | about 1.95 KB |

  200 such records come to about 390 KB, which is under the 512 KiB cap. A
  typical record is about 250 bytes, so a full typical file is about 50 KB.

  **What save writes, load accepts.** This is the `rule_hits_file` rule
  (`cache/rule_hits_file.rs:29-37`). After trimming by count and age, the
  writer serialises the file. While the result is over 512 KiB, it drops the
  oldest record and serialises again. A file the bridge wrote is therefore never
  one its next load refuses as oversized. A test pins this with a property test
  over maximum-length fields.

- **Shape:**

  ```json
  {"v":1,"nextSeq":1043,"networkIds":{"enabled":false,"consentTextId":null,"acceptedMs":null},
   "records":[{"seq":1042,"atMs":1766140000000,"kind":"activated",
     "from":{"id":"office","name":"Office"},"to":{"id":"home","name":"At Home"},
     "trigger":"network","network":null,"actorUid":null,
     "enforcement":null}]}
  ```

  `network` is `null` unless the owner enabled network recording (OD1), in
  which case it holds the capped, sanitised id. `droppedBefore` appears on a
  record only when it is non-zero. `networkIds` is the consent record for that
  setting, in the same file.

- **Unknown fields are ignored and a higher `v` is refused**, as
  `rule_hits_file` does.

### Record kinds and triggers

| `kind` | Written at | `trigger` values |
|---|---|---|
| `activated` | `activate_inner` (`mod.rs:360`), **only when the active id changes**. `activate` (`:335`) calls it unconditionally, so `activate_inner` needs its own check against `store.get_active()` before `set_active` | `manual` (from `activate`), `network` (from `on_network_observed`) |
| `deactivated` | `deactivate_inner` (`:373`), when something was active | `manual` (from `deactivate`) |
| `deactivated` | **`delete_profile` itself** (`mod.rs:272-289`), in its `was_active` branch. It never calls `deactivate_inner`: it resets statuses and broadcasts directly. The profile's name is captured from the `get_profile` that already computes `was_active`, **before** `store.delete_profile` removes it | `profileDeleted` |
| `manualChoiceCleared` | `on_network_observed`, when a different network clears a held manual choice (`mod.rs:504`) | `network` |
| `startup` | bridge start, once the store is read | `startup`, recording the active profile restored from the store, so a gap across restarts is visible |
| `enforced` (phase 4) | first pass after an activation in which no wanted rule is still `Pending`, or 30 s after activation, whichever comes first | `enforcement`, with `{"installed":n,"notEnforced":n,"pending":n,"reasonSample":"…"}` |
| `cleared` | `profileAuditClear`, as the one record of the emptied log (in memory only when the file could not be written) | `manual`, with `actorUid` |

`from` and `to` are `{id, name}` or `null`. Names are captured at
transition time, so a later rename does not rewrite history. Re-activating the
already-active profile writes nothing: from the network path
`on_network_observed` already returns early (`:515-518`), and from the manual
path the explicit check in `activate_inner` does the same (the manual choice is
still saved, as today).

**Actor uid:** `ActivateProfile`, `DeactivateProfile`, `DeleteProfile` and
`ProfileAuditClear` gain a `#[serde(skip)] sender_uid: Option<u32>`, stamped by
`ws_server` like `SetFilteringPaused`. Network and startup records carry `null`. In-process
senders (tests, CLI) carry `null`.

### Write path

1. The record is built **inside `switch_lock`**, so its order matches the order
   of transitions.
2. It is pushed with `try_send` onto a bounded `tokio::sync::mpsc` channel
   (capacity 32) feeding one writer task. **No blocking file I/O runs on the
   async path** (`state_file::write` fsyncs twice).
3. The writer appends to its in-memory ring, trims by count and age, serialises
   (dropping the oldest records until the result fits 512 KiB) and calls
   `state_file::write` inside `spawn_blocking`.
   Several queued records are coalesced into one write.
4. If the channel is full, the record is dropped and an in-memory counter is
   incremented. **The next record that is queued carries `droppedBefore: n`**
   (and the counter resets only once a record carrying it is queued), so the
   marker is persisted in the file and survives a restart. The reply's
   `droppedSinceLoad` is the in-memory count since the bridge started, and
   starts at 0 after a restart. The GUI shows "Some changes were not recorded"
   when either is non-zero for the records it shows. Transitions are rare:
   auto-switching waits 5 s for a network to settle, so a full channel means
   something is wrong.
5. **Clear is not a droppable record.** `profileAuditClear` goes to the writer
   on a **separate priority command channel** that the writer polls first
   (`select!` with `biased`). The handler awaits the send (with a 5 s timeout,
   then `unavailable`) and then awaits the writer's answer over a oneshot. The
   writer discards its ring and every record queued before the command,
   resets both drop counters, writes a file holding the single `cleared`
   record (keeping the `networkIds` setting; a replaced bad file starts with it
   off), and only then answers. A record queued after the command is appended
   after it.

**Atomicity and crash behaviour.** `state_file::write` leaves either the old
file or the new one. A crash loses at most the records still queued, which is
stated in the GUI help text. A coalesced write rewrites the whole file: about
50 KB typically and at most 512 KiB, at transition frequency. That is
acceptable, and it is why the record cap is small.

### Failure states

| Situation | Behaviour | Reported as |
|---|---|---|
| No state directory (in-memory profiles, dev without storage) | Ring in memory only | `persistent: false` |
| File missing | Start empty | normal |
| File unreadable, oversized, foreign-owned, symlink or bad JSON | **Leave the file alone** (rule-hits precedent). Keep records in memory, and do not write to the file this run | `persistent: false`, `reason: "the saved profile history couldn't be read"` |
| Write fails | Keep in memory, retry at the next record, one `warn!` naming the error kind only | `persistent: false` until a write succeeds |
| Higher `v` | As unreadable | as unreadable |
| **Clear**, file is a bridge-owned regular file that cannot be used (oversize, bad JSON, higher `v`) | The ring is cleared and the file is **replaced** by a one-record file through `state_file::write` (the user asked for it to be gone). A higher-`v` file may hold records a newer bridge wrote, and the confirmation says Clear removes them | `cleared: true` |
| **Clear**, file is unsafe (symlink, foreign owner, hard link, FIFO) | The ring is cleared. The file is **left untouched**, as for any write | `cleared: false`, `reason: "the saved profile history couldn't be cleared"` |
| **Clear**, write fails | The ring is cleared, the file stays as it was | `cleared: false`, same reason |

Logs never contain record contents, network ids or names. They contain only
the error kind.

### Wire messages

The capability string is **`profileAuditV1`**, added to `advertised()`
(`crates/snitchwatch-bridge/src/bridge_capabilities.rs:78-92`) and its pinned
test.

```json
{"action":"profileAudit","requestId":"pa-1","beforeSeq":null,"limit":50}
{"action":"profileAuditClear","requestId":"pa-2"}
{"action":"profileAuditNetworks","requestId":"pa-3","enabled":true,"consentTextId":"profile-audit-networks-v1"}
```

- **Replies go to the asking connection only**, through its `ReplyTo`
  (`ws_messages/reply_to.rs:10`, stamped in `stamp_reply`, `ws_server.rs:656`),
  never the broadcast, because a page can carry network names.
- `profileAuditNetworks` turns network recording on or off. Enabling needs the
  consent text id and records `acceptedMs`. **Disabling blanks the stored
  network ids** (the file is rewritten with `network: null`) and stops
  recording them.
- **Debug is a fixed string.** The fallback `redacted_message_debug` prints the
  whole serialised payload (`ws_messages.rs:807-866`), and a page carries
  profile and network names. The new variants get explicit arms:
  `ClientMessage(ProfileAudit)` and `ServerMessage(ProfileAudit)`.

- `limit` is in `1..=100` and defaults to 50. `beforeSeq` pages backwards.
- Unknown fields are refused.

Reply:

```json
{"action":"profileAudit","requestId":"pa-1","outcome":"page",
 "records":[ … newest first … ],"nextBeforeSeq":992,
 "persistent":true,"reason":null,"droppedSinceLoad":0,"recordsKept":200,"maxAgeDays":90}
```

Other outcomes are `cleared` (with `cleared: bool` and a static `reason`, see
the failure table), `networks` (the setting after a `profileAuditNetworks`),
`invalidRequest` and `unavailable`. `unavailable` means only that the writer
task is gone, or that a clear could not reach it within 5 s; an unreadable file
still pages from memory. `droppedSinceLoad` is the in-memory count since the
bridge started (write path, step 4).

**No push message.** The GUI re-requests the first page when it receives
`ProfileChanged`. That keeps the old-client surface unchanged: an old client
never sees a new server message.

### GUI surface

- A "Recent changes" section on the Profiles page, collapsed by default, shown
  only with `profileAuditV1`.
- Rows, newest first, each with a relative and an absolute time:
  - "*Office* → *At Home*: automatic" (with `, network "HomeNet"` only when
    network recording is on);
  - "*At Home* → none: you (uid 1000)";
  - "Manual choice released: moved to another network" (with the network name
    only when network recording is on);
  - "Rules installed: 12 installed, 1 not installed (reason…)".
- Gaps are labelled honestly:
  - a `startup` record after a long silence reads "Snitchwatch started;
    *At Home* was active";
  - a record with `droppedBefore`, or `droppedSinceLoad > 0`, reads "Some changes were not recorded".
- **Clear history**, behind a confirmation, sends `profileAuditClear`. The
  result is a log containing a single `cleared` record, or, on `cleared:
  false`, the reason in plain words.
- A "Record network names" switch with a consent sheet. The sheet says that
  network names show where the computer has been, that every user of the
  computer who can open Snitchwatch can read them, and that switching it off
  erases the stored names.
- Help text: what is kept (200 changes, 90 days), where it is kept (the
  bridge's private state directory), and whether network names are included.

## Alternatives rejected

| Alternative | Why rejected |
|---|---|
| A `transitions` table in `profiles.sqlite3` | Bumps `SCHEMA_VERSION` from 2 to 3, so an older bridge after a rollback refuses the **whole profile store** with `NewerSchema` (`store.rs:131-133`) and loses profile enforcement, not just the audit |
| Write to the history database | History is opt-in and off by default, with its own consent, lifecycle and clear semantics. A profile audit must work with history off |
| journald only (`info!` lines) | The GUI cannot read the system journal, nothing bounds or clears it from the app, and `deactivate_inner` has no line today anyway |
| JSONL append-only file | No append primitive in `state_file`. A crash can leave a torn last line, and rotation would be new code. Its smaller write amplification does not matter at transition rates |
| Hash-chained records | A same-uid attacker recomputes the chain. Without an external anchor it adds code and a false sense of integrity |
| Log every enforcement pass | Passes run after every daemon rules snapshot, so most would be identical. One `enforced` summary per activation is the useful fact |

## Test plan

**Doubles:**
- `ProfileStore::open_in_memory` (`profiles/store.rs:125`);
- the fake network watcher (`profiles/test_helpers.rs`,
  `FakeNetworkWatcher`) driving `on_network_observed`;
- `NoopProfileRuleSink`, or a scripted sink, for enforcement outcomes;
- a tempdir state directory.

There is no NetworkManager, no D-Bus and no live daemon.

1. **Unit tests, transitions** (`profiles/audit_tests.rs`). One record per
   site with the right `kind` and `trigger`: manual activate, manual
   deactivate, deleting the active profile, a network that clears the choice
   and then auto-activates (two records, in order), a non-matching network (no
   record), and re-activating the same profile (no record).
2. **Ordering under concurrency.** A manual activate racing
   `on_network_observed`: the record order equals the final state's order,
   because both hold `switch_lock`.
3. **Bounds.** 201 records leave 200; a 91-day-old record is dropped at load;
   long names and network ids (with recording on) are cut and sanitised (bidi
   and control characters removed). **With recording off, a canary network id
   fed to `on_network_observed` is absent from the file bytes**, and switching
   recording off blanks ids already stored. A property test over maximum-length fields, including
   4-byte characters and escaped `"` and `\`, checks that every file the writer
   produces is at most 512 KiB **and is accepted by the reader**, so what save
   writes, load accepts.
4. **File safety**, mirroring the state-file tests: mode 0600 after write; a
   symlink, FIFO, hard link, foreign owner or oversize file is refused and
   **left byte-identical**; a higher `v` is refused. **Clear cases, separately:**
   a bridge-owned oversize, bad-JSON or higher-`v` file is replaced by a
   one-record file (`cleared: true`); a symlink, FIFO, hard link or foreign
   owner file is left byte-identical and the reply is `cleared: false` with
   the static reason.
5. **Crash atomicity.** Fail before the rename (the existing temp-file test
   pattern): the old file is intact and the stray temp file is ignored.
6. **Back-pressure.** The writer is stalled **inside its first write**, after it
   has taken record 1 off the channel. Then 40 transitions are offered:
   record 1 is held by the writer, 32 fill the channel, so **33 are accepted
   and 7 dropped**. Once the writer is released, the next transition's record
   carries `droppedBefore: 7`; after a restart that marker is still in the
   file, and the in-memory `droppedSinceLoad` is 0. **Clear under pressure:**
   with the record channel full, `profileAuditClear` still completes and
   leaves exactly one `cleared` record.
7. **Protocol test** (`tests/bridge_protocol_test/`, real bridge, isolated
   `XDG_RUNTIME_DIR`). Send `ActivateProfile` over WS, then `profileAudit`:
   one `activated` record with `actorUid` equal to the test process uid and
   `trigger: "manual"`. `profileAuditClear` leaves one `cleared` record. Old
   decoders still accept the acknowledgement (the existing
   `a_v0_1_1_client_still_accepts_the_acknowledgement` test). **A second
   session never sees the first one's `profileAudit` page.**
   `format!("{message:?}")` of a page that carries canary names is exactly
   `ServerMessage(ProfileAudit)`, and of a request `ClientMessage(ProfileAudit)`
   (model: `history_control_wire.rs:267` and `:284`).
8. **Enforcement summary (phase 4).** With `tests/mock_opensnitchd`'s loader
   responder (`spawn_loader_responder`, `tests/mock_opensnitchd/src/loader.rs:274`)
   answering `CHANGE_RULE`, assert one `enforced` record with the right counts.
   Also cover a refusing daemon and the 30 s timeout path, using paused tokio
   time.
9. **Kirigami.** A QML test of the section with demo data: newest first,
   gap and drop labels, keyboard reachability, and the clear confirmation.
   Plus a screenshot.

## Risks

- **Location privacy.** The network id is the reason the log is useful and also
  its biggest exposure. It is off by default and consent-gated (OD1, OD6).
- **Multi-user visibility.** Every `snitchwatch-ui` member reads every entry,
  consistent with profiles and history D10. Restricting reads by uid is a new
  model (OD6).
- **Clock changes.** `atMs` is wall-clock time. A clock jump can reorder times
  while `seq` stays monotonic, so the GUI sorts by `seq` and shows the time
  as recorded.
- **Rollback.** An older bridge ignores `profile_audit.json` entirely. The
  file is not read and not deleted. A later upgrade resumes it, and the gap
  shows as a `startup` record.
- **Scope creep into R07.** Edits are deliberately not logged. If the owner
  wants them, that is a separate design with snapshots.

## Phased PR breakdown

| PR | Scope | Files | Conflict hotspots |
|---|---|---|---|
| P07-1 | Audit module, file, writer task, hooks at the transition sites, `sender_uid` stamping. No wire | new `profiles/audit.rs`, `profiles/audit_tests.rs`; `profiles/mod.rs` (`delete_profile` `:272-289`, with its name capture before `store.delete_profile`; `activate_inner`'s change check, `:335-384`; `:476-520`); `ws_messages.rs` (`ActivateProfile`, `DeactivateProfile`, `DeleteProfile` and `ProfileAuditClear` gain a skipped field); `ws_server.rs` (stamping); `crates/snitchwatch-bridge-cli/src/profile_storage.rs` (path wiring) | `profiles/mod.rs` (any profile work); `ws_messages.rs` client enum (shared with C06, H03, O04) |
| P07-2 | Wire (including `profileAuditNetworks`, the priority clear path and `ReplyTo` stamping), capability, protocol test | new `ws_messages/profile_audit_wire.rs`; `ws_messages.rs` (enums and the fixed-string `Debug` arms, `:807-866`); `ws_server.rs` (`stamp_reply`, `:656`); `bridge_capabilities.rs` and its test; translator dispatch; `tests/bridge_protocol_test/profile_audit.rs` | the `bridge_capabilities.rs` pinned list (land after or before C06-2, H03-2, O04-3, never in parallel) |
| P07-3 | GUI section and clear | `qml/ProfilesPage.qml`; `src/profiles*.rs` / `profiles_model.rs`; `src/demo.rs` | `ProfilesPage.qml` |
| P07-4 (optional) | `enforced` summary records | `profiles/mod.rs` (`record_statuses`), `profiles/audit.rs`; tests with the mock loader | `profiles/mod.rs`, `enforcer.rs` |

P07-1 touches filesystem state, so it gets the Codex second review in addition
to the adversarial review.

## Owner decisions

| # | Decision | Recommendation |
|---|---|---|
| OD1 | Record network ids (SSID or connection name) | **Off by default; recorded only after a consent-gated opt-in** (`profile-audit-networks-v1`), capped at 64 characters and sanitised. An SSID history is a location history. With it off, a network-triggered record still names the profile that matched, which is what explains an automatic switch. Alternatives: record the id only for profile-matched activations (the matcher already names that network), or record a per-install HMAC so the GUI can say "same network as before" without a name |
| OD2 | On by default | **Yes**, without network ids, with the bounds above and a Clear button. It does record new facts (times, triggers, who switched), though no network names, so the page says what is kept |
| OD3 | Retention | **200 records and 90 days** |
| OD4 | Record actor uid on manual changes | **Yes** (`SO_PEERCRED`, the same source as the pause log) |
| OD5 | Allow clearing from the GUI | **Yes**, leaving one `cleared` record that names the uid. Clear is a priority command that cannot be dropped, and reports `cleared: false` with a reason when the file is unsafe |
| OD6 | Restrict reads by uid | **No for v1.** Consistent with profiles and history D10. Revisit with history's uid-scoped reads |
| OD7 | `enforced` summary records | **Yes, as phase 4**, one per activation, settled or after 30 s |
| OD8 | Log profile edits | **No.** That is R07 (revision history with snapshots) |
