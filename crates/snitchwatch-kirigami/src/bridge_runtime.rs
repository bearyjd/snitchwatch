//! Client runtime for the separately managed Snitchwatch bridge service.
//!
//! The Kirigami process never starts a bridge: it reads the service-owned
//! token, connects to its Unix-domain WebSocket, and forwards the typed stream
//! into the same channels the QML models already consume. This deliberately
//! leaves gRPC binding, socket creation/unlinking, and token-file writes to
//! `snitchwatch-bridge-cli` and the service manager.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use snitchwatch_bridge::ws_messages::{ClientMessage, ServerMessage};
use tokio::net::UnixStream;
use tokio::runtime::{Handle, Runtime};
use tokio::sync::{broadcast, mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

const RECONNECT_DELAY: Duration = Duration::from_secs(1);
const AUTHENTICATION_ACK_TIMEOUT: Duration = Duration::from_secs(5);
const SYSTEM_SOCKET_PATH: &str = "/run/snitchwatch/bridge.sock";
const SYSTEM_TOKEN_PATH: &str = "/run/snitchwatch-auth/token";

/// Cheaply-clonable typed channels for model feeds and UI actions.
#[derive(Clone)]
pub struct BridgeHandles {
    broadcast_tx: broadcast::Sender<ReceivedServerMessage>,
    inbound_tx: mpsc::Sender<QueuedClientMessage>,
    runtime: Handle,
    connection: Arc<Mutex<ConnectionState>>,
    held_back: HeldBackNotices,
}

/// Senders for the shell state the runtime forwards next to the model feed:
/// tray state, desktop notices, filter-pause state and the prompt slot.
struct ShellFeeds {
    tray_tx: watch::Sender<ReceivedTrayState>,
    notice_tx: broadcast::Sender<ReceivedNotice>,
    pause_tx: watch::Sender<ReceivedPauseState>,
    slot_tx: watch::Sender<ReceivedPromptSlot>,
}

struct QueuedClientMessage {
    connection_id: u64,
    message: ClientMessage,
}

#[derive(Default)]
struct ConnectionState {
    connected: bool,
    connection_id: u64,
    /// Whether this connection's bridge advertised
    /// `bridge_capabilities::APP_BOUND_RULES` in its acknowledgement. Set
    /// with `connection_id`, cleared on disconnect.
    app_bound_rules: bool,
    /// The same for `bridge_capabilities::PROMPT_SLOT`.
    prompt_slot: bool,
    /// The same for `bridge_capabilities::PAUSE_ANSWERS_WAITING`.
    pause_answers_waiting: bool,
    /// The same for `bridge_capabilities::DECIDE_LATER`.
    decide_later: bool,
    curated_broad_opt_in: bool,
    analysis_export: bool,
    history: bool,
    profile_audit: bool,
    process_details: bool,
    /// `bridge_capabilities::HISTORY_CONTROL_V1`: preview, clear, delete.
    history_control: bool,
    history_scoped_delete: bool,
    /// `bridge_capabilities::HISTORY_FILTER_V1`: `historyQuery` may carry a
    /// `filter` and a `range`, and pages carry a scan frontier.
    history_filter: bool,
    /// `bridge_capabilities::THREAT_FEEDS_V1`.
    threat_feeds: bool,
    /// `bridge_capabilities::THREAT_FEEDS_CONSENT_V2`: the enable request may
    /// (and should) carry the digest of the list it rendered.
    threat_feeds_consent_v2: bool,
    /// `bridge_capabilities::DAEMON_POLICY_V1` and its latest `DaemonPolicy`.
    daemon_policy: daemon_policy::SessionPolicy,
    /// This session's waiting prompts, for desktop notifications.
    pending_rows: pending_rows::PendingRows,
    support: support::State,
    /// Where feeds ask for their shared snapshot (`snapshot_requests`).
    snapshot_wanted: Option<watch::Sender<()>>,
}

/// Why a UI request was not handed to the currently connected service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendClientMessageError {
    Disconnected,
    StaleSession,
    Full,
    Stopped,
}

impl std::fmt::Display for SendClientMessageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Disconnected => "bridge disconnected",
            Self::StaleSession => "action belongs to an older bridge session",
            Self::Full => "bridge request queue full",
            Self::Stopped => "bridge client stopped",
        })
    }
}

impl BridgeHandles {
    /// The live session only when its bridge explicitly supports private summaries.
    pub fn analysis_export_session(&self) -> Option<u64> {
        let state = self.connection.lock().unwrap_or_else(|p| p.into_inner());
        (state.connected && state.analysis_export).then_some(state.connection_id)
    }

    pub fn process_details_session(&self) -> Option<u64> {
        let state = self.connection.lock().unwrap_or_else(|p| p.into_inner());
        (state.connected && state.process_details).then_some(state.connection_id)
    }

    pub fn history_session(&self) -> Option<u64> {
        let state = self.connection.lock().unwrap_or_else(|p| p.into_inner());
        (state.connected && state.history).then_some(state.connection_id)
    }

    /// The live session only when its bridge advertised history controls.
    pub fn history_control_session(&self) -> Option<u64> {
        let state = self.connection.lock().unwrap_or_else(|p| p.into_inner());
        (state.connected && state.history_control).then_some(state.connection_id)
    }

    /// Scoped removal needs its explicit capability on the live History session.
    pub(crate) fn history_scoped_delete_session(&self) -> Option<u64> {
        let state = self.connection.lock().unwrap_or_else(|p| p.into_inner());
        (state.connected && state.history && state.history_scoped_delete)
            .then_some(state.connection_id)
    }

    /// The live history session only when its bridge advertised
    /// `historyFilterV1`: only then may a query carry a filter or range.
    pub fn history_filter_session(&self) -> Option<u64> {
        let state = self.connection.lock().unwrap_or_else(|p| p.into_inner());
        (state.connected && state.history && state.history_filter).then_some(state.connection_id)
    }

    /// The live session only when its bridge advertised `threatFeedsV1`.
    pub fn threat_feeds_session(&self) -> Option<u64> {
        let state = self.connection.lock().unwrap_or_else(|p| p.into_inner());
        (state.connected && state.threat_feeds).then_some(state.connection_id)
    }

    /// Whether the live session's bridge binds the threat feed consent to the
    /// feed list (`threatFeedsConsentV2`). Without it no digest may be sent:
    /// an older bridge rejects the field.
    pub fn threat_feeds_consent_v2(&self) -> bool {
        let state = self.connection.lock().unwrap_or_else(|p| p.into_inner());
        state.connected && state.threat_feeds && state.threat_feeds_consent_v2
    }

    pub(crate) fn profile_audit_session(&self) -> Option<u64> {
        let state = self.connection.lock().unwrap_or_else(|p| p.into_inner());
        (state.connected && state.profile_audit).then_some(state.connection_id)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ReceivedServerMessage> {
        self.broadcast_tx.subscribe()
    }

    /// How many feeds and watchers hold the message stream, for tests.
    #[cfg(any(test, feature = "test-seams"))]
    pub fn subscriber_count(&self) -> usize {
        self.broadcast_tx.receiver_count()
    }

    /// True only while `connection_id` still identifies the live service
    /// session. This is intentionally checked on the Qt thread, immediately
    /// before a queued model mutation.
    pub fn is_current_session(&self, connection_id: u64) -> bool {
        is_current_connection(&self.connection, connection_id)
    }

    pub fn advertises_curated_broad_opt_in(&self, connection_id: u64) -> bool {
        let state = self.connection.lock().unwrap_or_else(|p| p.into_inner());
        state.connected && state.connection_id == connection_id && state.curated_broad_opt_in
    }

    /// True only while `connection_id` is the live session and its bridge
    /// advertised app-bound rules. The inline Deny is remembered only then
    /// (`crate::inline_deny`).
    pub fn advertises_app_bound_rules(&self, connection_id: u64) -> bool {
        advertises_app_bound_rules(&self.connection, connection_id)
    }

    /// True only while `connection_id` is the live session and its bridge
    /// takes "Decide later" (prompt-slot plan Part C).
    pub fn advertises_decide_later(&self, connection_id: u64) -> bool {
        let state = self
            .connection
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.connected && state.connection_id == connection_id && state.decide_later
    }

    /// Whether the live session's bridge sends `PromptSlot` messages. Without
    /// it the GUI keeps its own estimate from pending rows.
    pub fn advertises_prompt_slot(&self) -> bool {
        let state = self
            .connection
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.connected && state.prompt_slot
    }

    /// Whether the live session's bridge answers the prompts already waiting
    /// when filtering is paused (issue #78). Without it the tray must not
    /// promise that.
    pub fn advertises_pause_answers_waiting(&self) -> bool {
        let state = self
            .connection
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.connected && state.pause_answers_waiting
    }

    /// The live session's connection id, or `None` while disconnected.
    pub fn live_session(&self) -> Option<u64> {
        let state = self.connection.lock().unwrap_or_else(|p| p.into_inner());
        state.connected.then_some(state.connection_id)
    }

    /// Return the current session only if it understands the requested check.
    pub(crate) fn executable_evidence_session(&self, identity: bool) -> Option<u64> {
        use snitchwatch_bridge::bridge_capabilities::{
            RULE_EXECUTABLE_EVIDENCE_V1, RULE_EXECUTABLE_IDENTITY_V1,
        };
        let capability = if identity { RULE_EXECUTABLE_IDENTITY_V1 } else { RULE_EXECUTABLE_EVIDENCE_V1 };
        let state = self.connection.lock().unwrap_or_else(|p| p.into_inner());
        (state.connected
            && state.support.capabilities.iter().any(|cap| cap == capability))
        .then_some(state.connection_id)
    }

    /// Whether the link is up, and the latest session id (live or last).
    pub fn link_generation(&self) -> (bool, u64) {
        let state = self.connection.lock().unwrap_or_else(|p| p.into_inner());
        (state.connected, state.connection_id)
    }

    pub fn runtime(&self) -> &Handle {
        &self.runtime
    }

    /// Whether the authenticated WebSocket is live right now. GUI mutations
    /// must use this as a gate instead of being retained for a later service
    /// instance after a disconnect.
    pub fn is_connected(&self) -> bool {
        self.connection
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .connected
    }

    /// Queue a message only for the WebSocket session that is currently live.
    /// A disconnect invalidates its connection id before reconnecting, so an
    /// action accepted just before loss can never be replayed to a replacement
    /// bridge service.
    pub fn try_send(&self, message: ClientMessage) -> Result<(), SendClientMessageError> {
        self.try_send_with_session(None, message)
    }

    /// Preserve the originating row's session through the final queue admission.
    /// Checking and enqueueing under the same lock closes the reconnect race.
    pub fn try_send_for_session(
        &self,
        connection_id: u64,
        message: ClientMessage,
    ) -> Result<(), SendClientMessageError> {
        self.try_send_with_session(Some(connection_id), message)
    }

    fn try_send_with_session(
        &self,
        expected_session: Option<u64>,
        message: ClientMessage,
    ) -> Result<(), SendClientMessageError> {
        let connection = self
            .connection
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !connection.connected {
            return Err(SendClientMessageError::Disconnected);
        }
        if expected_session.is_some_and(|id| id != connection.connection_id) {
            return Err(SendClientMessageError::StaleSession);
        }
        // Support replies have a private, session-bound delivery slot.
        if matches!(message, ClientMessage::SupportBundle { .. }) {
            return Err(SendClientMessageError::StaleSession);
        }
        if matches!(
            message,
            ClientMessage::RequestCacheSummaryExport { .. }
                | ClientMessage::CancelCacheSummaryExport { .. }
        ) && (expected_session.is_none() || !connection.analysis_export)
        {
            return Err(SendClientMessageError::StaleSession);
        }
        if matches!(
            message,
            ClientMessage::ProfileAudit { .. }
                | ClientMessage::ProfileAuditClear { .. }
                | ClientMessage::ProfileAuditNetworks { .. }
        ) && (expected_session.is_none() || !connection.profile_audit)
        {
            return Err(SendClientMessageError::StaleSession);
        }
        // Reviewed DNS intent must retain its originating session through queue
        // admission. Generic JSON forwarding must never assign it a new session.
        if is_broad_intent(&message)
            && (expected_session.is_none() || !connection.curated_broad_opt_in)
        {
            return Err(SendClientMessageError::StaleSession);
        }
        if matches!(
            message,
            ClientMessage::ProcessDetails { .. }
                | ClientMessage::ProcessDetailsSettings { .. }
                | ClientMessage::ProcessDetailsEnable { .. }
                | ClientMessage::ProcessDetailsDisable { .. }
        ) && (expected_session.is_none() || !connection.process_details)
        {
            return Err(SendClientMessageError::StaleSession);
        }
        self.inbound_tx
            .try_send(QueuedClientMessage {
                connection_id: connection.connection_id,
                message,
            })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => SendClientMessageError::Full,
                mpsc::error::TrySendError::Closed(_) => SendClientMessageError::Stopped,
            })
    }
}

fn is_broad_intent(message: &ClientMessage) -> bool {
    matches!(
        message,
        ClientMessage::PrepareCuratedBroadOptIn { .. }
            | ClientMessage::EnableCuratedBroadDefault { .. }
            | ClientMessage::KeepCuratedBroadDefault { .. }
            | ClientMessage::CancelCuratedBroadOptIn { .. }
    )
}

struct ClientRuntime {
    handles: BridgeHandles,
    status: Arc<Mutex<LinkStatus>>,
    tray_tx: watch::Sender<ReceivedTrayState>,
    notice_tx: broadcast::Sender<ReceivedNotice>,
    pause_tx: watch::Sender<ReceivedPauseState>,
    slot_tx: watch::Sender<ReceivedPromptSlot>,
    // Runtime must outlive its reconnect task. The task is intentionally
    // detached: GUI shutdown drops the process and hence this runtime.
    _runtime: Runtime,
}

enum Outcome {
    Running(Box<ClientRuntime>),
    Failed(String),
}

static STARTED: OnceLock<Outcome> = OnceLock::new();

fn socket_path() -> PathBuf {
    resolve_socket_path(
        std::env::var_os("SNITCHWATCH_WS_SOCKET"),
        std::env::var_os("SNITCHWATCH_SYSTEM_BRIDGE").as_deref() == Some(std::ffi::OsStr::new("1")),
        &snitchwatch_bridge::auth::runtime_dir(),
    )
}

fn resolve_socket_path(
    override_path: Option<std::ffi::OsString>,
    system_mode: bool,
    legacy_dir: &std::path::Path,
) -> PathBuf {
    match override_path {
        Some(path) => PathBuf::from(path),
        None if system_mode => PathBuf::from(SYSTEM_SOCKET_PATH),
        None => legacy_dir.join("bridge.sock"),
    }
}

fn token_path(socket_path: &std::path::Path) -> PathBuf {
    resolve_token_path(socket_path, std::env::var_os("SNITCHWATCH_WS_TOKEN_PATH"))
}

fn resolve_token_path(
    socket_path: &std::path::Path,
    override_path: Option<std::ffi::OsString>,
) -> PathBuf {
    if let Some(path) = override_path {
        return PathBuf::from(path);
    }
    if socket_path == std::path::Path::new(SYSTEM_SOCKET_PATH) {
        return PathBuf::from(SYSTEM_TOKEN_PATH);
    }
    socket_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("token")
}

fn set_status(status: &Arc<Mutex<LinkStatus>>, state: LinkState, detail: impl Into<String>) {
    crate::support_bundle::note_link(state);
    *status
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = LinkStatus {
        state,
        detail: detail.into(),
    };
    link_wake::bump();
}

fn start_inner() -> anyhow::Result<ClientRuntime> {
    crate::support_bundle::note_link(LinkState::Connecting);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let (broadcast_tx, _) = broadcast::channel(1_024);
    let (inbound_tx, inbound_rx) = mpsc::channel(256);
    let (tray_tx, _) = watch::channel(ReceivedTrayState {
        connection_id: 0,
        state: BridgeTrayState::Idle,
    });
    let (notice_tx, _) = broadcast::channel(64);
    let (pause_tx, _) = watch::channel(ReceivedPauseState {
        connection_id: 0,
        state: BridgePauseState::NOT_PAUSED,
    });
    let (slot_tx, _) = watch::channel(ReceivedPromptSlot::default());
    let status = Arc::new(Mutex::new(LinkStatus::connecting()));
    let connection = Arc::new(Mutex::new(ConnectionState::default()));
    let handles = BridgeHandles {
        broadcast_tx: broadcast_tx.clone(),
        inbound_tx,
        runtime: runtime.handle().clone(),
        connection: connection.clone(),
        held_back: HeldBackNotices::default(),
    };
    runtime.handle().spawn(client_loop(
        socket_path(),
        broadcast_tx,
        inbound_rx,
        status.clone(),
        ShellFeeds {
            tray_tx: tray_tx.clone(),
            notice_tx: notice_tx.clone(),
            pause_tx: pause_tx.clone(),
            slot_tx: slot_tx.clone(),
        },
        connection,
    ));
    Ok(ClientRuntime {
        handles,
        status,
        tray_tx,
        notice_tx,
        pause_tx,
        slot_tx,
        _runtime: runtime,
    })
}

/// Connect once, authenticate, then relay both directions until the service
/// disconnects. The runtime requests a snapshot immediately after every
/// successful authentication, including reconnects; model feeds also ask for
/// one (shared, `snapshot_requests`) after subscribing so their initial
/// snapshot cannot be lost before QML is ready.
/// Token reads are read-only;
/// a missing/replaced token is a normal reconnect condition during restarts.
async fn client_loop(
    socket_path: PathBuf,
    broadcast_tx: broadcast::Sender<ReceivedServerMessage>,
    mut inbound_rx: mpsc::Receiver<QueuedClientMessage>,
    status: Arc<Mutex<LinkStatus>>,
    shell: ShellFeeds,
    connection: Arc<Mutex<ConnectionState>>,
) {
    loop {
        match connect_and_relay(
            &socket_path,
            &broadcast_tx,
            &mut inbound_rx,
            &status,
            &shell,
            &connection,
        )
        .await
        {
            Ok(()) => {
                disconnect_and_discard(&connection, &mut inbound_rx);
                set_status(&status, LinkState::Stopped, "Bridge client stopped");
                return;
            }
            Err(error) => {
                disconnect_and_discard(&connection, &mut inbound_rx);
                set_status(
                    &status,
                    LinkState::Retrying,
                    format!("Bridge unavailable: {error}"),
                );
                tracing::warn!(error = %error, socket = %socket_path.display(), "bridge service connection lost; retrying");
                tokio::time::sleep(RECONNECT_DELAY).await;
            }
        }
    }
}

async fn connect_and_relay(
    socket_path: &std::path::Path,
    broadcast_tx: &broadcast::Sender<ReceivedServerMessage>,
    inbound_rx: &mut mpsc::Receiver<QueuedClientMessage>,
    status: &Arc<Mutex<LinkStatus>>,
    shell: &ShellFeeds,
    connection: &Arc<Mutex<ConnectionState>>,
) -> anyhow::Result<()> {
    let token_path = token_path(socket_path);
    let token = snitchwatch_bridge::auth::read_token_file(&token_path)
        .map_err(|error| anyhow::anyhow!("cannot read {}: {error}", token_path.display()))?;
    connection.lock().unwrap_or_else(|p| p.into_inner()).support.token = Some(token.clone());
    let stream = UnixStream::connect(socket_path).await?;
    let (mut ws, _) = tokio_tungstenite::client_async("ws://localhost/stream", stream).await?;
    ws.send(Message::Text(token.as_str().to_owned())).await?;

    // Writing the token only proves that the local socket accepted a frame.
    // Do not expose a connected UI or send operational requests until the
    // service explicitly confirms it accepted this service-generation token.
    // A service restart can otherwise make a stale token look connected until
    // the next read happens to fail.
    let capabilities = await_authentication_ack(&mut ws).await?;

    // The service owns all state. Request it for every freshly authenticated
    // connection so a restart cannot leave models showing the previous
    // service instance's rows until another natural event arrives.
    ws.send(Message::Text(serde_json::to_string(
        &ClientMessage::RequestSnapshot,
    )?))
    .await?;
    let advertised = |name: &str| capabilities.iter().any(|c| c == name);
    let connection_id = mark_connected_with(
        connection,
        advertised(snitchwatch_bridge::bridge_capabilities::APP_BOUND_RULES),
        advertised(snitchwatch_bridge::bridge_capabilities::PROMPT_SLOT),
        advertised(snitchwatch_bridge::bridge_capabilities::PAUSE_ANSWERS_WAITING),
    );
    if advertised(snitchwatch_bridge::bridge_capabilities::DECIDE_LATER) {
        mark_decide_later(connection, connection_id);
    }
    {
        let mut state = connection.lock().unwrap_or_else(|p| p.into_inner());
        state.support.capabilities = capabilities.iter().take(128).filter(|cap| cap.len() <= 64).cloned().collect();
        state.curated_broad_opt_in = advertised(crate::curated_broad_consent::CAPABILITY);
        state.analysis_export =
            advertised(snitchwatch_bridge::bridge_capabilities::AI_CACHE_SUMMARY_EXPORT_V1);
        state.history = advertised(snitchwatch_bridge::bridge_capabilities::HISTORY_V1);
        state.profile_audit = advertised(snitchwatch_bridge::bridge_capabilities::PROFILE_AUDIT_V1);
        state.history_control =
            advertised(snitchwatch_bridge::bridge_capabilities::HISTORY_CONTROL_V1);
        state.history_scoped_delete =
            advertised(snitchwatch_bridge::bridge_capabilities::HISTORY_SCOPED_DELETE_V1);
        state.process_details = advertised(snitchwatch_bridge::bridge_capabilities::PROCESS_DETAILS_V1);
        state.history_filter =
            advertised(snitchwatch_bridge::bridge_capabilities::HISTORY_FILTER_V1);
        state.threat_feeds = advertised(snitchwatch_bridge::bridge_capabilities::THREAT_FEEDS_V1);
        state.threat_feeds_consent_v2 =
            advertised(snitchwatch_bridge::bridge_capabilities::THREAT_FEEDS_CONSENT_V2);
    }
    let policy_v1 = advertised(snitchwatch_bridge::bridge_capabilities::DAEMON_POLICY_V1);
    daemon_policy::mark_advertised(connection, connection_id, policy_v1);
    let _ = broadcast_tx.send(ReceivedServerMessage {
        connection_id,
        message: ServerMessage::Authenticated {
            capabilities: capabilities.clone(),
        },
    });
    clear_unreported_leftovers(&capabilities, connection_id, broadcast_tx);
    set_status(status, LinkState::Connected, "Connected to bridge service");
    tracing::info!(socket = %socket_path.display(), "connected to bridge service");

    let mut request_log = request_log::RequestLog::default();
    loop {
        tokio::select! {
            outbound = inbound_rx.recv() => match outbound {
                Some(queued) if is_current_connection(connection, queued.connection_id) => {
                    ws.send(Message::Text(serde_json::to_string(&queued.message)?)).await?;
                    request_log.sent(&queued.message);
                }
                Some(_) => {
                    tracing::debug!("dropping client message from a stale bridge connection");
                }
                None => return Ok(()),
            },
            incoming = ws.next() => match incoming {
                Some(Ok(Message::Text(text))) => match serde_json::from_str::<ServerMessage>(&text) {
                    Ok(message) => {
                        let message = match message {
                            ServerMessage::SupportBundle { request_id, outcome } => {
                                support::deliver(connection, connection_id, &request_id, outcome);
                                continue;
                            }
                            other => other,
                        };
                        request_log.received(&message);
                        pending_rows::observe(connection, connection_id, &message);
                        daemon_policy::observe(connection, connection_id, &message);
                        forward_shell_message(
                            &message,
                            connection_id,
                            &shell.tray_tx,
                            &shell.notice_tx,
                            &shell.pause_tx,
                        );
                        forward_prompt_slot(&message, connection_id, &shell.slot_tx);
                        let envelope = ReceivedServerMessage { connection_id, message };
                        if let Some(envelope) = crate::history_controller::route_history_reply(envelope)
                            .and_then(crate::threat_feeds_controller::route_threat_feeds_reply)
                            .and_then(crate::process_details_controller::route_process_details_reply)
                        {
                            let _ = broadcast_tx.send(envelope);
                        }
                    }
                    // A newer bridge may send actions this client doesn't
                    // know. Skip them: dropping the connection would reconnect
                    // forever, cancelling pending prompts each time.
                    Err(_) => {
                        tracing::warn!("skipping an unrecognized bridge message");
                    }
                },
                Some(Ok(Message::Close(_))) | None => anyhow::bail!("bridge closed the WebSocket"),
                Some(Ok(Message::Ping(payload))) => ws.send(Message::Pong(payload)).await?,
                Some(Ok(_)) => {},
                Some(Err(error)) => return Err(error.into()),
            },
        }
    }
}

/// Returns the capabilities the bridge advertised (empty for bridges that
/// predate them).
async fn await_authentication_ack(
    ws: &mut tokio_tungstenite::WebSocketStream<UnixStream>,
) -> anyhow::Result<Vec<String>> {
    loop {
        let incoming = tokio::time::timeout(AUTHENTICATION_ACK_TIMEOUT, ws.next())
            .await
            .map_err(|_| {
                anyhow::anyhow!("timed out waiting for bridge authentication acknowledgement")
            })?;
        match incoming {
            Some(Ok(Message::Text(text))) => match serde_json::from_str::<ServerMessage>(&text)
                .map_err(|_| anyhow::anyhow!("invalid bridge authentication acknowledgement"))?
            {
                ServerMessage::Authenticated { capabilities } => return Ok(capabilities),
                _ => {
                    anyhow::bail!("unexpected message before bridge authentication acknowledgement")
                }
            },
            Some(Ok(Message::Close(_))) | None => {
                anyhow::bail!("bridge closed before authentication acknowledgement")
            }
            Some(Ok(Message::Ping(payload))) => ws.send(Message::Pong(payload)).await?,
            Some(Ok(_)) => {}
            Some(Err(error)) => return Err(error.into()),
        }
    }
}

/// A session without the prompt-slot or pause-answers capability, for tests.
#[cfg(test)]
fn mark_connected(connection: &Mutex<ConnectionState>, app_bound_rules: bool) -> u64 {
    mark_connected_with(connection, app_bound_rules, false, false)
}

/// Starts a session with the capabilities its acknowledgement advertised,
/// under the lock that bumps the id.
fn mark_connected_with(
    connection: &Mutex<ConnectionState>,
    app_bound_rules: bool,
    prompt_slot: bool,
    pause_answers_waiting: bool,
) -> u64 {
    let mut state = connection
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.connection_id = state.connection_id.wrapping_add(1);
    state.connected = true;
    state.app_bound_rules = app_bound_rules;
    state.prompt_slot = prompt_slot;
    state.pause_answers_waiting = pause_answers_waiting;
    state.decide_later = false;
    state.curated_broad_opt_in = false;
    state.analysis_export = false;
    state.history = false;
    state.profile_audit = false;
    state.history_control = false;
    state.history_scoped_delete = false;
    state.history_filter = false;
    state.process_details = false;
    state.threat_feeds = false;
    state.threat_feeds_consent_v2 = false;
    state.daemon_policy = Default::default();
    state.pending_rows.clear();
    state.support.pending = None;
    state.support.capabilities.clear();
    link_wake::bump();
    state.connection_id
}

/// Record that session `connection_id` takes "Decide later". A session that
/// has been replaced meanwhile is left alone.
fn mark_decide_later(connection: &Mutex<ConnectionState>, connection_id: u64) {
    let mut state = connection
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if state.connection_id == connection_id {
        state.decide_later = true;
    }
}

/// Whether `connection_id` is the live session and its bridge advertised
/// app-bound rules (inline-Deny plan). Read under the same lock that bumps the
/// id, so a reconnect to an older bridge never inherits the flag.
fn advertises_app_bound_rules(connection: &Mutex<ConnectionState>, connection_id: u64) -> bool {
    let state = connection
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.connected && state.connection_id == connection_id && state.app_bound_rules
}

fn is_current_connection(connection: &Mutex<ConnectionState>, connection_id: u64) -> bool {
    let state = connection
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.connected && state.connection_id == connection_id
}

/// Close the UI submission gate before discarding work. Holding the same lock
/// used by `BridgeHandles::try_send` makes checking the connection and
/// enqueueing one atomic operation: messages after this point are rejected,
/// and messages accepted before it are drained rather than replayed.
fn disconnect_and_discard(
    connection: &Mutex<ConnectionState>,
    inbound_rx: &mut mpsc::Receiver<QueuedClientMessage>,
) {
    {
        let mut state = connection
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.connected = false;
        state.app_bound_rules = false;
        state.prompt_slot = false;
        state.pause_answers_waiting = false;
        state.decide_later = false;
        state.curated_broad_opt_in = false;
        state.analysis_export = false;
        state.history = false;
        state.profile_audit = false;
        state.history_control = false;
        state.history_scoped_delete = false;
        state.history_filter = false;
        state.process_details = false;
        state.threat_feeds = false;
        state.threat_feeds_consent_v2 = false;
        state.threat_feeds_consent_v2 = false;
        state.daemon_policy = Default::default();
        state.pending_rows.clear();
        state.support.pending = None;
        state.support.capabilities.clear();
        link_wake::bump();
    }
    while inbound_rx.try_recv().is_ok() {}
}

/// Keeps the session's latest `PromptSlot` (prompt-slot plan, part A).
fn forward_prompt_slot(
    message: &ServerMessage,
    connection_id: u64,
    slot_tx: &watch::Sender<ReceivedPromptSlot>,
) {
    if let ServerMessage::PromptSlot {
        holder,
        holders,
        defaulted_at_least,
    } = message
    {
        let _ = slot_tx.send_replace(ReceivedPromptSlot {
            connection_id,
            holder: holder.clone(),
            holders: *holders,
            defaulted_at_least: *defaulted_at_least,
        });
    }
}

fn forward_shell_message(
    message: &ServerMessage,
    connection_id: u64,
    tray_tx: &watch::Sender<ReceivedTrayState>,
    notice_tx: &broadcast::Sender<ReceivedNotice>,
    pause_tx: &watch::Sender<ReceivedPauseState>,
) {
    match message {
        ServerMessage::FilterPauseState {
            paused,
            expires_at_unix_ms,
        } => {
            let _ = pause_tx.send_replace(ReceivedPauseState {
                connection_id,
                state: BridgePauseState {
                    paused: *paused,
                    expires_at_unix_ms: *expires_at_unix_ms,
                },
            });
        }
        ServerMessage::TrayState { state } => {
            let _ = tray_tx.send_replace(ReceivedTrayState {
                connection_id,
                state: state.clone(),
            });
        }
        ServerMessage::Notice { notice } => {
            let _ = notice_tx.send(ReceivedNotice {
                connection_id,
                notice: notice.clone(),
            });
        }
        _ => {}
    }
}

/// Start the client runtime once. This is non-fatal even when the service is
/// down: the reconnect task continues and the UI can display its live status.
/// The boolean reports runtime startup, not whether the asynchronous connection
/// has completed. Use [`link_status`] for the connection state.
pub fn ensure_started() -> (bool, String) {
    let outcome = STARTED.get_or_init(|| match start_inner() {
        Ok(runtime) => Outcome::Running(Box::new(runtime)),
        Err(error) => {
            crate::support_bundle::note_link(LinkState::Failed);
            Outcome::Failed(format!("{error:#}"))
        }
    });
    startup_status_of(outcome)
}

pub fn handles() -> Option<BridgeHandles> {
    match STARTED.get()? {
        Outcome::Running(runtime) => Some(runtime.handles.clone()),
        Outcome::Failed(_) => None,
    }
}

/// The link's state and message, or `None` before the runtime was started.
pub fn link_status() -> Option<LinkStatus> {
    STARTED.get().map(link_of)
}

pub fn tray_rx() -> Option<watch::Receiver<ReceivedTrayState>> {
    match STARTED.get()? {
        Outcome::Running(runtime) => Some(runtime.tray_tx.subscribe()),
        Outcome::Failed(_) => None,
    }
}

pub fn pause_rx() -> Option<watch::Receiver<ReceivedPauseState>> {
    match STARTED.get()? {
        Outcome::Running(runtime) => Some(runtime.pause_tx.subscribe()),
        Outcome::Failed(_) => None,
    }
}

pub fn prompt_slot_rx() -> Option<watch::Receiver<ReceivedPromptSlot>> {
    match STARTED.get()? {
        Outcome::Running(runtime) => Some(runtime.slot_tx.subscribe()),
        Outcome::Failed(_) => None,
    }
}

pub fn notice_rx() -> Option<broadcast::Receiver<ReceivedNotice>> {
    match STARTED.get()? {
        Outcome::Running(runtime) => Some(runtime.notice_tx.subscribe()),
        Outcome::Failed(_) => None,
    }
}

fn link_of(outcome: &Outcome) -> LinkStatus {
    match outcome {
        Outcome::Running(runtime) => runtime
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone(),
        Outcome::Failed(message) => LinkStatus {
            state: LinkState::Failed,
            detail: format!("Bridge unavailable: {message}"),
        },
    }
}

fn startup_status_of(outcome: &Outcome) -> (bool, String) {
    let link = link_of(outcome);
    (matches!(outcome, Outcome::Running(_)), link.detail)
}

pub use snitchwatch_bridge::filter_pause::PauseState as BridgePauseState;
pub use snitchwatch_bridge::notice::Notice as BridgeNotice;
pub use snitchwatch_bridge::tray_state::TrayState as BridgeTrayState;

#[path = "bridge_runtime/request_log.rs"]
mod request_log;
#[path = "bridge_runtime/snapshot_requests.rs"]
mod snapshot_requests;
#[path = "bridge_runtime/support.rs"]
mod support;

#[path = "bridge_runtime/daemon_policy.rs"]
mod daemon_policy;
#[cfg(test)]
#[path = "bridge_runtime/daemon_policy_tests.rs"]
mod daemon_policy_tests;
#[path = "bridge_runtime/pending_rows.rs"]
mod pending_rows;
pub use pending_rows::PendingRow;

#[cfg(test)]
#[path = "bridge_runtime/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "bridge_runtime/snapshot_requests_tests.rs"]
mod snapshot_requests_tests;

#[cfg(test)]
#[path = "bridge_runtime/verdict_gate_tests.rs"]
mod verdict_gate_tests;

#[cfg(test)]
#[path = "bridge_runtime/prompt_slot_tests.rs"]
mod prompt_slot_tests;

#[cfg(test)]
#[path = "bridge_runtime/test_link.rs"]
pub(crate) mod test_link;

#[cfg(test)]
#[path = "bridge_runtime/decide_later_tests.rs"]
mod decide_later_tests;

#[cfg(test)]
#[path = "bridge_runtime/pause_answers_tests.rs"]
mod pause_answers_tests;

#[cfg(test)]
#[path = "bridge_runtime/notification_action_tests.rs"]
mod notification_action_tests;

#[cfg(test)]
#[path = "bridge_runtime/silent_answer_tests.rs"]
mod silent_answer_tests;

#[path = "bridge_runtime/leftover_capability.rs"]
mod leftover_capability;
use leftover_capability::clear_unreported_leftovers;

#[cfg(test)]
#[path = "bridge_runtime/leftover_capability_tests.rs"]
mod leftover_capability_tests;

#[path = "bridge_runtime/received.rs"]
mod received;
pub use received::{
    ReceivedNotice, ReceivedPauseState, ReceivedPromptSlot, ReceivedServerMessage,
    ReceivedTrayState,
};

#[path = "bridge_runtime/held_back.rs"]
mod held_back;
pub use held_back::HeldBackNotices;
#[path = "bridge_runtime/link.rs"]
mod link;
pub use link::{LinkState, LinkStatus};
#[path = "bridge_runtime/link_wake.rs"]
pub mod link_wake;

#[cfg(test)]
#[path = "bridge_runtime/curated_consent_tests.rs"]
mod curated_consent_tests;

#[cfg(test)]
#[path = "bridge_runtime/analysis_export_tests.rs"]
mod analysis_export_tests;
