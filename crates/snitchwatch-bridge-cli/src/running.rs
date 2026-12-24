//! Handle to a running bridge.

use crate::config::GrpcEndpoint;
use snitchwatch_bridge::auth::Token;
use snitchwatch_bridge::blocklists::worker::BlocklistTasks;
use snitchwatch_bridge::cache::rule_hits_handle::RuleHitsHandle;
use snitchwatch_bridge::corr::Inbound;
use snitchwatch_bridge::curated::manager::CuratedDefaults;
use snitchwatch_bridge::tray_state::TrayState;
use snitchwatch_bridge::ws_messages::ServerMessage;
use std::path::PathBuf;
use tokio::sync::{broadcast, mpsc, oneshot, watch};

/// Handle to a running bridge. Dropping this does **not** shut the bridge
/// down — call [`RunningBridge::shutdown`] explicitly when you're done.
pub struct RunningBridge {
    /// Unix domain socket path the WS server is listening on.
    pub ws_socket_path: PathBuf,
    /// Token file path (mode 0600 in legacy mode, 0640 in system mode).
    pub ws_token_path: PathBuf,
    /// The handshake token itself, so in-process callers (tests, the CLI)
    /// don't have to re-read it from disk.
    pub ws_token: Token,
    /// Actual daemon endpoint (TCP in legacy mode, Unix in system mode).
    pub grpc_endpoint: GrpcEndpoint,
    /// Outbound `ServerMessage` broadcast sender. Tests call `.subscribe()`
    /// here to see what the WebSocket server fans out. The WS server keeps
    /// using its own clone of this same sender.
    pub broadcast_tx: broadcast::Sender<ServerMessage>,
    /// Inbound `ClientMessage` sender (wrapped in an [`Inbound`]: send
    /// `msg.into()`, which tags it `b-local-<n>`). Tests and the `live_rule_change`
    /// example push UI-origin messages here — the same channel the WebSocket
    /// server feeds — so they flow through the identical `upstream::apply`
    /// pump (verdict resolution, rule effects), like a WS client frame.
    pub inbound_tx: mpsc::Sender<Inbound>,
    /// Test observation point for the bridge's tray state; external shells
    /// receive it as a `ServerMessage` via `relays.rs`.
    #[doc(hidden)]
    pub tray_rx: watch::Receiver<TrayState>,
    /// See [`RunningBridge::daemon_stream_ready`].
    pub(crate) daemon_stream_ready: watch::Receiver<u64>,
    /// Authenticated GUI sessions. The WS server registers each client after
    /// its handshake; tests register one directly to exercise GUI-gated paths
    /// such as prompts and pausing. Test-only so no caller can hold a lease
    /// that leaves the bridge permanently "attended".
    #[cfg(test)]
    pub(crate) client_presence: snitchwatch_bridge::client_presence::ClientPresence,
    /// The version the daemon's pings reported, as the rule checks read it.
    #[cfg(test)]
    pub(crate) daemon_version: snitchwatch_bridge::daemon_config::SharedDaemonVersion,
    pub(crate) servers: Servers,
    pub(crate) ws_shutdown_tx: Option<oneshot::Sender<()>>,
    pub(crate) grpc_shutdown_tx: Option<oneshot::Sender<()>>,
    /// The daemon-down watchdog task (`daemon_watchdog::run`). It has no
    /// external state to flush on stop — unlike the WS/gRPC servers, an
    /// abort is sufficient rather than a graceful oneshot handshake.
    pub(crate) watchdog_handle: tokio::task::JoinHandle<()>,
    /// The filter-pause expiry task (`filter_pause::expire_pause_on_deadline`).
    /// Like the watchdog, it never ends on its own.
    pub(crate) pause_expiry_handle: tokio::task::JoinHandle<()>,
    /// The last-loss pause clear (`clear_pause_on_last_session_loss`). It
    /// holds the cache and broadcast sender, so stop it with the bridge.
    pub(crate) pause_clear_handle: tokio::task::JoinHandle<()>,
    /// The blocklist worker, its refresh loop and event pump (issue #45).
    pub(crate) blocklist_tasks: BlocklistTasks,
    pub(crate) analysis_exports: crate::analysis_export::AnalysisExports,
    /// The profile enforcer and auto-switch tasks (issue #46).
    pub(crate) profile_tasks: Vec<tokio::task::JoinHandle<()>>,
    pub(crate) process_details_tasks: [tokio::task::JoinHandle<()>; 2],
    /// Per-rule hit counts, saved once more at shutdown, and the ticker that
    /// broadcasts and saves them in between.
    pub(crate) rule_hits: RuleHitsHandle,
    pub(crate) rule_hits_ticker: tokio::task::JoinHandle<()>,
    /// The recommended rules' reconcile loop (prompt-slot D), and their
    /// choices, saved once more at shutdown.
    pub(crate) curated_handle: tokio::task::JoinHandle<()>,
    pub(crate) curated: CuratedDefaults,
    /// Connection history's control gate. It owns the writer lock, so it
    /// must live exactly as long as the bridge: the capture slots handed to
    /// the gRPC service and the watchdog do not carry the lock.
    #[allow(dead_code)]
    pub(crate) history_gate: Option<snitchwatch_bridge::history::control::ControlGate>,
    /// The threat feed refresh loop (opt-in; idle until the owner enables it).
    pub(crate) threat_feed_task: Option<tokio::task::JoinHandle<()>>,
}

/// The two server tasks. Neither ends before [`RunningBridge::shutdown`]
/// unless it failed.
pub(crate) struct Servers {
    pub(crate) gui: tokio::task::JoinHandle<()>,
    pub(crate) daemon: tokio::task::JoinHandle<()>,
}

impl RunningBridge {
    /// Wait until a server ended on its own (an error or a panic) and name
    /// it. The process must not stay up without one: it would look healthy
    /// while no GUI, or no daemon, can connect.
    pub async fn server_ended(&mut self) -> &'static str {
        // A handle may be awaited only once; this can be asked again.
        if self.servers.gui.is_finished() {
            return "GUI";
        }
        if self.servers.daemon.is_finished() {
            return "daemon";
        }
        tokio::select! {
            _ = &mut self.servers.gui => "GUI",
            _ = &mut self.servers.daemon => "daemon",
        }
    }

    /// Generation bumped each time a daemon `Notifications` stream says HELLO
    /// and becomes the one rule commands are correlated with. Wait with a
    /// level check, `wait_for(|g| *g >= 1)`: `changed()` hangs when the HELLO
    /// was handled before the receiver was taken.
    pub fn daemon_stream_ready(&self) -> watch::Receiver<u64> {
        self.daemon_stream_ready.clone()
    }

    /// Where the recommended rules look up the services' accounts (#120
    /// item 38): none until set, so every account is unknown and nothing
    /// pinned to one is installed. Only [`run_system`] sets the host's
    /// account database (#157); tests set a fake.
    #[doc(hidden)]
    pub fn set_curated_uid_lookup(&self, lookup: snitchwatch_bridge::accounts::UidLookup) {
        self.curated.set_uid_lookup(lookup);
    }

    /// [`Self::set_curated_uid_lookup`] with each uid found looked back up
    /// with `names`: a uid whose own name isn't the account's is
    /// unconfirmed (security review M1).
    pub(crate) fn set_curated_account_lookups(
        &self,
        lookup: snitchwatch_bridge::accounts::UidLookup,
        names: snitchwatch_bridge::accounts::AccountLookup,
    ) {
        self.curated.set_account_lookups(lookup, names);
    }

    /// Signal every background task to stop. Safe to call more than once.
    pub fn shutdown(mut self) {
        self.analysis_exports.stop();
        self.watchdog_handle.abort();
        self.pause_expiry_handle.abort();
        self.pause_clear_handle.abort();
        self.blocklist_tasks.abort();
        self.curated_handle.abort();
        if let Some(task) = &self.threat_feed_task {
            task.abort();
        }
        self.curated.save_now();
        for task in self.profile_tasks.iter().chain(&self.process_details_tasks) {
            task.abort();
        }
        // Aborting the ticker doesn't cancel a save it already handed to
        // `spawn_blocking`: `save_at_stop` waits for one running, and makes
        // one that runs later a no-op.
        self.rule_hits_ticker.abort();
        self.rule_hits.save_at_stop();
        if let Some(tx) = self.ws_shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(tx) = self.grpc_shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}
