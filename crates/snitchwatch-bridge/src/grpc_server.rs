//! Bridge-side gRPC server: implements `protocol.UI` and is dialed by
//! opensnitchd as the gRPC client.
//!
//! Replaces the M1 dial-out flow that lived in the now-deleted
//! `grpc_client.rs` and `translator/downstream.rs` envelope hack.

use crate::cache::connections::{ConnectionCache, UnansweredVerdict, Verdict, VerdictResolution};
use crate::cache::rules::{RulesSync, SharedRulesCache};
use crate::client_presence::ClientPresence;
use crate::daemon_alerts::DaemonAlertStore;
use crate::daemon_commands::{DaemonCommands, DaemonTransport};
use crate::daemon_liveness::StreamGuard;
use crate::diagnostics::DiagnosticsCtx;
use crate::filter_pause::FilterPause;
use crate::history::guard::DecisionOutcome;
use crate::history::record::AnsweredBy;
use crate::notice::NoticeBus;
use crate::process_details::{self, Epoch, Prepared, ProcessDetails, Source};
use crate::translator::connection::{connection_to_row, event_to_row};
use crate::translator::verdict::{once_rule, verdict_to_rule};
use crate::tray_state::{TrayState, TrayStatePublisher};
use crate::ws_messages::{AutoAnswer, ConnectionRow, ServerMessage};
use snitchwatch_proto::protocol::ui_server::{Ui, UiServer};
use snitchwatch_proto::protocol::{
    Action, Alert, ClientConfig, Connection, MsgResponse, Notification, NotificationReply,
    PingReply, PingRequest, Rule,
};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::Duration;
use tokio::sync::{broadcast, Mutex};
use tokio_stream::Stream;
use tonic::{Request, Response, Status, Streaming};
use tracing::{debug, info, warn};

/// Re-exported so existing call sites (and anything that historically
/// imported it from here) keep working; `daemon_watchdog`/`diagnostics` now
/// import [`crate::daemon_liveness::DaemonLiveness`] directly instead —
/// this gRPC service module shouldn't be a dependency of the watchdog.
pub use crate::daemon_liveness::DaemonLiveness;

/// How long a `RecentBlock` tray state stays up before reverting to
/// whatever `Idle`/`Pending(n)` the cache actually holds. A UX default with
/// no prior precedent in this codebase to match (long enough for a glance
/// at the tray tooltip, short enough not to hide a still-accurate `Pending`
/// count for long) — easy to tune later, not a measured value.
const RECENT_BLOCK_TTL: Duration = Duration::from_secs(5);

/// Largest daemon message decoded (tonic's own default, made explicit). The
/// biggest is a `Subscribe` carrying the full rule list, which
/// `cache::rules::MAX_SNAPSHOT_RULES` bounds again after decoding.
pub(crate) const MAX_DAEMON_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

/// Bridge-side gRPC server state. Handed to `UiServer::new` for tonic.
#[derive(Clone)]
pub struct UiService {
    cache: Arc<Mutex<ConnectionCache>>,
    broadcast: broadcast::Sender<ServerMessage>,
    next_ask_id: Arc<AtomicU64>,
    tray_pub: Arc<TrayStatePublisher>,
    notice_bus: Arc<NoticeBus>,
    /// Refreshed by every daemon-facing handler; read by
    /// `daemon_watchdog::run` (via [`Self::liveness_handle`]) to detect a
    /// stale/unreachable daemon. See [`DaemonLiveness`]'s doc comment for
    /// why raw ping recency alone isn't enough.
    liveness: DaemonLiveness,
    /// Guards `RecentBlock`'s revert timer against a race between two
    /// blocks in quick succession: each spawned revert only fires if this
    /// counter still matches the value it captured at spawn time, so an
    /// older block's timer never stomps a newer block's still-live display.
    block_generation: Arc<AtomicU64>,
    /// The user's timed filtering pause (tray "Pause filtering", issue #47).
    /// Unlike `liveness`/`block_generation`, this must be *writable* from
    /// outside `UiService` (the inbound `ClientMessage` pump sets it through
    /// `client_presence::apply_pause_request`) as well as readable from
    /// inside `ask_rule` — the same shape `tray_pub`/`cache` already have —
    /// so it's a genuine constructor parameter, not internal-only state. See
    /// `docs/superpowers/plans/2026-07-12-tray-filter-off.md`.
    filter_pause: Arc<FilterPause>,
    client_presence: ClientPresence,
    /// Set on every `subscribe()` call from opensnitchd's `is_firewall_running`
    /// field on its `ClientConfig`; read by a later diagnostics report
    /// assembler (via [`Self::firewall_status_handle`]) alongside the local
    /// kernel checks. `None` until the daemon has subscribed at least once.
    firewall_status: Arc<StdMutex<Option<bool>>>,
    /// Most recent ERROR/WARNING alert per `Alert.What`, recorded by
    /// `post_alert` and overlaid by `DiagnosticsCtx::report()` onto the
    /// existing checks (see `daemon_alerts` module doc for the issue #6
    /// rationale). Deliberately *not* cleared on `subscribe()` — see that
    /// module's doc comment for why; it's cleared explicitly by
    /// `ClientMessage::RecheckDiagnostics` instead (via
    /// `DiagnosticsCtx::clear_alerts`, in `snitchwatch-bridge-cli::run`).
    alert_store: Arc<DaemonAlertStore>,
    /// Late-bound handle to the full diagnostics assembler, so `post_alert`
    /// can push a fresh `DiagnosticsReport` the moment a daemon alert
    /// arrives, rather than waiting for the next poll/recheck.
    ///
    /// This can't be a constructor parameter: `DiagnosticsCtx::new` needs
    /// `firewall_status_handle()`/`alert_store_handle()` from an already-
    /// constructed `UiService`, so building it first isn't possible without
    /// either duplicating that state outside `UiService` or breaking every
    /// existing test call site that only expects the five original
    /// constructor args. `snitchwatch-bridge-cli::run` fills this in via
    /// [`Self::diagnostics_ctx_slot`] once `DiagnosticsCtx` exists; unset
    /// (e.g. in most unit tests here) means `post_alert` still records the
    /// alert but skips the push broadcast.
    diagnostics_ctx: Arc<OnceLock<Arc<DiagnosticsCtx>>>,
    /// Outbound rule commands and reply correlation (`daemon_commands`);
    /// internal for the same reason as [`Self::diagnostics_ctx`].
    commands: DaemonCommands,
    /// The daemon's rule list (issue #48): staged per connection by
    /// `subscribe`, committed on that connection's HELLO.
    rules: RulesSync,
    /// Who holds the daemon's single prompt slot (`crate::prompt_slot`).
    prompt_slot: crate::prompt_slot::PromptSlotHandle,
    /// The daemon's own settings from its latest `subscribe`
    /// (`crate::daemon_config`).
    daemon_config: crate::daemon_config::SharedDaemonConfig,
    /// The daemon's version from its latest `ping` that reported a readable
    /// one (never `subscribe`: see `SharedDaemonVersion`); `commands` checks
    /// rules against it.
    daemon_version: crate::daemon_config::SharedDaemonVersion,
    /// Generation bumped each time a `ping` changes [`Self::daemon_version`].
    daemon_version_changed: Arc<tokio::sync::watch::Sender<u64>>,
    /// How long a prompt waits before the bridge answers it itself
    /// (`crate::deferred_answers`).
    answer_timeout: Duration,
    /// Names `user.name` uids for display (`crate::accounts`); none in
    /// tests unless one sets a fake.
    account_lookup: Option<crate::accounts::AccountLookup>,
    process_details: Option<Arc<ProcessDetails>>,
    /// Connection history capture (`crate::history::capture`). `None`, the
    /// only value production code gives it while history is off, bypasses
    /// capture for both pings and prompts.
    history_capture: Option<crate::history::control::CaptureSlot>,
    /// Known-malware-IP matching (`crate::threat_feeds`). `None` when the
    /// bridge has no state folder to keep the user's choice in.
    threat_feeds: Option<Arc<crate::threat_feeds::service::ThreatFeeds>>,
}

impl UiService {
    pub fn new(
        cache: Arc<Mutex<ConnectionCache>>,
        broadcast: broadcast::Sender<ServerMessage>,
        tray_pub: Arc<TrayStatePublisher>,
        notice_bus: Arc<NoticeBus>,
        filter_pause: Arc<FilterPause>,
    ) -> Self {
        let rules = RulesSync::new(broadcast.clone());
        let prompt_slot =
            crate::prompt_slot::PromptSlotHandle::new(broadcast.clone(), notice_bus.clone());
        let daemon_version = crate::daemon_config::SharedDaemonVersion::default();
        Self {
            cache,
            broadcast,
            next_ask_id: Arc::new(AtomicU64::new(1)),
            tray_pub,
            notice_bus,
            liveness: DaemonLiveness::new(),
            block_generation: Arc::new(AtomicU64::new(0)),
            filter_pause,
            client_presence: ClientPresence::default(),
            firewall_status: Arc::new(StdMutex::new(None)),
            alert_store: Arc::new(DaemonAlertStore::new()),
            diagnostics_ctx: Arc::new(OnceLock::new()),
            commands: DaemonCommands::new(DaemonTransport::Tcp, rules.clone())
                .with_daemon_version(daemon_version.clone()),
            daemon_version,
            daemon_version_changed: Arc::new(tokio::sync::watch::channel(0).0),
            rules,
            prompt_slot,
            daemon_config: Default::default(),
            answer_timeout: crate::deferred_answers::ANSWER_TIMEOUT,
            account_lookup: None,
            process_details: None,
            history_capture: None,
            threat_feeds: None,
        }
    }

    /// Check each new connection destination against the threat feeds the
    /// user turned on. One bounded in-memory lookup; a no-op while off.
    pub fn with_threat_feeds(
        mut self,
        service: Arc<crate::threat_feeds::service::ThreatFeeds>,
    ) -> Self {
        self.threat_feeds = Some(service);
        self
    }

    /// Record the decided events of every `ping` in connection history.
    /// Called only with a capture [`crate::history::capture::start`] made,
    /// which exists only while history is enabled.
    /// The capture that exists now, if any. Asked on every use.
    fn recorder(&self) -> Option<Arc<crate::history::capture::Capture>> {
        self.history_capture.as_ref().and_then(|slot| slot.get())
    }

    pub fn with_history_capture(self, capture: Arc<crate::history::capture::Capture>) -> Self {
        self.with_history_slot(capture.into())
    }

    /// [`with_history_capture`](Self::with_history_capture) for a capture
    /// that a control operation may replace: every use asks the slot, so no
    /// call keeps a capture that a clear or a disable has stopped.
    pub fn with_history_slot(mut self, slot: crate::history::control::CaptureSlot) -> Self {
        self.history_capture = Some(slot);
        self
    }

    /// Name `user.name` uids for display with `lookup`
    /// (`crate::accounts::system_lookup` in production).
    pub fn with_account_lookup(mut self, lookup: crate::accounts::AccountLookup) -> Self {
        self.account_lookup = Some(lookup);
        self
    }

    pub fn with_process_details(mut self, handle: Arc<ProcessDetails>) -> Self {
        self.process_details = Some(handle);
        self
    }

    fn process_details_epoch(&self) -> Option<Epoch> {
        self.process_details.as_ref()?.capture_epoch()
    }

    fn prepare_process_details(
        &self,
        epoch: Epoch,
        conn: &Connection,
        row: &ConnectionRow,
        source: Source,
    ) -> Prepared {
        let owner = (!matches!(conn.user_id, 65534 | u32::MAX)).then_some(conn.user_id);
        let home = owner.and_then(|uid| self.rules.owner_home(uid));
        if let (None, Some(uid), Some(lookup)) = (&home, owner, &self.account_lookup) {
            self.rules
                .learn_homes_detached(lookup, std::collections::BTreeSet::from([uid]));
        }
        process_details::prepare(epoch, conn, home.as_deref(), source, row.started_at_ms)
    }

    /// Tests shorten the time a prompt waits for a person.
    pub fn with_answer_timeout(mut self, timeout: Duration) -> Self {
        self.answer_timeout = timeout;
        self
    }

    /// The daemon's settings from its latest `subscribe`.
    pub fn daemon_config_handle(&self) -> crate::daemon_config::SharedDaemonConfig {
        self.daemon_config.clone()
    }

    /// The daemon's version from its latest readable `ping`.
    pub fn daemon_version_handle(&self) -> crate::daemon_config::SharedDaemonVersion {
        self.daemon_version.clone()
    }

    /// The prompt slot, for the `RequestSnapshot` answer.
    pub fn prompt_slot_handle(&self) -> crate::prompt_slot::PromptSlotHandle {
        self.prompt_slot.clone()
    }

    pub fn with_client_presence(mut self, presence: ClientPresence) -> Self {
        self.client_presence = presence;
        self
    }

    pub fn client_presence(&self) -> ClientPresence {
        self.client_presence.clone()
    }

    /// TCP (the default) fans commands out to every open daemon stream; the
    /// root-only Unix socket uses the current one, and its counters judge a
    /// bridge restart's hit-count gap (N3). Call before taking handles.
    pub fn with_daemon_transport(mut self, transport: DaemonTransport) -> Self {
        self.commands = DaemonCommands::new(transport, self.rules.clone())
            .with_daemon_version(self.daemon_version.clone());
        self.rules.hits().set_daemon_transport(transport);
        self
    }

    /// Outbound rule commands (see [`Self::commands`]).
    pub fn daemon_commands(&self) -> DaemonCommands {
        self.commands.clone()
    }

    /// The bridge's copy of the daemon's rule list.
    pub fn rules_handle(&self) -> SharedRulesCache {
        self.rules.cache()
    }

    /// Per-rule hit counts, for the state directory wiring, the snapshot
    /// answer and shutdown.
    pub fn rule_hits_handle(&self) -> crate::cache::rule_hits_handle::RuleHitsHandle {
        self.rules.hits()
    }

    /// Generation bumped each time a daemon rule snapshot is committed: the
    /// blocklist reconcile trigger (issue #45).
    pub fn rules_synced(&self) -> tokio::sync::watch::Receiver<u64> {
        self.rules.synced()
    }

    /// Generation bumped each time a `ping` changes the stored daemon
    /// version: the profile enforcer's recheck trigger, since a pass run
    /// before the first `ping` checked rules against v1.8.0's policy.
    pub fn daemon_version_changed(&self) -> tokio::sync::watch::Receiver<u64> {
        self.daemon_version_changed.subscribe()
    }

    /// Convenience: wrap into a tonic `UiServer<UiService>` ready for
    /// `Server::builder().add_service(...)`.
    /// The decode limit is explicit: it bounds one `Subscribe` rule snapshot.
    pub fn into_server(self) -> UiServer<Self> {
        UiServer::new(self).max_decoding_message_size(MAX_DAEMON_MESSAGE_BYTES)
    }

    /// Handle to the daemon-liveness tracker, for `daemon_watchdog::run` and
    /// `DiagnosticsCtx` to poll. Exposed as an accessor (not a `new()`
    /// parameter) so existing call sites don't need to change.
    pub fn liveness_handle(&self) -> DaemonLiveness {
        self.liveness.clone()
    }

    /// Handle to the last-observed firewall status (from opensnitchd's
    /// `subscribe()` handshake), for a later diagnostics report assembler
    /// to poll. Exposed as an accessor for the same reason as
    /// `liveness_handle`.
    pub fn firewall_status_handle(&self) -> Arc<StdMutex<Option<bool>>> {
        self.firewall_status.clone()
    }

    /// Handle to the daemon-alert store, for `DiagnosticsCtx::new` to overlay
    /// onto its checks. Exposed as an accessor for the same reason as
    /// `firewall_status_handle`.
    pub fn alert_store_handle(&self) -> Arc<DaemonAlertStore> {
        self.alert_store.clone()
    }

    /// Late-binds the diagnostics assembler `post_alert` pushes a fresh
    /// report through. Callable exactly once per `UiService`; a second call
    /// is a no-op (mirrors `OnceLock::set`'s own semantics) since only one
    /// `DiagnosticsCtx` is ever constructed per bridge run. See
    /// [`Self::diagnostics_ctx`]'s doc comment for why this is late-bound
    /// rather than a constructor parameter.
    pub fn set_diagnostics_ctx(&self, ctx: Arc<DiagnosticsCtx>) {
        let _ = self.diagnostics_ctx.set(ctx);
    }
}

#[tonic::async_trait]
impl Ui for UiService {
    async fn ping(&self, request: Request<PingRequest>) -> Result<Response<PingReply>, Status> {
        let peer = crate::daemon_peer::conn_key(&request);
        let refresh_supported = self.observe_evidence(&request);
        let req = request.into_inner();
        let id = req.id;

        // Every ping (not just ones carrying stats) counts as evidence the
        // daemon is alive — see `DaemonLiveness`'s doc comment for why this
        // is only one of several signals the bridge treats as a heartbeat.
        self.liveness.touch();

        let version = req
            .stats
            .as_ref()
            .and_then(|stats| crate::daemon_config::DaemonVersion::parse(&stats.daemon_version));
        if self
            .commands
            .observe_ping(peer, version, req.stats.as_ref().map(Into::into), true)
        {
            self.daemon_version_changed
                .send_modify(|generation| *generation += 1);
        }

        // The daemon's periodic Ping carries `Statistics.events`: recent
        // connections it matched (and decided) against a *pre-existing*
        // rule, entirely without going through the interactive `AskRule`
        // flow above, and, with the bazzite-tower fork, connections its
        // default action decided (E3, `event_to_row`). This is the only place
        // the bridge learns about that traffic and what governed it —
        // surface each as a decided row so the Connections view's rule-match
        // diagnostics cover every connection, not just the ones the user was
        // prompted for.
        if let Some(mut stats) = req.stats {
            self.prompt_slot.observe(
                stats.rule_misses,
                stats.uptime,
                *self.rules.synced().borrow(),
            );
            let upstream_loss =
                self.rules
                    .record_hits(&stats.events, stats.uptime, stats.rule_hits);
            // In memory only; never from WS `Lagged`, which is a slow GUI.
            // Begun here, before anything awaits, and finished once the
            // events are queued: the previous ping's guard holds until then,
            // and a cancelled handler's ticket counts its events as lost.
            let recorder = self.recorder();
            let ping = recorder
                .as_ref()
                .map(|capture| capture.begin_ping(upstream_loss, stats.events.len() as u64));
            // Its own statement: neither this nor `record_hits` may run under
            // the rules cache lock the next block takes.
            self.rules
                .observe_daemon_rules(stats.rules, stats.uptime, self.commands.in_flight());
            // Keep the event order aligned with the translated rows for both
            // private intake and history. No sensitive field is copied.
            let details_epoch = self.process_details_epoch();
            let (new_rows, sources): (Vec<_>, Vec<_>) = {
                let rules = self.rules_handle();
                let rules = rules.lock().unwrap_or_else(|e| e.into_inner());
                let listed = |name: &str| rules.rules().map(|r| r.contains_key(name));
                stats
                    .events
                    .iter()
                    .enumerate()
                    .filter_map(|(index, event)| {
                        event_to_row(event, listed).map(|row| (row, index))
                    })
                    .unzip()
            };
            // Prepare before waiting for the live cache. Staging uses the
            // same limits as the retained store, regardless of Ping size.
            let mut prepared = process_details::Store::default();
            let mut translated = sources.iter().zip(&new_rows).peekable();
            for (index, event) in stats.events.iter_mut().enumerate() {
                let row = translated.next_if(|(source, _)| **source == index);
                if let Some(conn) = event.connection.as_mut() {
                    if let Some((epoch, (_, row))) = details_epoch.zip(row) {
                        let details = self.prepare_process_details(epoch, conn, row, Source::Event);
                        prepared.insert(row.id.clone(), details, tokio::time::Instant::now());
                    }
                    crate::translator::connection::discard_process_inputs(conn);
                }
            }
            if !new_rows.is_empty() {
                {
                    let mut cache = self.cache.lock().await;
                    for row in &new_rows {
                        cache.insert_decided(row.clone());
                        cache.retain_process_details(&row.id, prepared.take(&row.id));
                    }
                }
                // Threat feeds, with no lock held: one bounded in-memory lookup
                // per new row, a no-op while the user has them off.
                if let Some(threat) = &self.threat_feeds {
                    for row in &new_rows {
                        threat.observe(row);
                    }
                }
                if self.broadcast.receiver_count() > 0 {
                    let msg = ServerMessage::InsertConnectionRows { rows: new_rows };
                    if let Err(e) = self.broadcast.send(msg) {
                        warn!(error = %e, "ping: broadcast send failed");
                    }
                }
            }
            // History, last: after the cache lock (and the rules lock above)
            // is dropped and the live rows are out. Bounded, never waits.
            if let Some(capture) = &recorder {
                if !sources.is_empty() {
                    let captured: Vec<_> =
                        sources.iter().map(|&index| &stats.events[index]).collect();
                    capture.observe(&captured);
                }
            }
            if let Some(ping) = ping {
                ping.finish();
            }

            // Aggregate counters from the same `Statistics` payload (issue
            // #19). Not gated on `new_rows` being non-empty — `stats.events`
            // and the scalar counters are independent fields on the same
            // message, so a `Statistics` with only scalars still broadcasts.
            // Note the daemon itself, not this bridge, controls *whether* a
            // `Statistics` payload is sent at all: `Serialize()` returns
            // `nil` when it has no new events since the last ping
            // (`vendor/opensnitch/daemon/statistics/stats.go:266`), and the
            // client then skips the Ping RPC entirely
            // (`vendor/opensnitch/daemon/client.go:337-341`) — so on an idle
            // system with no new connection activity, the daemon simply
            // doesn't ping, and these counters (uptime included) can go
            // stale until the next one. This broadcast itself stays
            // unconditional on `stats` being present, defensively, in case
            // that upstream gating ever changes.
            if self.broadcast.receiver_count() > 0 {
                let stats_msg = ServerMessage::DaemonStatistics {
                    daemon_version: crate::translator::verdict::sanitize_for_display(
                        &stats.daemon_version,
                        32,
                    ),
                    uptime: stats.uptime,
                    rules: stats.rules,
                    connections: stats.connections,
                    ignored: stats.ignored,
                    accepted: stats.accepted,
                    dropped: stats.dropped,
                    rule_hits: stats.rule_hits,
                    rule_misses: stats.rule_misses,
                };
                if let Err(e) = self.broadcast.send(stats_msg) {
                    warn!(error = %e, "ping: daemon statistics broadcast send failed");
                }
            }
        }

        let mut reply = Response::new(PingReply { id });
        if refresh_supported {
            self.offer_refresh(&mut reply);
        }
        Ok(reply)
    }

    async fn ask_rule(&self, request: Request<Connection>) -> Result<Response<Rule>, Status> {
        self.liveness.touch();
        let mut conn = request.into_inner();
        let ask_id = self.next_ask_id.fetch_add(1, Ordering::Relaxed);
        // Before the presence check: a connection nobody was asked about
        // (no GUI open) is still a new connection to check.
        if let Some(threat) = self.threat_feeds.as_ref().filter(|t| t.is_enabled()) {
            threat.observe(&connection_to_row(&conn, ask_id));
        }

        // Checked before the pause shortcut: a pause is a GUI user's choice
        // and must not outlive every GUI session. With no authenticated GUI
        // the daemon applies its own default action, paused or not
        // (security review 2026-10-07, issue #47).
        let Some(mut admission) = self.client_presence.admit() else {
            // No row exists for this prompt: a standing label, not a gap.
            if let Some(capture) = self.recorder() {
                capture.note_no_gui_prompt();
            }
            return Err(Status::unavailable("no authenticated GUI session"));
        };
        let decision = self
            .recorder()
            .and_then(|capture| capture.begin_decision(&conn));

        let row = connection_to_row(&conn, ask_id);
        let details = self
            .process_details_epoch()
            .map(|epoch| self.prepare_process_details(epoch, &conn, &row, Source::Prompt));
        crate::translator::connection::discard_process_inputs(&mut conn);
        // Captured before `row` moves into the broadcast message below.
        // Both `row.process` and `row.dst_host` are attacker-influenced
        // (`row.process` is the basename of `process_path`: daemon-attested
        // *existence*, but a local user still picks the path/basename text
        // itself, e.g. `/tmp/<b>evil</b>` or a binary named with an ANSI
        // escape — not the "safe, daemon-attested" class
        // `translator::verdict`'s module doc means by `process_path` being
        // trusted; only its *authenticity* as "this really is what ran" is
        // trusted, not its byte content). Every display-bound consumer —
        // the WS degradation notice, notification bodies, and the tray
        // `RecentBlock` tooltip (issue #15) — must get the sanitized form.
        let safe_what = display_summary(&row.process, &row.dst_host);
        let slot_what = crate::prompt_slot::plain_summary(&row.process, &row.dst_host);
        let row_id = row.id.clone();
        // The row's `ask-<n>` id only: no process, host or path (O04-1).
        info!(row = %row_id, "prompt arrived");
        let verdict_rx = {
            let mut cache = self.cache.lock().await;
            // Filtering paused (tray "Pause filtering"): auto-allow (Once)
            // without prompting; the daemon's DefaultAction is untouched, so a
            // crashed bridge still hits it (plans/2026-07-12-tray-filter-off.md).
            // `applies_to` checks the deadline (an expired pause stops at once)
            // and that this admission's GUI-session generation set the pause,
            // under the presence lock (issue #47). Decided under the cache
            // lock, which the pause's scan of waiting prompts holds too, so an
            // Ask is never left waiting once a pause applies (issue #78,
            // `pause_answers`).
            if self.filter_pause.applies_to(&admission) {
                self.allow_on_arrival(&mut cache, row, details);
                drop(cache);
                let now_secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                let rule = once_rule(
                    Verdict::Allow,
                    crate::ws_messages::VerdictScope::ThisHost,
                    &conn,
                    now_secs,
                );
                if let Some(decision) = decision {
                    decision.settle(DecisionOutcome::Replied {
                        rule: &rule,
                        answered_by: AnsweredBy::FilterPaused,
                    });
                }
                return Ok(Response::new(rule));
            }
            // Pending from here: the bridge answers it at this deadline if
            // nobody does (`deferred_answers`).
            let row = crate::deferred_answers::with_answer_deadline(row, self.answer_timeout);
            let Some(receiver) =
                cache.insert_admitted(row.clone(), admission.clone(), self.broadcast.clone())
            else {
                drop(cache);
                if let Some(decision) = decision {
                    decision.settle(DecisionOutcome::Error { action: None });
                }
                return Err(Status::unavailable(
                    "authenticated GUI session lost before admission",
                ));
            };
            cache.retain_process_details(&row.id, details);
            // Publish insertion under the settlement mutex so cancellation
            // cannot publish removal first and leave a stale prompt behind.
            let _ = self
                .broadcast
                .send(ServerMessage::InsertConnectionRows { rows: vec![row] });
            // Every desktop notifier puts this in a body that freedesktop
            // servers render as markup (#44 security review S3).
            self.notice_bus.send(crate::notice::Notice::Pending {
                row_id: ask_id,
                process: crate::translator::verdict::sanitize_for_display(&conn.process_path, 128),
            });
            receiver
        };
        let _pending_cleanup = PendingCleanup::hold(self, row_id.clone(), ask_id, slot_what);
        // Moved in after cleanup is held, so cancellation drops the receiver
        // first.
        let resolution = match self
            .wait_for_answer(&row_id, &mut admission, verdict_rx)
            .await
        {
            Ok(resolution) => resolution,
            Err(unanswered) => {
                if matches!(
                    unanswered,
                    answer_wait::Unanswered::Settled(UnansweredVerdict::TimedOut(_))
                ) {
                    info!(row = %row_id, "prompt timed out");
                }
                if let Some(decision) = decision {
                    let outcome = match unanswered {
                        answer_wait::Unanswered::GuiLost
                        | answer_wait::Unanswered::Settled(UnansweredVerdict::GuiLost) => {
                            DecisionOutcome::GuiLost
                        }
                        answer_wait::Unanswered::Settled(UnansweredVerdict::TimedOut(action)) => {
                            DecisionOutcome::Timeout { action }
                        }
                        answer_wait::Unanswered::Settled(UnansweredVerdict::Deferred(action)) => {
                            DecisionOutcome::Error { action }
                        }
                        answer_wait::Unanswered::Closed => DecisionOutcome::Error { action: None },
                    };
                    decision.settle(outcome);
                }
                return Err(unanswered.into_status());
            }
        };

        if resolution.verdict == Verdict::Deny {
            self.publish_recent_block(safe_what.clone()).await;

            // FIX 2 (issue #14 security review): a narrowed Deny
            // under-blocks relative to what the pending-decision dialog
            // offered, so the client must be told — not left to assume the
            // wider block applied. `degradation.describe()` is always a
            // fixed, safe string (see `ScopeDegradation`'s doc comment) —
            // only `safe_what` (the process/host summary) needed
            // display-boundary sanitization.
            if let Some(degradation) = crate::translator::verdict::scope_degradation(
                resolution.scope,
                resolution.verdict,
                &conn,
            ) {
                let reason = degradation.describe().to_string();

                // Round 2 of the issue #14 security review (HIGH): this
                // MUST reach the WS client as a real protocol message, not
                // only the desktop `Notice` bus below — that bus is
                // consumed solely by the desktop notifiers, so a headless
                // `bridge-cli`, an unattended GUI, or a session with no
                // D-Bus notification server previously got no signal at
                // all that the block had been narrowed.
                if self.broadcast.receiver_count() > 0 {
                    let msg = ServerMessage::DenyScopeNarrowed {
                        row_id: row_id.clone(),
                        reason: reason.clone(),
                    };
                    if let Err(e) = self.broadcast.send(msg) {
                        warn!(error = %e, "deny-scope-narrowed broadcast send failed");
                    }
                }

                self.notice_bus
                    .send(crate::notice::Notice::DenyScopeNarrowed {
                        row_id: ask_id,
                        what: safe_what,
                        reason,
                    });
            }
        }

        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let rule = self.verdict_reply(resolution, &conn, row_id, ask_id, now_secs);
        if let Some(decision) = decision {
            let answered_by = match resolution.auto_answer {
                None => AnsweredBy::Gui,
                Some(AutoAnswer::FilterPaused) => AnsweredBy::FilterPaused,
                Some(_) => AnsweredBy::Unknown,
            };
            decision.settle(DecisionOutcome::Replied {
                rule: &rule,
                answered_by,
            });
        }
        Ok(Response::new(rule))
    }

    async fn subscribe(
        &self,
        request: Request<ClientConfig>,
    ) -> Result<Response<ClientConfig>, Status> {
        // The received list predates any refusal, and any newer Subscribe,
        // arriving during account lookup. Preserve that order instead of
        // capturing it after the await (#115).
        let receipt = self.rules.receive();
        self.liveness.touch();
        let conn = crate::daemon_peer::conn_key(&request);
        let instance = self.instance(&request);
        let refresh = self
            .refresh_id(&request)
            .map_err(Status::failed_precondition)?;
        let cfg = request.into_inner();
        if let Some(id) = refresh {
            if !self.commands.refresh_rules(conn, cfg.rules, receipt, id) {
                return Err(Status::failed_precondition(
                    "no matching current rule stream",
                ));
            }
            let mut response = Response::new(ClientConfig::default());
            evidence::acknowledge(&mut response);
            return Ok(response);
        }
        // Only legacy peers rely on the age heuristic at Subscribe. Tagged
        // snapshots wait for the matching stream to become current.
        if instance.is_none() {
            self.sync_evidence(true);
        }
        // `cfg.version` is the daemon host's kernel release
        // (`core.GetKernelVersion()`, `daemon/ui/notifications.go`), not
        // opensnitchd's: logged only, never stored as the daemon version.
        info!(client = %cfg.name, kernel = %cfg.version, "client subscribed");
        // Never log `cfg.config` itself: see `daemon_config`.
        self.daemon_config
            .set(crate::daemon_config::DaemonConfigView::parse(&cfg.config));
        if let Some(lookup) = &self.account_lookup {
            self.rules.learn_account_names(lookup, &cfg.rules).await;
        }
        // Staged until this connection's stream says HELLO (see `cache::rules`).
        self.rules
            .stage_received_from(conn, cfg.rules.clone(), receipt, instance);
        {
            let mut guard = self
                .firewall_status
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *guard = Some(cfg.is_firewall_running);
        }
        Ok(Response::new(cfg))
    }

    async fn post_alert(&self, request: Request<Alert>) -> Result<Response<MsgResponse>, Status> {
        self.liveness.touch();
        let instance = self.instance(&request);
        let alert = request.into_inner();
        info!(id = alert.id, type_ = alert.r#type, "alert received");

        // An unrecognized `What` value used to be coerced to `Generic` —
        // now that `Generic` is a meaningful bucket the diagnostics overlay
        // text-classifies (see `daemon_alerts::GenericTopic::classify`),
        // silently relabeling a genuinely-unknown value as `Generic` would
        // feed the classifier data that was never actually reported as
        // GENERIC. Skip recording instead.
        let Ok(what) = snitchwatch_proto::protocol::alert::What::try_from(alert.what) else {
            debug!(
                what = alert.what,
                "post_alert: unrecognized What value, not recording"
            );
            return Ok(Response::new(MsgResponse { id: alert.id }));
        };
        let text = match &alert.data {
            Some(snitchwatch_proto::protocol::alert::Data::Text(text)) => Some(text.clone()),
            Some(_) => {
                debug!("post_alert: dropping non-text alert payload");
                None
            }
            None => None,
        };
        if let Some(text) = text {
            let recorded = self.commands.with_current_instance(|current| {
                self.alert_store
                    .record_from(instance, current, what, alert.r#type, text)
            });
            if !recorded {
                return Ok(Response::new(MsgResponse { id: alert.id }));
            }
            // Push a fresh report immediately so the GUI's diagnostics
            // banner reacts without waiting for a manual recheck. Recording
            // above already happened even if no `DiagnosticsCtx` is wired up
            // yet (e.g. most unit tests here) — only the push is skipped.
            if let Some(ctx) = self.diagnostics_ctx.get() {
                // `receiver_count() > 0` is a cosmetic short-circuit, not a
                // correctness guard: `broadcast::Sender::send` already
                // returns `Err` (silently handled below) with zero
                // receivers, and the alert is retained in `alert_store`
                // either way — a client that subscribes later still gets it
                // via the next `report()`.
                if self.broadcast.receiver_count() > 0 {
                    if let Err(e) = ctx.publish(&self.broadcast) {
                        warn!(error = %e, "post_alert: broadcast send failed");
                    }
                }
            }
        }

        Ok(Response::new(MsgResponse { id: alert.id }))
    }

    type NotificationsStream =
        Pin<Box<dyn Stream<Item = Result<Notification, Status>> + Send + 'static>>;

    async fn notifications(
        &self,
        request: Request<Streaming<NotificationReply>>,
    ) -> Result<Response<Self::NotificationsStream>, Status> {
        info!("notifications stream opened");
        // The stream being open is itself proof of life — see
        // `DaemonLiveness`'s doc comment for why this is the authoritative
        // signal for an idle-but-connected daemon. `StreamGuard` ties the
        // decrement to Drop (not just the loop's normal exit) so a panic
        // partway through the reply loop can't wedge the counter open
        // forever — see `StreamGuard`'s doc comment.
        let guard = StreamGuard::open(self.liveness.clone());
        // Registered before the reply loop, so HELLO can't race it; dropped on loop end/unwind.
        let (registration, mut rx) = self.commands.open_stream_with_instance(
            crate::daemon_peer::conn_key(&request),
            self.instance(&request),
        );
        let service = self.clone();
        let mut inbound = request.into_inner();
        tokio::spawn(async move {
            let _guard = guard;
            while let Ok(Some(reply)) = inbound.message().await {
                service.liveness.touch();
                info!(
                    id = reply.id,
                    code = reply.code,
                    "notification reply from daemon"
                );
                if service.commands.on_reply(registration.id(), &reply) {
                    service.sync_evidence(false);
                }
            }
            drop(registration);
            service.sync_evidence(false);
            warn!("notification reply stream ended");
            // `_guard` drops here (or during an unwind, if the loop above
            // ever panics), closing the stream.
        });

        // Relay outbound commands (rule enable/disable/delete) to this daemon.
        //
        // NEVER yield `Notification::default()`. Its `type` is `Action::None`
        // (0), and the daemon treats `ntf.Type <= Action_NONE` as "server
        // ordered to close notifications" and tears the stream down
        // (`vendor/opensnitch/daemon/ui/notifications.go:409-412`). The
        // placeholder this replaced would have done exactly that. Producers go
        // through `daemon_commands()`, and `Action::None` is filtered here
        // as a second line of defence. Ends when the stream is closed.
        let outbound = async_stream::try_stream! {
            while let Some(notification) = rx.recv().await {
                if notification.r#type == Action::None as i32 {
                    warn!(
                        id = notification.id,
                        "refusing to send a NONE-typed notification; it would close \
                         the daemon's stream"
                    );
                    continue;
                }
                debug!(
                    id = notification.id,
                    action = notification.r#type,
                    rules = notification.rules.len(),
                    "sending notification to daemon"
                );
                yield notification;
            }
        };

        Ok(Response::new(
            Box::pin(outbound) as Self::NotificationsStream
        ))
    }
}

/// Display-boundary "process → host" summary for notifications and the tray
/// `RecentBlock` tooltip. Both inputs are attacker-influenced text (see the
/// call site in [`Ui::ask_rule`]) and must pass through
/// [`sanitize_for_display`](crate::translator::verdict::sanitize_for_display)
/// before reaching any UI surface.
pub(crate) fn display_summary(process: &str, dst_host: &str) -> String {
    format!(
        "{} → {}",
        crate::translator::verdict::sanitize_for_display(process, 64),
        crate::translator::verdict::sanitize_for_display(dst_host, 64)
    )
}

#[path = "grpc_server/answer_wait.rs"]
mod answer_wait;
mod evidence;

#[path = "grpc_server/pending_cleanup.rs"]
mod pending_cleanup;
use pending_cleanup::PendingCleanup;

#[path = "grpc_server/replies.rs"]
mod replies;

#[cfg(test)]
#[path = "grpc_server/tests/mod.rs"]
mod tests;

#[cfg(test)]
#[path = "grpc_server/refusal_tests.rs"]
mod refusal_tests;

#[cfg(test)]
#[path = "grpc_server/prompt_slot_tests.rs"]
mod prompt_slot_tests;

#[cfg(test)]
#[path = "grpc_server/rule_hits_tests.rs"]
mod rule_hits_tests;

#[cfg(test)]
#[path = "grpc_server/pause_answer_tests.rs"]
mod pause_answer_tests;

#[cfg(test)]
#[path = "grpc_server/answer_timeout_tests.rs"]
mod answer_timeout_tests;

#[cfg(test)]
#[path = "history/hook_tests.rs"]
mod history_hook_tests;

#[cfg(test)]
#[path = "threat_feeds/hook_tests.rs"]
mod threat_hook_tests;
