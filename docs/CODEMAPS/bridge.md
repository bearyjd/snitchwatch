<!-- Generated: 2026-11-06 | Token estimate: ~810 (o200k_base) -->
# Bridge (`snitchwatch-bridge` lib, `snitchwatch-bridge-cli` bin)

Lib: 246 .rs files (many `*_tests.rs`). CLI orchestration: `crates/snitchwatch-bridge-cli/src/lib.rs` (`run` :88, `run_with_options` :94, `run_system` :139, `run_with_incoming` :169). `main.rs` is sync and handles `--help/--version` before any socket exists.

## Entry points
| Symbol | Where |
|---|---|
| `UiService` (impl `Ui`: `ping` :263, `ask_rule` :357, `subscribe` :492, `post_alert` :525, `notifications` :581) | `crates/snitchwatch-bridge/src/grpc_server.rs:54` |
| `WsServer::{bind,serve}` | `ws_server.rs:116,151` |
| `Token`, `runtime_dir`, `write_token_file`, `write_system_token_file` | `auth.rs:36,89,98,111` |
| `BridgeConfig::from_env` | `crates/snitchwatch-bridge-cli/src/config.rs:38` |
| `resolve_storage` | `crates/snitchwatch-bridge-cli/src/storage.rs:144` |

## WS protocol
`ServerMessage` (`ws_messages.rs:49`, tag `action`, camelCase, ~50 variants: Insert/Update/RemoveConnectionRows, SetRules, SetBlocklists, SetProfiles, TrayState, Notice, PromptSlot, DiagnosticsReport ...). `ClientMessage` is macro-generated (`ws_messages.rs:452`) and validated on decode. First frame must equal the token; the bridge replies `Authenticated`. `/stream` is the only route served; every other path is a 404 (static routes and the `web-ui` feature were removed in #379).

## Module map (crates/snitchwatch-bridge/src)
| Module | Role |
|---|---|
| `translator/` | daemon <-> Little Snitch protocol mapping |
| `cache/` (`connections.rs:47`, `rules.rs:58`, rule_hits, traffic_*) | in-memory presentation state |
| `rule_policy/`, `rule_io/`, `rule_wire.rs`, `rule_name.rs` | rule validation, export/import, name sanitising |
| `daemon_commands.rs` | outbound commands; `DaemonTransport` :98; allow-list :108 |
| `deferred_answers.rs`, `pause_answers.rs`, `filter_pause.rs`, `prompt_slot.rs` | unanswered prompts, pause mode, one-prompt banner |
| `blocklists/` | subscriptions -> daemon rules; sqlite; trait `RuleSink` (`mod.rs:221`) |
| `profiles/` (`ProfilesManager` `mod.rs:110`, store, network_watcher) | profile rules; own trait `ProfileRuleSink` (`enforcer.rs:53`) |
| `curated/` (data `data/curated-defaults-v1.json`) | opt-in recommended rules |
| `diagnostics/`, `daemon_liveness.rs`, `daemon_watchdog.rs`, `daemon_alerts.rs`, `daemon_config.rs` | daemon health |
| `history/` | SQLite connection history, off by default. Capture includes daemon events and accepted prompt outcomes. Authenticated WebSocket clients can opt in, page through history, inspect rule evidence, and preview, clear or delete history. |
| `analysis_export/` | redacted cache-only export |
| `threat_feeds/` | opt-in known-malware-IP matcher (capabilities `threatFeedsV1`, `threatFeedsConsentV2`): `feeds.rs` (the only feed table), `consent.rs` (digest of the feed list a saved consent is bound to), `parse.rs` (bounded parser, `public_entry`), `matcher.rs`, `findings.rs` (in-memory ring, dedup per feed, entry and program), `expiry.rs` (lists older than 3 days are dropped), `store.rs` (consent, lists, `attempts.json`), `service.rs`, `schedule.rs` |
| `sqlite_file.rs`, `state_file.rs` | owner-only file helpers |

## Notes
- **Threat feeds.** Off by default. `ws_server/threat_feeds.rs` answers `threatFeedsStatus`/`Enable`/`Disable`/`Findings` to the asking socket only; findings never reach the broadcast, the analysis export or diagnostics. `threatFeedsConsentV2` is pushed with `threatFeedsV1`: `threatFeedsEnable` may carry `feedsDigest` (refused with `consentStale` if it is not this bridge's list), and the status carries `feedsDigest`, `reconsentRequired`, `maxListAgeSecs` and per-feed `expired`. A saved choice for another feed list does not count: off, nothing fetched, until enabled again. Disable removes lists and the choice but keeps `attempts.json` (the one-fetch-an-hour limit). Plans: `docs/superpowers/plans/2026-12-19-threat-ip-matcher-slice1.md`, `...-slice2.md`, `...-threat-feeds-488-followups.md`.
- `history/dormant_tests.rs` limits production access to history. The bridge CLI starts capture from existing consent, and `grpc_server.rs` passes decided pings and accepted prompts to it. `history_off.rs` verifies that the off path creates neither a writer thread nor a queue.
- An accepted prompt holds an arrival pin until its outcome commits, transfers to a loss tally, or is discarded after a generation change. The v3 `history_events` view flags plausible duplicate prompt and ping records and retains both records. In history, `answered_by = gui` can include a silent-mode decision.
- **Schema.** v4 persists age-expiry debt in `meta.expiry_debt_milli`. v5 stores the eviction marker kind privately and prevents ambiguous legacy markers from merging with typed markers. Eviction still appears as `evicted` on the wire. The writer upgrades older supported stores in a transaction. A bridge that knows only v4 refuses v5.
- **Retention.** `history/retention.rs` removes events, unreferenced snapshots and the associated eviction marker in the same transaction. Retention limits both a single age pass and the age bucket, which refills with monotonic uptime. Pressure eviction rechecks process shares when removing a snapshot reference can change its owner. Eviction markers include coalesced repeats. The writer pauses and accounts for losses when pressure persists.
- **History control.** `ws_server/history_control.rs` routes `historyPreview`, `historyClear` and `historyDelete` off the WebSocket task. `historyControlV1` is advertised only when control is available. A connection owns up to two preview tokens, with four total and a 60-second lifetime. Disconnect invalidates its outstanding previews. Results are private to the requesting socket and report partial or unknown outcomes explicitly. `historyScopedDeleteV1` adds `historyRangePreview`/`historyRangeDelete` and `historyRetentionPreview`/`historyRetentionReduce` (`history/control_scoped.rs`): each previews a scope into a token, then removes it in place in chunks with the writer stopped, within `Limits::removal`; a run that stops early is `partiallyRemoved` and is continued by previewing again.
- **Reader memory (E1, `history/reader_sql.rs`).** The reader copies at most a bounded prefix of a stored value into Rust (`substr`), so its own allocation is bounded. SQLite is not: evaluating `substr` over a stored value of up to 100 MiB can materialize that whole value inside SQLite before the prefix is taken. This is documented, not bounded: such a row only exists if the writer stored it, and the writer bounds what it stores.
- **Reader refusals (#437).** A time cut that read no event is `TooExpensive` with `retry: false` at any page size. Above one row the reason says to ask for a smaller page; at one row it says "still too slow at the smallest page: try again later" (a cold cache can cause it). The request is stateless, so no counter can bound a retry loop; the caller backs off on its own schedule. A writer's commit is the only no-event cut that says `retry: true`.
