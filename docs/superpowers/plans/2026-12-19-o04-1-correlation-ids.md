# O04-1: correlation IDs

Spec: [O04 design](../specs/2026-12-19-o04-redacted-support-bundle-and-correlation-ids.md),
Part A, the O04-1 row of the phased breakdown, test-plan items 1 to 3 and the
merge-order risk. Baseline: main `8aaba165`. This plan covers **O04-1 only**:
no log ring, no `supportBundle` message, no GUI lag counters, no bundle.

## Goal

One action ("Allow this program always") can be followed from the GUI log,
through the bridge log, to the daemon's own `[notification] change rule ...
<id>` line, by IDs that carry no content.

## Design (spec A1 and A2, option (a), the envelope)

- `snitchwatch_bridge::corr`: `Corr` (a validated short string, cheap to
  clone, `conn` kept beside it) and `Inbound { corr, message }`.
  - `Corr::from_request_id(&str)` is `Some` only when `valid_request_id`
    holds (1 to 64 bytes of `[A-Za-z0-9-]`).
  - `Corr::assigned(conn, n)` is `b-<conn>-<n>`; `Corr::local()` is
    `b-local-<n>`; `Corr::internal(kind)` is `i-<kind>-<n>`, `n` from one
    process-wide `AtomicU64`.
  - `Display` and `Debug` print only the validated string.
  - `Inbound`'s `Debug` prints the corr and the action name, never the payload.
- `ClientMessage::request_id()` and `ClientMessage::action()` come from one
  `match` with **no wildcard arm** (new module `ws_messages/request_id.rs`), so
  a new variant does not compile until it says whether it carries an id.
- `ws_server`: one connection counter taken in `ws_handler` (accept path), a
  plain per-connection message counter in the receive loop. It assigns Corr
  before routing from the client's valid `requestId` or `b-<conn>-<n>`.
  Inline routes log Corr at debug, and history jobs retain it through the
  worker. Queued messages carry it in `Inbound`.
- The channel is `mpsc::Sender<Inbound>`: `WsHandles.inbound`,
  `serve_with_blocklists`, bridge-cli's channel and `RunningBridge.inbound_tx`.
  Tests and the example send `Inbound::local(msg)` (or `.into()`).
- The consumer loop in bridge-cli destructures the `Inbound`, opens
  `info_span!("ws_request", corr, action)` and runs the whole `try_route`
  chain inside it (`Span::in_scope`, synchronous only). Every `try_route`
  takes `&Corr`. Spawned tasks get a clone of the corr and log it as an
  explicit field; nothing relies on `Span::current()` crossing a spawn.
- `dispatch_via_checked` and every public sender take a **required**
  `corr: &Corr`; no default, no wrapper with the old signature. It logs one
  INFO line `daemon command sent` with explicit `corr`, `conn`, `notif` and
  the notification type (the static enum name). The waiter keeps the corr and
  its send time; the correlated reply logs `daemon reply` with `corr`,
  `conn`, `notif`, `ok`, `elapsed_ms`. The late and unknown reply warnings
  keep their `id` field.
- Send sites are sorted by entry point. Client message: pass its corr.
  Bridge-started (`enforce`, `blocklist`, `leftover`, `orphan`) and
  timer/startup paths: `Corr::internal(kind)`. Tests: `Corr::internal("test")`.
- Prompt rows: `row = ask-<n>` is logged when an `AskRule` arrives, when a
  verdict answers it (with the verdict `Inbound`'s corr) and on timeout. No
  host, path or process.
- GUI (OD7): request ids become `<prefix>-<session>-<n>`, `<session>` a random
  32-bit hex value chosen once per GUI start. The GUI logs the corr at DEBUG
  when the socket sends and when a reply matches a recent request sent on
  that connection. Blocklist pages continue to use their existing stable
  per-GUI identifier across requests.

## Files

`crates/snitchwatch-bridge`: new `src/corr.rs`, `src/ws_messages/request_id.rs`;
`ws_messages.rs` (module line only), `lib.rs`, `ws_server.rs` and its tests,
`daemon_commands.rs` and `daemon_commands/{blocklist,curated,profile}_command.rs`,
`curated/{manager,manager_intent,manager_upgrade,manager_orphans}.rs`,
`blocklists/{daemon_sink,leftover,worker}.rs`, `profiles/enforcer.rs`,
`grpc_server.rs` (three log lines), their test callers.
`crates/snitchwatch-bridge-cli`: `lib.rs`, `running.rs`, `analysis_export.rs`,
`rules_import.rs` and `rules_import/apply.rs`, `rule_commands.rs` and
`rule_commands/steps.rs`, `rule_effect.rs`, the test and example use sites of
`RunningBridge.inbound_tx`. `crates/snitchwatch-kirigami`: the request-id
builders and the DEBUG corr lines. `tests/bridge_protocol_test/rules.rs`.

## Tests (written first)

1. `corr` unit tests: constructors reject invalid ids, the counter is
   monotonic, `Display` shows only validated text, `Inbound` `Debug` has no
   payload. `request_id()` and `action()` are checked per variant group.
2. `ws_server` tests: a valid `requestId` becomes the corr; an invalid one
   (65 bytes, a space) does not and its text is in no log line; two
   connections get different `conn`.
3. `bridge-cli/tests/corr_join.rs` (real orchestrator, isolated
   `XDG_RUNTIME_DIR`, the loader-backed mock daemon, a JSON log subscriber):
   an `addRule` over WebSocket with `requestId` `t-abc-1` logs `daemon command
   sent` with `corr=t-abc-1`, `conn` and `notif=N`, `N` equals the id the mock
   received, and the reply line has the same corr and notif. An invalid id gets
   a `b-<conn>-<n>` corr and appears nowhere. A profile activation carries
   `i-enforce-<n>`. A command from a spawned task (a rules import apply) keeps
   its client corr. `activateProfile` with no id gets a `b-` corr, and two
   connections differ in `conn`.
4. Canary host, path and rule name seeded in the scenario appear in none of the
   captured lines.
5. Mutation checks, one per new guard, reported in the PR.

## Risks

- Hotspots shared with C06-2, P07-2 and H03: `ws_server.rs`, `lib.rs`,
  `grpc_server.rs`, `ws_messages.rs`. Rebase right before the PR.
- A client-chosen corr is a hint, not an identity: nothing uses it for access,
  routing or rate decisions, and every line also carries `conn`.
- The extra INFO line per daemon command adds journal lines. Commands are
  user-driven or profile-driven; blocklist refreshes can send many, so the
  blocklist-started sends log the same line (O04's OD9 decides any change).

## Wire and capability impact

None. No JSON field and no capability string. The GUI's request-id shape
changes, which stays inside `valid_request_id`.
