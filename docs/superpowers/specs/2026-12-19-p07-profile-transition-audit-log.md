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
| Profile ids and names | User-authored labels ("Home", "Client X office"). **With a network matcher, a name plus a time reveals location even when network ids are off** (OD9) |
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
only after a consent-gated opt-in.

**Network ids off does not mean location off.** A profile with a network
matcher (an SSID, say) is "the profile for that place". A record that says
*Office → At Home, automatic* therefore tells every reader that the computer
joined the network *At Home* matches, and when, even though no network name is
stored. The profiles and their matchers are already visible to the same
readers; the **timeline** is what is new. The Profiles page and the
consent text for the log say this plainly, in these words: "Automatic switches
name the profile that matched. If a profile is tied to a place, the history
shows when you were there, even with network names off." Whether to keep
profile ids and names on automatic records unless the network opt-in is on is
an owner decision (OD9), with a recommendation.

The Profiles page also says that recent changes are kept, how many, whether
network names are included, and that they can be cleared.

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
  {"v":1,"nextSeq":1043,"networkIds":{"enabled":false,"consentTextId":null,"acceptedMs":null,"acceptedByUid":null},
   "records":[{"seq":1042,"atMs":1766140000000,"kind":"activated",
     "from":{"id":"office","name":"Office"},"to":{"id":"home","name":"At Home"},
     "trigger":"network","network":null,"actorUid":null,
     "enforcement":null}]}
  ```

  `network` is `null` unless the owner enabled network recording (OD1), in
  which case it holds the capped, sanitised id. `droppedBefore` appears on a
  record only when it is non-zero. `networkIds` is the consent record for that
  setting, in the same file. `acceptedByUid` is the stamped peer uid of the
  session that turned it on (`null` if unknown), as in C06's
  `process_details.json` ([C06 OD7](2026-12-19-c06-process-tree-and-args.md)),
  so another user's GUI can say "turned on by uid N".

- **Unknown fields are ignored and a higher `v` is refused**, as
  `rule_hits_file` does.

### Record kinds and triggers

| `kind` | Written at | `trigger` values |
|---|---|---|
| `activated` | `activate_inner` (`mod.rs:360`), **only when the active id changes**. `activate` (`:335`) calls it unconditionally, so `activate_inner` needs its own check against `store.get_active()` before `set_active`. **The check gates only the audit record.** A re-activation must still run `set_active`, `reset_statuses`, `request_enforcement`, the `info!` line, the broadcast and `changed()` exactly as `:360-371` does today (re-activating is how a user resets the statuses and re-triggers a pass). A test pins that | `manual` (from `activate`), `network` (from `on_network_observed`) |
| `deactivated` | `deactivate_inner` (`:373`), when something was active | `manual` (from `deactivate`) |
| `deactivated` | **`delete_profile` itself** (`mod.rs:272-289`), in its `was_active` branch. It never calls `deactivate_inner`: it resets statuses and broadcasts directly. The profile's name is captured from the `get_profile` that already computes `was_active`, **before** `store.delete_profile` removes it | `profileDeleted` |
| `manualChoiceCleared` | `on_network_observed`, when a different network clears a held manual choice (`mod.rs:504`) | `network` |
| `startup` | bridge start, once the store is read | `startup`, recording the active profile restored from the store, so a gap across restarts is visible |
| `enforced` (phase 4) | first pass after an activation in which no wanted rule is still `Pending`, or 30 s after activation, whichever comes first | `enforcement`, with `{"installed":n,"notEnforced":n,"pending":n,"reasonSample":"…"}` |
| `cleared` | `profileAuditClear`, as the first record of the emptied log, followed by any transition recorded after the Clear (in memory only when the file could not be written) | `manual`, with `actorUid` |

`from` and `to` are `{id, name}` or `null`. Names are captured at
transition time, so a later rename does not rewrite history. Re-activating the
already-active profile writes nothing: from the network path
`on_network_observed` already returns early (`:515-518`), and from the manual
path the explicit check in `activate_inner` does the same for the **record
only**: the manual choice is still saved and the rest of `activate_inner` still
runs, as today.

**Actor uid:** `ActivateProfile`, `DeactivateProfile` and `DeleteProfile` (P07-1)
and the new `ProfileAuditClear` and `ProfileAuditNetworks` (P07-2) gain a
`#[serde(skip)] sender_uid: Option<u32>`, stamped by `ws_server` in
`stamp_sender` (`ws_server.rs:702`) like `SetFilteringPaused`. Network and
startup records carry `null`. In-process senders (tests, CLI) carry `null`.

`DeactivateProfile` is a **unit variant** today (`ws_messages.rs:647`), so
giving it a field turns it into a struct variant. It must still decode from the
bare `{"action":"deactivateProfile"}` that every client sends; the existing
round-trip in `ws_messages/profile_message_tests.rs:128` is the pin. The change
touches these sites (the definition at `ws_messages.rs:647` aside):
`profile_storage.rs:156`, `profile_message_tests.rs:128`, `translator/upstream.rs:92`,
`:230` and `:314`, `snitchwatch-kirigami/src/bridge_dispatch/tests.rs:344`,
`snitchwatch-kirigami/src/profiles_model.rs:281` and
`snitchwatch-bridge-cli/tests/profile_enforcement.rs:243`. The manager's
`activate`, `deactivate` and `delete_profile` take the actor as a parameter, so
`upstream::handle_profile_action` passes it through.

### Write path

1. The record is built **inside `switch_lock`**, so its order matches the order
   of transitions. The producer allocates its `seq` there too, from an
   in-memory counter **seeded with the loaded file's `nextSeq`** (1 for a
   missing file), and stamps the record with the **producer epoch**, read from
   an `AtomicU64` shared with the writer. The epoch lives in memory only and is
   never written to the file. The phase-4 `enforced` record (built in
   `record_statuses`, outside the transition path) takes its `epoch` and `seq`
   the same way: it takes `switch_lock` for those and for the `try_send`, and
   holds it for no waiting work. **`record_statuses` is a sync function that
   holds the std `statuses` mutex, and `switch_lock` is a tokio mutex, so the
   `switch_lock` is taken in the async `enforce()`, after
   `rule_sink.apply().await` and before `record_statuses`, and held across that
   sync call. The lock order is `switch_lock`, then `statuses`, everywhere
   (issue #485 M1).** `pass_lock` is only ever taken by `enforce()` and
   outside `switch_lock`, so no path takes `pass_lock` while holding
   `switch_lock`. P07-1c makes this change (behaviour-neutral; no record is
   written there until P07-4).
   The seq counter is one shared `AtomicU64` that the producers and the writer
   both draw from, so a seq the writer needs for itself (step 5, disable on an
   unusable file) cannot collide with a producer's.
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
5. **Clear, network recording on and network recording off are commands, not
   records, and cannot be dropped.** They go to the writer on a separate
   **priority channel** (capacity 4) that the writer polls first (`select!`
   with `biased`). Page reads use **their own read channel** (capacity 8,
   `try_send`, `busy` when full) that the writer polls after the priority
   channel, so reads never take priority slots and a flood of reads cannot
   refuse a Clear. The handler (which runs on its own task, see "Routing and
   back-pressure"):
   1. takes `switch_lock`, **only for non-waiting work**, with the **5 s timer
      already running** (`timeout(5 s, switch_lock.lock())`, so a lock held
      by a slow transition ends in `unavailable`, not in an unbounded wait).
      One critical section does all of: bump the epoch,
      `E = epoch.fetch_add(1) + 1`; allocate the `seq` of the
      `cleared` record (Clear); `try_send` the command carrying `E` (and
      that record); and **only after the `try_send` succeeded, flip the
      producer's `AtomicBool` network mirror** (on and off commands). A full
      channel answers `busy` with the epoch, the seq and the mirror untouched
      (the slot is reserved with `try_reserve` first, so nothing is undone).
      The writer-facing command API (`AuditHandle::enable_networks`, `clear`,
      `disable_networks`) does all of this inside the handle's own producer
      mutex (a std mutex, never held across an `await` or I/O) and returns the
      pending answer, so the handler (P07-1d) cannot get the order wrong.
      Records are built only under that mutex (and the manager's `switch_lock`), so no record
      can be built with an epoch of at least `E` and the old mirror value;
      every record built afterwards has an epoch of at least `E` and a `seq`
      above the `cleared` record's, and two concurrent commands reach the
      writer in epoch order;
   2. **A full priority channel answers `busy` at once** for Clear and
      network recording **on**, and a uid may have only one of them
      outstanding (a per-uid cap of 1, besides the per-connection cap of 4
      below), so one busy user cannot take every slot. **Network recording
      off is never refused for room:** in the same critical section it also
      stores `off_epoch = max(off_epoch, E)` in an `AtomicU64`, registers a
      waiter holding **its own `E`** and wakes the writer (`Notify`). The
      waiter list is **capped at 16 entries, whatever the number of
      connections**. A disable that finds it full is not refused: it
      **coalesces onto the newest entry**, raising that entry's `E` to its own
      and sharing the entry's answer (each entry answers through a `watch`, so
      any number of requests can hold a receiver without growing the list).
      The writer checks `off_epoch` before every
      other source, so a busy or flooded priority channel cannot keep a
      disable from happening. Nothing waits for room (the lock is held for a
      few instructions, never across an `await` on the writer);
   3. awaits the writer's answer over a oneshot **under the same 5 s
      timer**. On timeout the reply is `unavailable`, which means "result
      unknown": the GUI re-requests the first page to see what happened.

   **The writer applies the epoch, with two separate floors.**
   - **Clear sets the drop floor**, `drop_floor = max(drop_floor, E)`. It
     discards the ring records and the queued records whose epoch is **below**
     the floor, **keeps those at or above it**, and drops any record below the
     floor that arrives later. It inserts the `cleared` record **by `seq`**, so
     a transition built after the Clear (whatever it already sat in the ring
     as) is listed after it. The result is the `cleared` record followed by the
     records kept. A transition built after the user pressed Clear survives,
     and one built before it, arriving late, does not come back. Without the
     stamp, "discard everything queued" would erase a transition that happened
     after the Clear.
   - **Network recording off** sets `enabled: false` and **strips `network`
     (only) from every record currently in the ring, in the queue and in the
     file, whatever its epoch**. It **deletes no record**. A record built
     before the epoch bump, or coalesced or read by the writer before the
     command, is stripped like the others. The writer keeps
     **`applied_off_epoch`**. Each application reads `V = off_epoch` **before**
     it strips and writes, sets `applied_off_epoch = V`, and answers
     **only the waiters whose own `E <= V`** (`erased` per the failure table).
     A waiter with a higher `E`, registered while the write ran, stays queued
     for the next application, so no disable is answered by a write that
     started before it. The writer compares `off_epoch` with
     `applied_off_epoch` at the top of every iteration **and again just before
     it handles any priority command**: `Notify` is only a wake-up, not a
     level check.
   - **Network recording on** sets `enabled`, `consentTextId`, `acceptedMs` and
     `acceptedByUid`, and sets `on_epoch = max(on_epoch, E)`. `on_epoch` starts
     at 0 (a file that loads with `enabled: true` keeps it). **An enable whose
     `E < applied_off_epoch` is a no-op answered with the current state**
     (`enabled: false`, `erased: null`): a disable with a higher epoch has
     already been applied, and the enable must not turn recording back on
     behind it (issue #485 H; the file, the mirror and the answer would
     otherwise disagree, and the next start would record SSIDs again). An
     enable with a higher epoch than the disable applies as usual.
   - **The keep rule, for every record the writer appends or reads later:** a
     record keeps `network` only if recording is on in the writer **and** its
     epoch is at least `on_epoch`. Anything else is stripped. That covers
     disable, record, enable: a record built before the disable that reaches
     the writer after the enable has an epoch below `on_epoch`, so its id is
     stripped and cannot reappear.
   - Each command resets what it must, writes the file, and only then answers.
     Clear also writes the `cleared` record and
     the kept records with the `networkIds` setting (a replaced bad file starts
     with it off). **Clear resets both drop counters in its producer critical
     section** (step 5.1), not in the writer: every change to the counters is
     then made under one mutex, so a reset cannot land between a record's read
     of the count and its subtraction, and a record lost after the Clear
     stays reported.
6. **The writer is the authority on `network`.** The producer may read an
   `AtomicBool` mirror of the setting (flipped inside the producer mutex,
   after the command was accepted, step 5)
   and leave the id out when it is off, but it is only an optimisation. The
   writer applies the keep rule to **every** record it appends, to the ring
   and to the file. It applies the rule when it merges the records it has read
   into the ring, after it has drained the priority commands queued at that
   point, so a record built after an enable that the writer happens to read
   first is not stripped by a command it has not yet seen. The writer may
   **over-strip but never under-strips**: a Clear or a disable merges the
   records it holds at once, so a record built after an enable that is queued
   behind a Clear can lose its id. A lost id is the safe direction. A transition racing a disable therefore cannot leave a
   name behind, and `erased: true` is sent only after the writer has stripped
   everything it holds and written the file.

### Routing and back-pressure

The loop in `crates/snitchwatch-bridge-cli/src/lib.rs` (`:562-`) also carries
prompt verdicts (`upstream::apply`, `VerdictApplied` at `:698`). It runs the
profile messages **inline**: `is_profile_message` (`profile_storage.rs:149`)
then `profile_actions::handle(...).await` (`lib.rs:643-644`). An `await` on the
writer there would let a stalled writer (a full disk, a slow `fsync`, a flood of
clears) hold up verdicts, and with `DefaultAction: allow` (settled decision 5) a
prompt that is not answered lets the connection through, so a stalled loop can
let intended denies through.

- **Transition messages** (`ActivateProfile`, `DeactivateProfile`,
  `DeleteProfile`) stay on today's inline path. They only `try_send` a record
  (step 2) and so add no wait.
- **`ProfileAudit`, `ProfileAuditClear` and `ProfileAuditNetworks` are not added
  to `is_profile_message`.** Adding them would put them back on the inline path.
  They get their own router, `profile_audit.try_route(msg)`, in the `try_route`
  chain (`lib.rs:562-579`, before the `is_profile_message` branch at `:643`). It
  lives in the `snitchwatch-bridge` crate (so it can use `ReplyTo`'s
  crate-private slot reservation) and **never waits**, like
  `RuleCommands::try_route` (`snitchwatch-bridge-cli/src/rule_commands.rs:183`:
  "Never waits: replies are awaited on tasks of their own"). It `tokio::spawn`s
  one task per request. **All three** handlers are spawned, the page read
  included, because a page is read from the writer's ring over a oneshot too.
- **A timeout on every oneshot wait:** 5 s, then `unavailable`.
- **In-flight cap.** At most **4 audit requests per connection**, counted by a
  new **`audit_in_flight: Arc<AtomicUsize>`** that `ReplyTo` carries beside
  `stalled` (`ws_messages/reply_to.rs:10-13`; clones share it, so the count is
  per connection). O04's `supportBundle` has its own, separate
  `bundle_in_flight` counter, so the two caps do not eat into each other. The router takes an RAII guard before spawning and the task drops
  it on every exit, including the timeout. A fifth request is answered `busy`.
  It reserves its reply slot first with `ReplyTo::try_reserve_slot`
  (`reply_to.rs:43`; precedent `ws_server/history_control.rs:216`). **With no
  slot the request is dropped and gets no reply**: the router runs in the
  bridge-cli consumer and cannot end the connection's loop, which is what
  `history_control` does. A client that never reads therefore cannot make tasks
  pile up.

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
| **Clear**, file is a bridge-owned regular file that cannot be used (oversize, bad JSON, higher `v`) | The ring is cleared and the file is **replaced** by a file holding the `cleared` record (and any record kept) through `state_file::write` (the user asked for it to be gone). A higher-`v` file may hold records a newer bridge wrote, and the confirmation says Clear removes them | `cleared: true` |
| **Clear**, file is unsafe (symlink, foreign owner, hard link, FIFO) | The ring is cleared. The file is **left untouched**, as for any write | `cleared: false`, `reason: "the saved profile history couldn't be cleared"` |
| **Clear**, write fails | The ring is cleared, the file stays as it was | `cleared: false`, same reason |
| **Network recording off**, file usable | Every record in the ring and the file blanked of network ids (any epoch), `enabled: false` | `erased: true` |
| **Network recording off**, file is a bridge-owned regular file that cannot be used | Ring blanked, the file **replaced** by a file holding the `cleared` record, as for Clear (names cannot be told apart in a file that cannot be read, and the confirmation says so). The writer draws that record's `seq` from the shared seq counter and stamps it with the application's `V` as its epoch; its `actorUid` is the uid of the newest disable it answers | `erased: true` |
| **Network recording on** with `E < applied_off_epoch` | Nothing changes, nothing is written | the current state, `enabled: false`, `erased: null` |
| **Network recording off**, file is unsafe, or the write fails | Ring blanked, recording stopped, the file **left untouched** | `erased: false`, `reason: "the saved network names couldn't be erased"` |

**Clear and disable run the read-side check first.** `state_file::write`
refuses only a non-regular file (`state_file.rs:104-108`). It does not check the
owner or the link count, so on its own it would replace a foreign-owned or
hard-linked regular file, which the table above says is "unsafe, left
untouched". Before any replacement the writer therefore stats the existing
path (`symlink_metadata`, no follow) and applies `sqlite_file::file_problem`
(regular, owned by the bridge's euid, one link), the same check `check_facts`
makes on reads (`state_file.rs:148`). A problem means "unsafe". The mode and
the size are deliberately **not** reasons to refuse here: a bridge-owned file
that is group-writable or oversize is replaceable, and the new file is 0600.
The window between the check and the rename is inside a 0700 directory owned
by the bridge, so it is not reachable by the other users this design is about.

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
  consent text id and records `acceptedMs` and `acceptedByUid` (the stamped peer
  uid). **Disabling blanks the stored network ids** (the file is rewritten with
  `network: null`) and stops recording them. Any authenticated session may
  change it, as in C06 (OD10).
- `profileAudit`, `profileAuditClear` and `profileAuditNetworks` all run on
  their own tasks under a per-connection in-flight cap (see "Routing and
  back-pressure").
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
 "persistent":true,"reason":null,"droppedSinceLoad":0,"recordsKept":200,"maxAgeDays":90,
 "networkSettings":{"enabled":false,"consent":null}}
```

The optional `networkSettings` snapshot describes the writer state used for the
page. It carries the current consent, including `acceptedByUid`, when present.
A GUI that receives an older page without it can show history and keeps the
network recording controls unavailable until it learns the setting.

Other outcomes are:

- `cleared`, with `cleared: bool` and a static `reason` (see the failure table);
- `networks`, the setting after a `profileAuditNetworks`:
  `{"outcome":"networks","enabled":bool,"consent":{"textId","acceptedMs","acceptedByUid"}|null,"erased":bool|null,"reason":string|null}`.
  `erased` is `true` or `false` after a disable (matching `cleared` for Clear,
  with the same static-reason rule) and `null` after an enable or a read;
- `busy`, when the connection already has 4 audit requests in flight, the
  uid already has a Clear or enable outstanding, the priority channel is full
  (Clear and enable only; a disable is never refused for room) or the read
  channel is full;
- `invalidRequest`;
- `unavailable`. It means only that the writer task is gone, or that its answer
  did not come within 5 s (the result is unknown). An unreadable file still
  pages from memory.

`droppedSinceLoad` is the in-memory count since the bridge started (write path,
step 4).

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
  result is a log that starts with a `cleared` record (followed by any change
  made since), or, on `cleared: false`, the reason in plain words.
- A "Record network names" switch with a consent sheet. The sheet says that
  network names show where the computer has been, that every user of the
  computer who can open Snitchwatch can read them, and that switching it off
  erases the stored names. Switching it off shows the reply's `erased`: when it
  is `false`, the page says the saved names could not be erased and why.
  Another user's GUI shows "turned on by uid N".
- Help text: what is kept (200 changes, 90 days), where it is kept (the
  bridge's private state directory), and whether network names are included.
  It carries the location sentence from "Consent": automatic switches name the
  profile that matched, and a profile tied to a place shows when you were
  there, even with network names off.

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
   recording off blanks ids already stored. **The writer is the authority:** a
   record that carries a canary `network` and is queued while recording is off
   (the producer's flag mirror forced stale) is stripped by the writer, in the
   ring and in the file. **A barrier between the writer's read of a record built after the bump (mirror forced stale, so it carries a canary `network`) and its read of the off command:** the reply is `erased: true`, and the canary is absent from the ring, from the page reply and from the file bytes. **Disable, record, enable:** a record built before the disable that reaches the writer after the enable (epoch below `on_epoch`) is stripped, one built after the enable keeps its id, and the canary of the first is absent from the file. **Enable held behind a disable (#485 H):** an enable (lower `E`) is held in the priority channel while a disable (higher `E`) arrives through `off_epoch` and `Notify`; the file and the mirror both say disabled, the enable's answer is the current (disabled) state, the disable is answered `erased: true`, and after a restart no network id is recorded. **Per-waiter `E`:** with the writer held inside its first off-application write, a second disable registers; the first is answered and the second is **not** until the writer applies again. **Waiter cap:** with 16 entries queued, a further disable is accepted and shares the newest entry's answer, while a further enable or clear is not affected. A property test over maximum-length fields, including
   4-byte characters and escaped `"` and `\`, checks that every file the writer
   produces is at most 512 KiB **and is accepted by the reader**, so what save
   writes, load accepts.
4. **File safety**, mirroring the state-file tests: mode 0600 after write; a
   symlink, FIFO, hard link, foreign owner or oversize file is refused and
   **left byte-identical**; a higher `v` is refused. **Clear cases, separately:**
   a bridge-owned oversize, bad-JSON or higher-`v` file is replaced by a
   file holding the `cleared` record (`cleared: true`); a symlink, FIFO, hard link or foreign
   owner file is left byte-identical and the reply is `cleared: false` with
   the static reason. The hard-link and foreign-owner cases are the ones that
   need the writer's own read-side check, because `state_file::write` alone
   would replace them (`state_file.rs:104-108`); the test fails if the check is
   removed. **Disable, the same cases:** a usable file is blanked
   (`erased: true`), an unusable bridge-owned file is replaced, and an unsafe
   file is left byte-identical with `erased: false` and the static reason.
5. **Crash atomicity.** Fail before the rename (the existing temp-file test
   pattern): the old file is intact and the stray temp file is ignored.
6. **Back-pressure.** The writer is stalled **inside its first write**, after it
   has taken record 1 off the channel. Then 40 transitions are offered:
   record 1 is held by the writer, 32 fill the channel, so **33 are accepted
   and 7 dropped**. Once the writer is released, the next transition's record
   carries `droppedBefore: 7`; after a restart that marker is still in the
   file, and the in-memory `droppedSinceLoad` is 0. **Clear under pressure:**
   with the record channel full, `profileAuditClear` still completes and
   leaves a log whose only record is the `cleared` one. **Epoch:** a transition built just after the clear (epoch `E`) that the
   writer reads **before** it reads the command **survives** the clear and is
   listed **after** the `cleared` record (by `seq`), and one built before the
   bump and delivered late is dropped. Run it with a barrier between the
   writer's read of the record and of the command. **Two concurrent clears**
   reach the writer in epoch order and the second does not lower the floor
   (`max`). **Disable keeps history:** a disable strips `network` from every record
   in the ring, the queue and the file whatever its epoch, and deletes no
   record. **A disable is never refused for room:** with the priority channel
   full of clears from other uids, a disable still completes and answers
   `erased: true`. **Mirror order:** an enable refused for a full priority
   channel leaves the epoch, the seq and the mirror untouched; an accepted one
   flips the mirror only after the command is queued.
6a. **Lock order (#485 M1).** An `enforce()` pass whose sink is held inside
   `apply()` does not record its statuses while `switch_lock` is held, and
   records them once it is released; a pass racing `activate` and `deactivate`
   still drops the stale pass. Removing the `switch_lock` from `enforce()` must
   fail the first.
6b. **A stalled writer does not delay a verdict.** This is the test for the
   routing rule. Start the real bridge-cli orchestrator (`run_with_options`)
   with an isolated `XDG_RUNTIME_DIR` and a writer **blocked inside its first
   `state_file::write`** (a gate in the test build's writer, as in test 6).
   Over one WS session send `profileAuditClear` up to the cap and then more:
   the 4 within the cap are accepted and the rest are answered `busy`. Then
   send a prompt verdict (an `ask_rule` from `tests/mock_opensnitchd`
   answered over WS, resolved by `upstream::apply`). Assert, **in real time**
   (paused tokio time auto-advances while the writer sits in `spawn_blocking`,
   so it would prove nothing here), that the verdict is applied and its
   acknowledgement sent within a fixed bound, with the writer still blocked.
   Repeat with `profileAudit` and `profileAuditNetworks`. A variant that routes
   the audit messages through `is_profile_message` must fail it. **The 5 s
   timeout is a separate router unit test**, with paused time and a fake
   writer that never answers: the reply is `unavailable` and the in-flight
   guard is released.
7. **Protocol test** (`tests/bridge_protocol_test/`, real bridge, isolated
   `XDG_RUNTIME_DIR`). Send `ActivateProfile` over WS, then `profileAudit`:
   one `activated` record with `actorUid` equal to the test process uid and
   `trigger: "manual"`. `profileAuditClear` leaves a log that starts with one `cleared` record. Old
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
  its biggest exposure. It is off by default and consent-gated (OD1, OD6). The
  profile name on an automatic activation is a second, weaker channel (OD9).
- **A stalled writer.** The writer is one task and one file. The audit
  handlers therefore never run on the inbound loop that carries verdicts, and
  every wait on the writer has a timeout and a cap (Routing and back-pressure).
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
- **Merge order across C06, P07 and O04 (the `try_route` signature).** O04-1
  changes every router in the `try_route` chain (`lib.rs:562-579`) from
  `try_route(msg)` to `try_route(msg, &Corr)`, through an `Inbound { corr,
  message }` envelope. **O04-1 lands first**, and P07-2's `profile_audit` router
  and C06-2's process-details router are then written with the final
  signature. If O04-1 slips, they land with `try_route(ClientMessage)` and
  O04-1 converts them too (its file list says "every router that exists").
  The `bridge_capabilities.rs` list and the `ws_messages.rs` enums still go in
  one after another, never in parallel.

## Phased PR breakdown

| PR | Scope | Files | Conflict hotspots |
|---|---|---|---|
| P07-1 | Audit module, file, writer task (records, epoch, priority channel, network authority), hooks at the transition sites, `sender_uid` stamping on the **existing** transition messages. **No new wire message** | new `profiles/audit.rs`, `profiles/audit_tests.rs`; `profiles/mod.rs` (`delete_profile` `:272-289`, with its name capture before `store.delete_profile`; `activate_inner`'s change check, which gates only the record, `:335-384`; `:476-520`); `ws_messages.rs` (`ActivateProfile`, `DeleteProfile` and the `DeactivateProfile` unit-to-struct change gain a skipped `sender_uid`); `ws_server.rs` (`stamp_sender`, `:702`); the `DeactivateProfile` sites: `profile_storage.rs:156`, `ws_messages/profile_message_tests.rs:128`, `translator/upstream.rs:92`, `:230`, `:314`, `snitchwatch-kirigami/src/bridge_dispatch/tests.rs:344`, `snitchwatch-kirigami/src/profiles_model.rs:281`, `snitchwatch-bridge-cli/tests/profile_enforcement.rs:243`; `translator/upstream.rs` (`handle_profile_action` passes the actor); `crates/snitchwatch-bridge-cli/src/profile_storage.rs` (path wiring) | `profiles/mod.rs` (any profile work); `ws_messages.rs` client enum (shared with C06, H03, O04); the Kirigami files above (`profiles_model.rs` is also P07-3's) |
| P07-2 | Wire: `ProfileAudit`, `ProfileAuditClear` (with its skipped `sender_uid`) and `ProfileAuditNetworks` (with `sender_uid` and `acceptedByUid`), the `profile_audit.try_route` router and its spawned handlers, the in-flight cap on `ReplyTo`, `ReplyTo` stamping, capability, protocol tests | new `ws_messages/profile_audit_wire.rs`; `ws_messages.rs` (enums and the fixed-string `Debug` arms, `:807-866`); `ws_messages/reply_to.rs` (the in-flight counter, `:10-13`); `ws_server.rs` (`stamp_sender` `:702`, `stamp_reply` `:656`); **`snitchwatch-bridge-cli/src/lib.rs` (the router goes into the chain at `:562-579`, before the `is_profile_message` branch at `:643`; the audit messages are **not** added to `is_profile_message`, `profile_storage.rs:149`)**; `bridge_capabilities.rs` and its test; translator dispatch; `tests/bridge_protocol_test/profile_audit.rs`; the stalled-writer verdict test (6b) | `lib.rs` chain (shared with C06-2, O04-1); the `bridge_capabilities.rs` pinned list (land after or before C06-2, H03-2, O04-3, never in parallel) |
| P07-3 | GUI section and clear | `qml/ProfilesPage.qml`; `src/profiles*.rs` / `profiles_model.rs`; `src/demo.rs` | `ProfilesPage.qml` |
| P07-4 (optional) | `enforced` summary records | `profiles/mod.rs` (`record_statuses`), `profiles/audit.rs`; tests with the mock loader | `profiles/mod.rs`, `enforcer.rs` |

P07-1 touches filesystem state, so it gets the Codex second review in addition
to the adversarial review.

## Owner decisions

| # | Decision | Recommendation |
|---|---|---|
| OD1 | Record network ids (SSID or connection name) | **Off by default; recorded only after a consent-gated opt-in** (`profile-audit-networks-v1`), capped at 64 characters and sanitised. An SSID history is a location history. With it off, a network-triggered record still names the profile that matched, which is what explains an automatic switch **and which can itself reveal a place (OD9)**. Alternatives: record the id only for profile-matched activations (the matcher already names that network), or record a per-install HMAC so the GUI can say "same network as before" without a name |
| OD2 | On by default | **Yes**, without network ids, with the bounds above and a Clear button. It does record new facts (times, triggers, who switched), and no network names, **but an automatic switch still names the profile that matched, which can reveal when the computer was at a place (OD9)**. The page and the help text say both |
| OD3 | Retention | **200 records and 90 days** |
| OD4 | Record actor uid on manual changes | **Yes** (`SO_PEERCRED`, the same source as the pause log) |
| OD5 | Allow clearing from the GUI | **Yes**, leaving a `cleared` record that names the uid at the start of the log. Clear is a priority command that cannot be dropped and runs on its own task with a 5 s timeout and a per-connection in-flight cap, so a flood cannot stall verdicts. It reports `cleared: false` with a reason when the file is unsafe |
| OD6 | Restrict reads by uid | **No for v1.** Consistent with profiles and history D10. Revisit with history's uid-scoped reads |
| OD7 | `enforced` summary records | **Yes, as phase 4**, one per activation, settled or after 30 s |
| OD8 | Log profile edits | **No.** That is R07 (revision history with snapshots) |
| OD9 | Automatic activations of matcher-based profiles and location | Even with network ids off, a record "*Office* → *At Home*, trigger `network`" tells every reader when the computer joined the network *At Home* matches. **Recommendation: (a) keep the profile id and name on automatic records and say so plainly on the consent page and the help text.** The log exists to answer "why is *Public Wi-Fi* active", which needs the name, and the matchers are already visible to the same readers; only the timeline is new. Alternative (b): while the network opt-in (OD1) is off, record `trigger: "network"` activations as `automatic` **without** the profile ids and names (the row reads "Profile changed automatically"), which closes the gap and loses the explanation. Alternative (c): do not record network-triggered activations at all with OD1 off |
| OD10 | Who may turn network recording on or off | **Any authenticated session**, as in C06 OD7: the setting records `acceptedByUid` and the reply returns it, so another user's GUI can say "turned on by uid N". Turning it **off** is always allowed and erases the stored names. Alternative: only the user that turned it on, which needs an owner model the bridge does not have |
