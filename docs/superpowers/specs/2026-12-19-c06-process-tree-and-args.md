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
  (`crates/snitchwatch-bridge/src/translator/connection.rs:42-96`). The test
  fixture already carries `process_cwd`, `process_args` and `process_tree`
  (`translator/connection.rs:192-196`), but no production code reads them.
  The pid is dropped too.
- **The wire row has no slot for them.** `ConnectionRow` is at
  `crates/snitchwatch-bridge/src/ws_messages/verdict_wire.rs:92-148`. It is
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
    computer (`crates/snitchwatch-bridge/tests/packaging_shape/endpoint_events.rs:32-40`).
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
    (`crates/snitchwatch-bridge/src/translator/display.rs:16-45`). They make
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
| Parent chain | Which shell, terminal, IDE or service launched the program | Pids and parent links are in `/proc/<pid>/stat`. **The executable paths are not `ps`-visible**: the daemon fills each one with `readlink /proc/<pid>/exe` (`vendor/opensnitch/daemon/procmon/details.go:232-240`, `ReadPath` at `:262`), which needs the same ptrace-read access as the cwd readlink (`details.go:172`): the owner or root |
| Environment | Tokens, keys, session cookies | `/proc/<pid>/environ` is mode 0400 and ptrace-gated. **Never forwarded** |

These modes were checked on the development host:
`/proc/1/cmdline` is `-r--r--r--`, `/proc/1/environ` is `-r--------`, and
`readlink /proc/1/cwd` is refused for a non-owner. **Forwarding the cwd, or the
executable paths of the parent chain, to another user therefore discloses more
than `ps` does.** Forwarding arguments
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
2. **Owner-scoped, and fail closed.** Arguments, cwd **and the parent chain**
   are served only when `Some(connection.user_id) == peer_uid`, where
   `peer_uid` is the requesting session's `Option<u32>` from `SO_PEERCRED`.
   - Write the comparison exactly so. There is no `unwrap_or`, no fallback to
     0 and no special case for root.
   - `peer_uid` is `None` when `peer_cred()` fails (`ws_server.rs:190`) and on
     the dev TCP path, which has no peer extension (`ws_server.rs:222`). A
     `None` never equals a uid: every owner-scoped field is withheld
     (`"…:unknownPeer"`).
   - Proto3 `user_id` is a plain `uint32` (`ui.proto:137`), so 0 means either
     root or "the daemon sent nothing". A row with `user_id` 0 is therefore
     served only to a session whose peer uid is `Some(0)`.
   - A peer uid of 65534 (the kernel's overflow uid, which `SO_PEERCRED`
     reports for a uid not mapped into the bridge's user namespace) or
     `u32::MAX` is treated as unknown, so a rootless container's subuid can
     never match a row owned by `nobody`.
   The row's own `process_path` is still broadcast as today, so a session
   that is not the owner can see the path of the process itself, but nothing
   behind it (OD2).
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
GUI ── processDetails{rowId} ──► ws_server stamps peer uid + this
                                 connection's ReplyTo ──► consumer: store lookup,
                                 owner check
    ◄── processDetails{outcome, details} ── that connection's ReplyTo only
```

**Reply path (never the broadcast).** Process details are never put on the
`broadcast` channel that every session receives. The reply is a
per-connection message, routed like the rule-command replies:
- `ws_server` stamps the client message with the peer uid (an arm in
  `stamp_sender`, `ws_server.rs:702`) and with the connection's `ReplyTo`
  (an arm in `stamp_reply`, `ws_server.rs:656`; `ReplyTo` is at
  `ws_messages/reply_to.rs:10`). Both fields are `#[serde(skip)]`.
- The consumer loop in `snitchwatch-bridge-cli/src/lib.rs` (the `try_route`
  chain, `:562-578`) hands the message to the process-details handler, which
  answers with `reply.try_send(ServerMessage::ProcessDetails { … })`.
- A message that arrives with no `ReplyTo` (an in-process sender) gets no
  answer. There is no fallback to the broadcast.
- The alternative of answering inside `ws_server`, as `history_control` does
  (`ws_server.rs:422-426`), needs the store handle in `WsHandles` and touches
  every test that builds one. It is acceptable if the plan prefers it; the
  rule is the same: the connection's own channel only.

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

1. **Bound.** Apply the input caps above before any other work. A token (a
   maximal run of characters that are neither whitespace nor quotes) that
   **touches the 16 KiB cut** is treated as redacted: it is replaced whole by
   `[redacted: cut]`, because its visible head can be the start of a secret
   whose tail was never examined. The price is that a very long argument
   loses its last token.
2. **Display safety that never glues words.** It works on the **raw** text.
   `strip_display_hazards` **deletes** control characters
   (`translator/display.rs:40-44`, newline and tab included), so run first on a
   whole string it would join the two sides of a newline: `sh -c $'cd /tmp\ncurl
   -u me:S3cret https://x'` would become `cd /tmpcurl -u …`, the `curl` row of
   stage 6 would not fire and the password would be shown. Three steps, in this
   order:
   1. **Strip, keeping control whitespace.** The module has its own
      `strip_hazards_keep_whitespace` (a new function: `strip_display_hazards`
      cannot be used here). It keeps `\n`, `\r`, `\t`, `\v` and `\f`; turns U+2028,
      U+2029 and U+0085 into `\n`; removes a complete ANSI CSI sequence as one
      unit; turns every other control character and every non-ASCII whitespace
      character into one space (it can be the only separator between two
      words); and deletes the remaining bidi and format hazards. Amended in the
      PR #493 review: deleting a control character joined `a\0key=`. It runs
      on every argv element. A hazard character **inside** a word (a
      zero-width space in `--pass\u200bword`) is removed, so the
      sensitive-name rules see the real name.
   2. **Stage 3 splits on that whitespace.** An argv element that stage 3 finds
      to be a **command string** (the `-c` string of a shell, an `su -c`,
      `runuser -c`, `ssh` or `env -S` string) is split into words with space
      and every control whitespace character acting as a **separator**
      (a newline is also a command separator, below). A newline in the `-c`
      string is therefore still there when stage 3 looks for it.
   3. **Last step of stage 3, before stage 4: normalise what is left.** In every
      word that is **not** a command string (a plain argv element, or a word
      that came out of a split), each run of control whitespace is replaced by
      **one space**. Spaces inside an element can matter (a `-d '{"user":
      "a", "password": "x"}'` body), so the element stays one word.
   The final output of every field also passes through `strip_display_hazards`,
   which by then has no whitespace to glue. `redact_text` has no argv: it first
   applies step 1 to the **whole line** (which keeps control whitespace, so it
   cannot glue words, and lets a header name such as `Author\u200bization` be
   seen by the next step; amended from "step 1 on each word" in issue #485
   work), then runs the **header rule** (stage 8, first bullet) over the whole
   line, then splits the rest on space and control whitespace **with quotes in
   mind** (single and double quotes group, so `password='a b'` is one word for
   stage 7).
   - **Unbalanced and stray quotes (issue #485, M2).** The quote-aware split
     never fails and never swallows the line: a quote that is never closed runs
     to the end of the text and the split reports `balanced: false`. Because one
     stray apostrophe (`couldn't auth token=S3cret`) or a pair of them
     (`couldn't ... don't`) can also hide words inside a "balanced" quoted
     span, `redact_text` and the shell-string splitter do not trust the
     quote-aware split alone. Whenever the text holds a quote or a backslash character they
     run the stages (4, 5, 7, 8-rest, 9, 10 for `redact_text`; those plus 6 for
     a shell string) over **both** the quote-aware words and a **plain split**
     on space and control whitespace that ignores quotes. A value is hidden if
     **either** pass hides it (the union of the redacted spans), so the result
     over-redacts rather than misses. Inside a word, the `name=value` scanner
     of stage 7 also starts at a quote or any whitespace, so `'password=a` and
     a quoted `"host=h password=x"` are seen.
3. **Unwrap and split commands.** This runs before the per-program table, so the
   table sees the real program.
   - *Wrappers.* When a word's basename is one of `sudo`, `doas`, `env`, `nice`,
     `timeout`, `flatpak-spawn`, `nohup`, `setsid`, `stdbuf`, `ionice`, `chrt`,
     `taskset`, `xargs`, `runuser`, `systemd-run`, `pkexec`, `su` or `ssh`,
     skip its own options and their values (a fixed per-wrapper table, such as `sudo -u USER`, `nice -n N`, `timeout 5s`, `env -u NAME`,
     `stdbuf -oL`, `ionice -c3`, `taskset 0x3`, `runuser -u USER --`,
     `systemd-run --user`) and `NAME=value` words, and use the first remaining
     word as the program. Wrappers may nest, to a depth of 4 (see **Nesting
     caps** below). Three of them
     carry a **command string** and not an argv, and that string goes through
     the shell-string rule below: `su -c STRING` and `runuser -c STRING`, `ssh
     HOST STRING…` (every word after the host, joined, and also as an argv),
     and `env -S STRING` (which splits its string itself: white space and `\_` end a word, quotes group, and `;` `&` `|` `<` `>` are ordinary characters, so C06-1b reads it with that grammar **and** as a shell string, and the trailing argv words are literal arguments). C06-1b: one word after
     the `ssh` host is a command string; two or more are processed **joined by
     spaces** as one command string (the range from the first to the last word,
     a `\n` between argv elements read as a space), and they are also words of
     the outer argv, so the table rows and the every-row fallback see them as
     such. They are not processed one by one: a lone `-p22` would look like an
     unidentified program (review round 6 of PR #498).
   - *The table applies wherever the program appears, from each place.* The
     stage 6 rows apply from **every word whose basename is in the table**,
     wherever it sits, not only when the wrapper list identified it, and each
     occurrence applies **its own row** to the words after it (up to the next
     command separator). `strace -o /tmp/curl mysql -pS3cret` therefore hides
     the password: `curl` there is only the value of `-o`, but `mysql` is a
     second table word and gets its row. The wrapper list is an accelerator,
     and a wrapper nobody listed (`firejail`, `proot`, `chroot`, `unshare`,
     `nsenter`, `strace`, `watch`, `distrobox-enter`, `podman exec`) still
     reaches the row. If **no** word is in the table and the program cannot be
     identified, apply **every** row of the stage 6 table to every word
     (over-redaction rather than a miss). *Identified* (C06-1b): after the
     wrappers, their options and `NAME=value` words, a program word is left and it
     does not start with `-`; the fallback starts at that point, so a wrapper's own
     option values (`ssh -p 22 host`) are never touched. A wrapper cap hit starts
     it at the over-deep wrapper.
   - *Leftover elements with whitespace.* Any other argv element that still
     contains whitespace (`watch 'curl -u me:S3cret x'`, `script -c 'mysql
     -pS3cret'`, whose `-c` takes a command string that no wrapper row names)
     is split into words **with quotes in mind** and **rescanned as an argv**
     through stage 3, as well as being kept as one word for stages 4 to 9. The
     rescan has **its own depth counter** (**Nesting caps** below) and does not
     consume the wrapper or shell budget. It applies only the rows it finds,
     **never the every-row fallback** (so a JSON body with spaces is not
     over-redacted by it).
   - *Nesting caps (issue #485, M3).* Three counters, independent of each
     other, each starting at its cap: **wrapper depth 4**, **shell-string depth
     3** and **leftover-rescan depth 2**. Entering a wrapper spends only the
     wrapper counter, entering a shell string only the shell counter, and
     entering a leftover rescan only the rescan counter, so an ordinary
     leftover element (`watch 'curl -u me:S3cret x'`, one rescan level) can
     never reach a cap by itself, and a deep chain of one kind cannot starve the
     others. The counters are the pure type `DepthBudget` (`enter_wrapper`,
     `enter_shell`, `enter_rescan`, each returning the child budget or a
     `CapHit` that names the scope that ran out). **Hitting a cap applies the
     every-row stage 6 scan to the words of the over-deep string only**, never
     to the whole argv: the string that would have been entered is scanned as
     free text (stages 4, 5, 6 every row, 7, 8 and 9) and is not parsed any
     deeper, and the surrounding levels carry on as normal.
   - *Uncertainty fails closed (C06-1b, review round 11 of PR #498).* The
     walk above models a fixed set of shapes, and per-shape patching did not
     converge (six rounds each found a new leaking shell shape). When it meets
     anything it cannot model with certainty it does not guess: from the first
     such place **to the end of the argv** (all the text after `argv[0]`) the
     text is read as free text with **every row** of stage 6, over the quote-aware
     words, the plain whitespace words and the words with the command
     separators cut out, in **one pass** however many triggers fired, and with
     short-option clusters read as if no letter took a value. This overrides
     "never the every-row fallback" of the leftover rule **only when a trigger
     fires**. Triggers: a command or process substitution (`$(`, `<(`, `>(`), a
     backtick, `${`, a here-doc (`<<`); an element with a quote that is never
     closed; `eval`; a variable used as a word (`$m -p…`); a program glued to a
     short option (`-esshpass`) or a shell or wrapper starting the value of an
     option (`--command=bash -c …`); an element holding several words after a
     table program (`env -S mysql '-uroot -pS3cret'`); a short-option cluster in
     which a value option comes before the flag letter (`-oumask`, `-dp`); and
     the existing cases (a wrapper or shell nesting cap, no program that can be
     identified). Stages 4, 5, 7, 8 and 9 already hide the token after a
     credential-looking flag, header or assignment and any high-entropy token in
     every argument, so an unknown program loses nothing it did not already
     lose. The every-row scan can over-redact (a port after `-p`, the value
     after `-a`) and still depends on recognized credential patterns. If a
     recognized shell command string, including a remote SSH command, contains
     substitution, parameter expansion or here-document syntax, redact the
     whole command range even when its values have no recognized labels.
     Arguments outside that range still go through the usual scan.
   - *Shell strings.* The rule applies **wherever a word's basename is `sh`,
     `bash`, `dash`, `zsh`, `ksh` or `fish`**, not only for the program the
     wrapper list identified (`firejail bash -c '…'`, `podman exec c sh -c
     '…'`, `distrobox-enter -- bash -lc '…'`, `strace -f sh -c '…'`). Parse the
     shell's options **fully**, starting at the word after it: a short-option
     cluster (`-lc`, `-ec`, `-xc`, `-ic`, and the `+` forms) may contain `c`;
     `-o`, `-O`, `+o`, `+O`, `--rcfile` and `--init-file` consume the **next
     word** as their value, and so does a **cluster that ends in `o` or `O`**
     (`bash -eo pipefail -c STRING`); `--` ends the options; any other option
     takes no value. **`-c` takes no argument of its own** (**`fish -c` does**:
     for `fish` the word after `-c`, even one that looks like an option, is the
     command string), so for the other shells the command string is the
     **first operand** after the options (`bash -c -e 'echo ok'`, `bash -c --
     '…'`, `sh -c -e '…'` all give `echo ok` or `…`, and `bash -o pipefail -c
     STRING` gives STRING). Later operands are `$0` and the positional
     parameters, scanned as plain words. With no `c` in the options there is
     no command string (`bash script.sh -c`: the first operand is the script).
     Split the string with a minimal quote-aware
     splitter (single quotes, double quotes, `$'…'` and backslash; no
     expansion). **`;`, `|`, `&`, `&&`, `||`, a newline, `(`, `)`, `$(` and a
     backtick are command separators**, and each separated command is **one
     argv**, run through stage 3 again (shell-string depth at most 3) and then
     stages 4 to 9. Join the results back. If the splitter fails (an unbalanced
     quote), the quote-aware words that closed before the open quote are
     processed as above **and** the whole string is also split plainly and
     scanned as free text with **stages 4, 5, 6 (every row, to every word), 7,
     8 and 9**; the union of both results is hidden (the M2 rule of stage 2).
     The plain split and the union are used not only when the splitter fails
     but **whenever the string holds a quote or a backslash** (the M2 rule:
     two stray apostrophes pair up without any failure).
4. **URL credentials.** Replace the userinfo in `scheme://user[:pass]@host`
   with `[redacted]@`. Replace the values of query parameters whose names are
   sensitive (rules below) with `[redacted]`.
5. **Flag values.** For `--name=value` and `-name=value`, when `name` is
   sensitive, replace `value` with `[redacted]`. For the separated form
   (`--name value`) the next word is replaced, for long flags (`--…`) **and
   for single-dash long flags** (a `-name` of two or more letters, such as
   `-passin pass:X` or `-storepass X`).
6. **Known short flags.** A small per-program table, matched on the basename of
   the program found in stage 3:

   | Program | Flags |
   |---|---|
   | `mysql`, `mariadb`, `mysqldump`, `mysqladmin`, and the rest of the client family: `mariadb-dump`, `mariadb-admin`, `mysqlimport`, `mariadb-import`, `mysqlcheck`, `mariadb-check`, `mysqlshow`, `mariadb-show`, `mysqlsh`, `mysqlbinlog`, `mariadb-binlog`, `mysqlslap`, `mariadb-slap` (C06-1b round 9) | attached `-p<pw>`, also at the end of a short cluster (`-vp<pw>`, `-sNp<pw>`); a separated `-p` is a prompt, not a password. A cluster ends only at a letter that takes a value in **every** program of the family (`u h P S`): `-r`, `-w`, `-T` and `-e` take none in some of them (`mysql -rp<pw>`) |
   | `sshpass` | `-p <pw>` and attached `-p<pw>` |
   | `redis-cli` | `-a <pw>` |
   | `ldapsearch`, `ldapmodify`, `ldapadd`, `ldapdelete`, `ldapwhoami`, `ldappasswd` | `-w <pw>` and attached `-w<pw>` |
   | `docker`, `podman` | `-p <pw>` after the word `login` only |
   | `smbclient`, `rpcclient`, `smbget`, `net` | `-U`/`--user` `user%pass` (the part after `%`) |
   | `openssl` | the value of `-pass`, `-passin`, `-passout`, whatever its `pass:`, `env:` or `file:` form |
   | `curl` | `-u`/`--user` and `-U`/`--proxy-user` `<user:pw>` (password part only); `-H`/`--header` and `-d`/`--data*`/`--json` through stage 8 |
   | `wget` | `--password`, `--http-password`, `--ftp-password` |
   | `git` | `-c http.extraHeader=…` (through stage 8) |

   Generic `-p` is **not** redacted: it is a port for `ssh`, `scp`, `nc` and
   others.

   The getopt programs (`sshpass`, `redis-cli`, `ldap*`, `smbclient` and its
   family, `curl`) also read a **short-option cluster**: `-xwSECRET`, `-vpSECRET`,
   `-sSu me:pw`, `-sume:pw`. The cluster is walked up to the first flag of the
   row; an option that takes a value before it ends the cluster (`curl -oumask`
   is an output file). When two rows share a flag (`strace -o /tmp/curl
   smbclient -U a%pw`) both apply and the hidden spans are merged. (Review
   round 6 of PR #498.)
7. **Assignments and option lists.** Redact the value when the name is
   sensitive, for:
   - `NAME=value` words (from `env`, `sudo` or shell wrappers);
   - a comma list after `-o`, `--options` or `--opt` (`mount -o
     username=a,password=b`);
   - **several `key=value` pairs in one word**, separated by whitespace or
     `;` (libpq conninfo such as `host=… password=… dbname=…`, DSNs, ODBC
     strings), including quoted values (`password='a b'`).
8. **Header-like text and bodies.**
   - Redact the value after `Authorization:`, `Proxy-Authorization:`,
     `Cookie:`, `Set-Cookie:` and `X-Api-Key:`, matched case-insensitively,
     and the value of any header whose name is sensitive. **The value is
     everything after the colon to the end of the line or element**, scheme
     word and spaces included (`Authorization: Basic dXNlcjpTM2NyZXQ=`), and
     the rule runs **before** any whitespace split (stage 2).
   - In a word that contains both `=` and `&` (and in every `-d`, `--data*`
     value), treat it as a form body and redact sensitive names' values.
   - Anywhere in the line (not only in a word with `{`), scan for
     `"name": value` and `'name': value` pairs with a literal scanner (no
     regex, no JSON parser; the key may hold `\uXXXX` escapes) and redact the
     values of sensitive names, whether the value is a string, a number, a bare
     token, or a whole array or object (matched with an integer depth counter,
     never past the end of the line). Amended in the PR #493 review.
   - **Across argv words (issue #485).** An argv element that ends in a sensitive
     header name and a colon (`echo Authorization: Bearer tok` is the elements
     `Authorization:`, `Bearer`, `tok`) hides the following words of the same
     command, to its end or the next separator word. A header with its value in
     the same element still ends at the element.
   - **Auth scheme words.** When the hidden value of an assignment, a spaced
     assignment or a separated flag is only an auth scheme word (`Bearer`,
     `Basic`, `Digest`, `Token`, `Negotiate`, `NTLM`, `AWS4-HMAC-SHA256`,
     case-insensitive), the hidden span extends through the next word on the
     same line (`Authorization=Bearer tok`, `--auth Bearer tok`). Amended in
     the PR #493 review (round 4).
9. **Token shapes.** Redact whole tokens with known secret prefixes: `ghp_`,
   `gho_`, `github_pat_`, `glpat-`, `xoxb-`, `xoxp-`, `sk-`, `AKIA`, and JWTs
   (`eyJ…​.…​.…`). Also redact **any run of 32 or more hexadecimal
   characters**: the Shannon entropy of random hex is at most 4.0 bits per
   character, so the entropy rule below tends to miss it. Owner decision OD4
   covers an optional high-entropy rule: any run of 24 or more
   `[A-Za-z0-9+/_=-]` characters with at least 4.0 bits/char Shannon entropy
   becomes `[redacted: looks like a secret]`. The rules work on maximal runs
   (no sliding windows) and a token must start at a boundary (not right after a
   letter or digit; a JWT also not after `-`, `_` or `.`). **Minimum lengths
   (made explicit in C06-1a):** a prefix token needs at least 8 characters of
   `[A-Za-z0-9_-]` after its prefix (`sk-short` and `task-…` are left alone),
   `AKIA` needs 16 more uppercase letters or digits, and a JWT needs three
   dot-separated parts whose first two are non-empty. A hex or entropy run
   inside one of these words hides the whole run, so `tok=ghp_…` becomes
   `[redacted]` as a whole word (accepted over-redaction).
10. **Home paths.** In the cwd, the tree paths and the arguments:
    - The caller passes `owner_home: Option<&str>`: the home directory of the
      uid that owns the process (`Connection.user_id`), taken from the
      bridge's cached account lookup. The module stays pure: no `getpwuid`,
      no NSS, no I/O.
    - A path at or under `owner_home` (matched on whole components, and
      accepting both `/home/<u>` and `/var/home/<u>`, which are the same
      directory on atomic systems) becomes `~/…`.
    - Any other path of the shape `/home/<x>/…`, `/var/home/<x>/…` or
      `/root/…` becomes `/home/[user]/…`. This is a shape match on the path,
      with no account lookup.
    - **When `owner_home` is `None`** (the cache has not seen that uid yet),
      the shape rule applies to every path, the owner's included, so the
      result is over-redacted rather than leaked.
    - **The home-directory cache is new work, and it must not wedge.**
      `accounts.rs` reads only `pw_name` today (`account_name`, `:74`), and
      `KnownAccounts` (`:179`) caches names only. C06-2 extends the lookup to
      return `pw_dir` as well. A `pw_dir` is accepted only if it is **absolute,
      at most 4096 characters, display-safe, and has at least two components**
      (`/home/u`). **`/` and one-component values (`/srv`, `/home`) are treated as "no
      home" (`None`)**: an owner home of `/` would turn every path into `~/…`,
      and `/home` would make the parent of everyone's homes look like the
      owner's. The one realistic one-component home, `/root`, falls to the
      shape rule below, which already maps `/root/…`.
    - **The batch contract.** `KnownAccounts::want` (`accounts.rs:196-217`)
      does more than look: it **claims** the uids and, when no batch runs, sets
      `in_flight` and returns a batch that the caller **must run** and finish
      with `next_batch`, or `in_flight` stays set and every later lookup
      queues for ever. Today's caller is `RulesSync::learn_account_names`
      (`cache/rules_sync.rs:349-392`): it runs the batch in `spawn_blocking`
      with a `BatchGuard`, loops `look_up_blocking`, `learn`, `release` and
      `next_batch`, and then **awaits** the task for up to `ACCOUNT_LOOKUP_WAIT`
      (`:56`, `:388`). The gRPC intake may neither drop the batch nor await it.
      So C06-2 adds a **non-awaiting variant**, for example
      `RulesSync::learn_homes_detached(&self, lookup, uids)`: the same
      `want`, `BatchGuard`, `learn`, `release`, `next_batch` loop, spawned
      with the `JoinHandle` dropped, and `learn_account_names` is refactored to
      share the loop. The shared loop keeps its `publish_after_command()`
      call (`:384`, defined at `:547`), so a detached lookup that learns a
      name can **republish the rules list** to subscribers, once per batch;
      this is accepted (one publish per batch, not per connection). The intake calls it with the owner's uid when
      `owner_home` is missing, and **never awaits it**. (The alternative is a
      non-claiming `want_later` that records the uid without starting a batch
      and leaves the lookup to the next rules snapshot. It never wedges, but
      the home stays unknown until a snapshot arrives.) A test: a lookup that
      blocks and an intake that returns at once, then a second uid still gets
      looked up after the first batch ends.
    - **The type change.** `AccountLookup` is `Arc<dyn Fn(u32) ->
      Option<String>>` (`accounts.rs:21`). It becomes a function that returns
      the name and the home together (an `Account { name, home }`), so one NSS
      call serves both. That touches `system_lookup` and `account_name`
      (`:70-74`, which reads `pw_dir` beside `pw_name`), `look_up_blocking`
      (`:149`), `Known` and `KnownAccounts::learn` and `names_for` (`:255`
      onward), `cache/rules_sync.rs:8,349-392`, and every test fake:
      `accounts/tests.rs:62,82`, `cache/rules_accounts_tests.rs:27,83,100`,
      `grpc_server/tests/daemon_redial.rs:172`,
      `grpc_server/tests/rules_snapshot.rs:70,127`,
      `curated/manager_resolver.rs:143` and `curated/manager_resolver_tests.rs:284`,
      plus `grpc_server.rs:130,197`, `bridge-cli/src/running.rs:105` and
      `bridge-cli/src/lib.rs:203,284`, which pass the type along.

**Sensitive-name rules.** A name (a flag without its dashes, an assignment or
query key, a header name or a JSON key) is lowercased and split into segments
on `_`, `-`, `.` and camelCase boundaries (`awsSecretAccessKey` gives `aws`,
`secret`, `access`, `key`). It is sensitive when any of these holds:
- **Strong stems, as substrings.** The name with its separators removed
  contains `password`, `passwd`, `passphrase`, `secret`, `token`, `apikey`,
  `credential`, or a lowercase compound of two weak words that is one word on
  a command line (`authkey`, `accesskey`, `privatekey`, `privkey`,
  `masterkey`, `sessionkey`, `signingkey`). `DB_PASSWORD`, `clientsecret`,
  `X-Auth-Token`, `--authkey` and `--access-tokens` match. Over-redaction
  (`tokenizer`) is accepted.
- **Weak names, as whole segments only:** `key`, `pass`, `pwd`, `sig`,
  `signature`, `auth`, `authorization`, `session`, `cookie`, `bearer`,
  `private`. `keyboard`, `--passive` and `--author` do not match.
- **Flag-only extras:** a flag name that ends in `pass` or is `passin` or
  `passout` (`-storepass`, `-keypass`).

**Entry points.** The module exports two pure functions, and O04 uses the second:
- `redact_argv(argv, owner_home) -> Redacted`: stages 1 to 10 on an argv, as
  above. C06's intake calls it.
- `redact_text(line, owner_home) -> String`: for **free text with no argv**
  (O04's log ring messages, the crash-log and `gui.log` tails). It applies
  stage 1's caps, runs **the header rule of stage 8 over the rest of the line**
  (a sensitive header name through the end of the line, before any split), then
  splits the line with quotes in mind (stage 2's rule for strings), and runs
  **stages 4, 5, 7, 8 (the rest), 9 and 10** on the words. Stage 6 is not run,
  because there is no program; stage 3 is not run either, because a log line is
  not a command. Both the quote-aware and the plain split are used (stage 2,
  M2). The `"name": value` scanner of stage 8 runs over the whole line, not per
  word, because a JSON object with spaces is several words. Control whitespace
  characters in the result become one space each, and the result is capped at
  the 8192-character total bound with `…`. A stage error makes `redact_text`
  return the fixed `[redacted: redaction failed]` (its fallible twin,
  `try_redact_text`, returns the error). It never reads the environment or the
  filesystem. A URL with
  credentials in a log line is therefore redacted by stage 4, a `token=…` by
  stage 7, and a hex or JWT token by stage 9. It does **not** hide hosts, IP
  addresses or non-home paths, **except** a long path (or any run) that the
  OD4 entropy rule flags: `/run/user/1000/snitchwatch-grpc/bridge` is 38
  characters at 4.06 bits per character and is hidden. O04 says so.

**Output.** Each argument becomes a string with `[redacted]` markers.
`redactions` counts the replacements, and `rulesVersion` names the rule set
(`"redact-v1"`). The pipeline **fails closed**: if a stage returns an error,
the field is omitted and `withheld` gains `"args:redactionFailed"`. The pipeline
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
- Shape: `{ "v": 1, "enabled": true, "consentTextId": "process-details-v1", "acceptedMs": …, "acceptedByUid": 1000 }`.
- A missing or unreadable file means **off**.
- Any authenticated session may change the setting. That is acceptable because
  of rule 2: enabling it never shows another user's details. It does make the
  bridge hold every user's redacted details in memory, so the consent text
  says "applies to every user of this computer", and the file records who
  accepted it (`acceptedByUid`, from the stamped peer uid, `null` if
  unknown). The settings reply returns it, so another user's GUI can say
  "turned on by uid N".

### Wire messages

The capability string is **`processDetailsV1`**. It is advertised with the
other always-on capabilities in `bridge_capabilities::advertised()`
(`crates/snitchwatch-bridge/src/bridge_capabilities.rs:78-92`). The feature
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
- `ws_server` stamps the peer uid into a `#[serde(skip)] sender_uid:
  Option<u32>` field, exactly like `SetFilteringPaused`, and the connection's
  `ReplyTo` into a `#[serde(skip)] reply` field (see the reply path above).
- **Debug is a fixed string.** `ClientMessage`'s `Debug` falls back to
  `redacted_message_debug`, which prints the whole serialised payload
  (`ws_messages.rs:807-866`). The new variants therefore get explicit arms:
  `ClientMessage(ProcessDetails)` for the four requests and
  `ServerMessage(ProcessDetails)` for the replies. The store has no `Debug`.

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
  `"cwd:otherUser"`, `"tree:otherUser"`, `"args:unknownPeer"` (and the same
  for `cwd` and `tree`), `"args:notSent"` (the daemon sent nothing),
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
| Another user's process, or an unknown peer uid | args, cwd and tree withheld | "Belongs to another user (uid N); its details are not shown" |
| Owner's home directory not cached yet | paths use the generic `/home/[user]/…` form | shown as is |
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
  that it applies to every user of this computer, memory-only retention and
  best-effort redaction.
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
   `--keyboard`, `--passive`, `--author`, `/home/<self>` versus another user's
   home, and a cache miss for the owner's home.

   **Shape corpus for the M1 rules.** A second table lists realistic shapes
   and what each must become:
   - wrappers: `sudo -u x mysql -pS3cret`, `env DB_PASSWORD=S3cret cmd`,
     `timeout 5 curl -u me:S3cret …`, `flatpak-spawn --host sshpass -pS3cret …`,
     `nice -n 5 redis-cli -a S3cret`, `nohup curl -u me:S3cret …`, and
     `setsid`, `stdbuf -oL`, `ionice -c3`, `chrt 10`, `taskset 0x3`, `xargs` and
     `pkexec`, each followed by `mysql -pS3cret`,
     `runuser -u x -- mysql -pS3cret`, `systemd-run --user mysql -pS3cret`,
     `su -c 'mysql -pS3cret'`, `ssh host "mysql -pS3cret"`,
     `env -S 'curl -u me:S3cret https://x'`, and an unlisted wrapper
     (`firejail curl -u me:S3cret …`), which reaches the row through the
     apply-from-every-listed-word rule; and the unlisted-program shapes
     `script -c 'curl -u me:S3cret x'`, `firejail bash -c 'mysql -pS3cret'`,
     `podman exec c sh -c 'mysql -pS3cret'`, `watch 'curl -u me:S3cret x'`,
     `distrobox-enter -- bash -lc 'mysql -pS3cret'`, `unshare -r mysql
     -pS3cret`, `chroot /r mysql -pS3cret`, `nsenter -t 1 -m mysql -pS3cret`,
     `strace -f sh -c 'mysql -pS3cret'` and `strace -o /tmp/curl mysql
     -pS3cret` (each table word gets its own row);
   - shell strings: `bash -c 'curl -u me:S3cret https://x'`, `bash -lc`,
     `sh -ec`, `bash -o pipefail -c '…'`, `-c` without an argument of its own
     (`bash -c -e 'curl -u me:S3cret x'`, `bash -c -- 'curl -u me:S3cret x'`,
     `sh -c -e '…'`), `-O extglob` and `--rcfile F` before `-c`, an unbalanced quote (which must still
     hide `curl -u me:S3cret` through stages 4 and 6), and a nested
     `sh -c "sudo … -c '…'"`;
   - **separators, each with a secret in the second command:** a newline
     (`sh -c $'cd /tmp\ncurl -u me:S3cret https://x'`, **and** the case where
     only the second command needs a program row, `sh -c $'curl https://x\nmysql
     -pS3cret'`, which generic `-p` handling would miss), a tab, `\r`, `;`,
     `|`, `&`, `&&`, `||`, `( … )`, `$(…)` and a backtick, each followed by
     `curl -u me:S3cret …` or `mysql -pS3cret`;
   - separated values: `openssl … -passin pass:S3cret`, `keytool -storepass
     S3cret`, `redis-cli -a S3cret`, `ldapsearch -w S3cret`, `docker login
     -p S3cret`, `sshpass -pS3cret`, `smbclient -U me%S3cret`;
   - names: `--clientSecret=…`, `awsSecretAccessKey=…`, `X-Auth-Token: …`,
     `--access-tokens=…`, and the weak names as whole segments only;
   - bodies and lists: libpq conninfo (`"host=h password=S3cret dbname=d"`),
     `-o username=a,password=S3cret`, a JSON body (`-d '{"password":"S3cret"}'`),
     a form body (`-d 'user=a&password=S3cret'`);
   - hex runs of 32 or more characters, and a token that straddles the 16 KiB
     cut.

   **Unbalanced quotes (issue #485, M2).** `couldn't auth ghp_<36 chars>` and
   `couldn't auth token=S3cret` hide the token and the value; a stray `"`
   before `https://me:S3cretURL@h/` hides the userinfo; two stray apostrophes
   around `--password hunter2` (`don't use --password hunter2 it's`) still hide
   `hunter2`; and `'password=a` hides `a`. A realistic leak that both splits
   miss goes in `KNOWN_MISSES` (`couldn't parse 'password=a b'`: the `b`).

   **Nesting caps (issue #485, M3).** `DepthBudget` unit tests: the 4th wrapper
   is accepted and the 5th is `CapHit` for the wrapper scope; the 3rd shell
   string is accepted and the 4th is `CapHit` for the shell scope; the 2nd
   rescan is accepted and the 3rd is `CapHit` for the rescan scope; spending
   any one scope never changes the other two; the `Copy` parent keeps its
   counters when a child is entered.

   **`redact_text`.** Its own table: a line with `https://user:S3cretURL@host/x`,
   `token=S3cret`, a JWT, a 32-hex run and `/home/other/x` (credentials, the
   token and the other user's home are hidden); and a line with a host, an IP
   and a non-home path, which **survive**, so O04's notice stays true. A newline
   or tab inside the line separates words, it does not join them. **Two lines
   that a split-first design leaks**: `Authorization: Basic dXNlcjpTM2NyZXQ=`
   (the whole value is hidden, not just `Basic`) and `connect password='a b'
   host=h` (the quoted value is hidden whole, `host=h` survives).

   Entries the rules do not cover go in a `KNOWN_MISSES` list. The test prints
   a coverage count for the corpus, and fails if a known miss starts being
   redacted without being moved to the must-redact table, so the list cannot
   go stale. The corpus exists to find gaps, not to prove there are none.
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
   - **Two sessions.** Open a second authenticated session (the same uid is
     enough: this is a routing test). Session A sends `processDetails`. B
     must never see any `processDetails` frame, whatever the row's owner is,
     and the frame bytes B does see are identical with the feature off.
   - **Unknown peer.** A session with no peer uid (an in-process or dev TCP
     connection) gets `args`, `cwd` and `tree` withheld as `unknownPeer`, also
     for a row whose `user_id` is 0.
   - Off: the reply is `off`.
   - Enable, then `ask_rule` with `ARGSECRETCANARY` in a `--token=` argument
     and `ENVCANARY` in `process_env`. Assert:
     - the `processDetails` reply has the redacted token;
     - **no frame** on the socket (rows, notifications, replies) contains either
       canary;
     - the `ConnectionRow` frame is byte-identical to the feature-off run.
6. **Owner scoping.** The same scenario with `Connection.user_id` set to the
   test uid plus one: args, cwd and tree are all withheld as `otherUser`. A row
   with `user_id` 0 reaches only a `Some(0)` session. A peer uid of 65534 never
   matches.
7. **Log canary.** Capture tracing during test 5 with a buffer subscriber
   (precedent: `crates/snitchwatch-bridge-cli/src/storage_tests.rs:526-529`)
   and assert neither canary appears.
7b. **Debug arms.** Modelled on `history_control_wire.rs:267` and `:284`:
   `format!("{message:?}")` of a `processDetails` reply that carries the
   canary args is exactly `ServerMessage(ProcessDetails)`, and a request's is
   `ClientMessage(ProcessDetails)`.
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
  path. A client in a rootless container with subuids would show a translated
  uid or 65534, which fails closed (rule 2).
- **`user_id` semantics.** It is the socket owner uid reported by the daemon,
  which can differ from the euid of a setuid program. In that case details are
  withheld (fail closed).
- **Hot-path cost.** Ping batches carry many events. The intake is bounded per
  event and is skipped entirely when the feature is off. Its one possible NSS
  call (the owner's home) runs detached on `spawn_blocking` and is never
  awaited (stage 10).
- **Merge order across C06, P07 and O04 (the `try_route` signature).** O04-1
  changes every router in the `try_route` chain (`lib.rs:562-579`) from
  `try_route(msg)` to `try_route(msg, &Corr)`, through an `Inbound { corr,
  message }` envelope. **O04-1 lands first**, and C06-2's process-details router
  and P07-2's `profile_audit` router are then written with the final
  signature. If O04-1 slips, they land with `try_route(ClientMessage)` and
  O04-1 converts them too (its file list says "every router that exists").
  C06-2 also needs C06-1's redactor. The `bridge_capabilities.rs` list and
  the `ws_messages.rs` enums still go in one after another, never in parallel.

## Phased PR breakdown

| PR | Scope | Files | Conflict hotspots |
|---|---|---|---|
| C06-1a / C06-1b | **Split in two (issue #485).** **1a**: `redact_text`, the leaf rules (stages 1, 2 step 1, 4, 5, 7, 8, 9, 10), the quote-aware splitter with the M2 union, the output types and the `DepthBudget` type (M3), plan `2026-12-19-c06-1a-redactor-core.md`. **1b**: `redact_argv`, the stage 3 splitter that consumes `DepthBudget`, the stage 6 table and the argv corpus. The row below is the combined scope |
| C06-1c | The canary property test and the fuzz/robustness test (test plan items 2 and 3), moved out of 1b because that PR was far over 1200 lines | new `crates/snitchwatch-bridge/src/redact/argv_robust_tests.rs` | none |
| C06-1 | Redactor only: pure module with **two entry points**, `redact_argv(argv, owner_home)` and `redact_text(line, owner_home)` (O04 uses the second; `owner_home: Option<&str>` is a parameter), corpus with the shape, separator, `redact_text` and known-miss tables, property and fuzz tests. No wiring | new `crates/snitchwatch-bridge/src/redact.rs`, `redact_tests.rs`; `lib.rs` (one `pub mod`) | `lib.rs` module list (trivial) |
| C06-2 (depends on C06-1c: the redactor's property and fuzz tests must land first) | Intake, store, setting file, wire, capability, protocol tests | `translator/connection.rs`; `grpc_server.rs` (around `:370`, `:463`); `cache/connections.rs` (eviction hook); new `process_details/{mod,store,settings}.rs`; **`cache/rules_sync.rs` (`:349-392`: the non-awaiting home lookup, sharing the batch loop with `learn_account_names`)**; new `ws_messages/process_details_wire.rs`; `ws_messages.rs` (client/server enums, decode routing, fixed-string `Debug` arms at `:807-866`); `ws_server.rs` (uid stamping in `stamp_sender`, reply stamping in `stamp_reply`); **`accounts.rs` (the cached home directory and the `AccountLookup` type change, `:21`, `:70-74`, `:149`, `:255`) with its callers and fakes: `grpc_server.rs:130,197`, `bridge-cli/src/running.rs:105`, `bridge-cli/src/lib.rs:203,284`, `curated/manager_resolver.rs:143`, and the test fakes in `accounts/tests.rs`, `cache/rules_accounts_tests.rs`, `grpc_server/tests/daemon_redial.rs`, `grpc_server/tests/rules_snapshot.rs`, `curated/manager_resolver_tests.rs`**; `crates/snitchwatch-bridge-cli/src/lib.rs` (route the new messages in the `try_route` chain); `bridge_capabilities.rs` and its pinned list test (`:125-145`); new `tests/bridge_protocol_test/process_details.rs` | `ws_messages.rs` enums and `bridge_capabilities.rs` are touched by P07, H03 and O04 too. Land them one after another and rebase. `grpc_server.rs` is shared with any history capture work |
| C06-3 | GUI: inspector section, settings switch, consent sheet, demo data | `qml/InspectorPanel.qml`; new `qml/ProcessDetailsSection.qml`; `src/bridge_dispatch*`; a small controller; settings page QML; `src/demo.rs` | `InspectorPanel.qml` (recent C04/D01 work); `bridge_dispatch` |

Each PR gets the repo's adversarial review on its exact head. C06-1 and C06-2
touch input handling and secrets, so they also get the Codex second review
(global rule: security-sensitive changes).

## Owner decisions

| # | Decision | Recommendation |
|---|---|---|
| OD1 | Default and consent | **Off by default**, consent text id `process-details-v1`, stored by the bridge |
| OD2 | Scope of the parent chain | **Owner-scoped, like arguments and cwd (rule 2).** The tree's executable paths come from `readlink /proc/<pid>/exe`, which is ptrace-gated and not `ps`-visible, so showing them to other users discloses more than the host does. The row's own `process_path` is already broadcast, so nothing is lost for the process itself. Alternative: show the tree to every authenticated session with stage 10's other-user home rewrite applied to its paths (weaker, not recommended) |
| OD3 | Forward the cwd at all | **Yes, owner-scoped, the owner's home shortened to `~`** (from the cached home directory; generic `/home/[user]` until it is cached). It answers "which project ran this?" |
| OD4 | Entropy heuristic | **On**, at 24 or more characters and 4.0 bits/char, **plus a fixed rule for hex runs of 32 or more characters** (hex cannot exceed 4.0 bits/char). It hides some hashes and ids, which is accepted for a security tool |
| OD5 | Retention bounds | **512 entries / 2 MiB / 15 minutes**, memory only |
| OD6 | Per-program short-flag table and wrapper list | **Yes, small and fixed** (the stage 6 table, the stage 3 wrapper list and the rule that stage 6 applies from **every** word whose basename is in the table, wherever it sits, each occurrence with its own row; amended in C06-1b, the text said "the first listed program", which contradicted stage 3). No user-editable rules in v1 |
| OD7 | Who may toggle the setting | **Any authenticated session.** Every detail is owner-scoped, so enabling it shows nobody else's data. It does mean one user's choice makes the bridge hold everyone's redacted details in memory. The consent text says so, and the setting records the accepting uid (`acceptedByUid`), shown to other users' GUIs. Alternative: only the bridge admin (a new privilege model, not recommended) |
| OD8 | Root-owned processes | **No exception.** Shown only to a session whose peer uid is `Some(0)`, so effectively never in the GUI. Their chain is withheld too (OD2) |
| OD9 | Shared redactor for O04 | **Yes.** `snitchwatch_bridge::redact` is the single pipeline, with `redact_argv` for argv and `redact_text` for free text. O04 adds no second scrubber |
