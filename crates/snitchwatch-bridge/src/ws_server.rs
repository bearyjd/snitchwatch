//! WebSocket server for the GUI shell.
//!
//! Binds to a Unix domain socket under `$XDG_RUNTIME_DIR/snitchwatch/`
//! (mode 0700 dir, 0600 socket file) and serves the `/stream` endpoint. The
//! GUI shell reads the token file written alongside the socket (see
//! `crate::auth`) and presents it as the first WS text frame after upgrade,
//! before sending any `ClientMessage`.
//!
//! A Unix domain socket (rather than TCP loopback) is required so a
//! Flatpak-sandboxed GUI can reach the bridge at all: Flatpak's default
//! sandbox gets its own private network namespace, so `127.0.0.1:PORT`
//! never crosses the sandbox boundary regardless of auth, whereas a Unix
//! socket under `$XDG_RUNTIME_DIR` does via the well-precedented
//! `--filesystem=xdg-run/<name>` permission.
//!
//! Only `/stream` is served, and it requires the handshake token. There are
//! no unauthenticated routes: every other path (`/`, `/assets/*`, anything
//! unknown) is a bodiless 404, and a non-upgrade `GET /stream` or a wrong
//! method on `/stream` is rejected by axum (4xx / 405) without a token.

use crate::auth::Token;
use crate::blocklists::BlocklistsManager;
use crate::corr::{Corr, Inbound};
use crate::profiles::ProfilesManager;
use crate::ws_messages::{ClientMessage, DaemonPolicy, ServerMessage};
use anyhow::Context;
use axum::{
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    extract::State,
    response::IntoResponse,
    routing::get,
    Extension, Router,
};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UnixListener;
use tokio::sync::{broadcast, mpsc, watch};
use tracing::{debug, error, info, warn};

mod admission;
mod history_control;
mod threat_feeds;

pub use admission::{accept_error_passes, ACCEPT_RETRY};
use admission::{WaitingSlot, WaitingSlots, HANDSHAKE_TIMEOUT};

/// Channels the bridge core uses to talk to the WS server.
#[derive(Clone)]
pub struct WsHandles {
    /// Server pushes broadcast to all connected clients.
    pub broadcast: broadcast::Sender<ServerMessage>,
    /// Authenticated external sessions only, never broadcast subscribers.
    pub presence: crate::client_presence::ClientPresence,
    /// Inbound client messages get forwarded here for the bridge to act on,
    /// each with the [`Corr`] this server gave it (O04-1). In-process senders
    /// use [`Inbound::local`].
    pub inbound: mpsc::Sender<Inbound>,
    /// Shared blocklists manager — provides subscription state to WS handlers.
    pub blocklists: Arc<BlocklistsManager>,
    /// Shared profiles manager — provides profile state to WS handlers.
    pub profiles: Arc<ProfilesManager>,
    /// The connected daemon's version (the gRPC service's handle): each
    /// connection sends its `DaemonPolicy` and re-sends it on a change.
    pub daemon_version: crate::daemon_config::SharedDaemonVersion,
}

/// State handed to axum's router: the WS channels plus the handshake token
/// every `/stream` connection must present before it's trusted.
#[derive(Clone)]
struct AppState {
    handles: WsHandles,
    token: Token,
    history_control: Option<history_control::Service>,
    threat_feeds: Option<Arc<crate::threat_feeds::service::ThreatFeeds>>,
    handshake_timeout: Duration,
}

/// The connecting peer's uid from `SO_PEERCRED`, captured at accept so the
/// bridge can log which session paused filtering (issue #47). `None` if the
/// kernel could not report it.
#[derive(Clone, Copy, Debug)]
struct PeerUid(Option<u32>);

pub struct WsServer {
    socket_path: PathBuf,
    token: Token,
    handles: WsHandles,
    history_gate: Option<crate::history::control::ControlGate>,
    history_rules: Option<crate::cache::rules::SharedRulesCache>,
    threat_feeds: Option<Arc<crate::threat_feeds::service::ThreatFeeds>>,
    /// [`HANDSHAKE_TIMEOUT`], except in tests.
    handshake_timeout: Duration,
}

impl WsServer {
    pub fn new(socket_path: PathBuf, token: Token, handles: WsHandles) -> Self {
        Self {
            socket_path,
            token,
            handles,
            history_gate: None,
            history_rules: None,
            threat_feeds: None,
            handshake_timeout: HANDSHAKE_TIMEOUT,
        }
    }

    /// Adds the threat feed service (capability `threatFeedsV1`). Without
    /// it the capability is not advertised.
    pub fn with_threat_feeds(
        mut self,
        service: Option<Arc<crate::threat_feeds::service::ThreatFeeds>>,
    ) -> Self {
        self.threat_feeds = service;
        self
    }

    /// Adds history control to this authenticated GUI endpoint.
    pub fn with_history_control(
        mut self,
        gate: Option<crate::history::control::ControlGate>,
    ) -> Self {
        self.history_gate = gate;
        self
    }

    /// Supplies the daemon rule cache for a comparison with recorded history.
    pub fn with_history_rules(mut self, rules: crate::cache::rules::SharedRulesCache) -> Self {
        self.history_rules = Some(rules);
        self
    }

    /// Construct a `WsServer` with an explicit `BlocklistsManager`.
    pub fn new_with_blocklists(
        socket_path: PathBuf,
        token: Token,
        handles: WsHandles,
        blocklists: Arc<BlocklistsManager>,
    ) -> Self {
        Self::new(
            socket_path,
            token,
            WsHandles {
                blocklists,
                ..handles
            },
        )
    }

    /// Return a reference to the shared `BlocklistsManager`.
    pub fn blocklists(&self) -> &Arc<BlocklistsManager> {
        &self.handles.blocklists
    }

    /// Bind the Unix domain socket listener.
    ///
    /// Creates the parent directory (mode 0700) if it doesn't exist yet,
    /// removes a stale socket file left behind by a previous run (otherwise
    /// `bind` fails with `AddrInUse`), and tightens the socket file itself
    /// to mode 0600 once bound.
    pub async fn bind(&self) -> std::io::Result<UnixListener> {
        if let Some(parent) = self.socket_path.parent() {
            fs::create_dir_all(parent)?;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
        if self.socket_path.exists() {
            fs::remove_file(&self.socket_path)?;
        }
        let listener = UnixListener::bind(&self.socket_path)?;
        fs::set_permissions(&self.socket_path, fs::Permissions::from_mode(0o600))?;
        Ok(listener)
    }

    /// The HTTP surface: only the token-gated `/stream` WebSocket. Unknown
    /// paths are a plain 404; a non-upgrade `GET /stream` or other method on
    /// it is rejected by axum (4xx / 405).
    fn router(state: AppState) -> Router {
        Router::new()
            .route("/stream", get(ws_handler))
            .with_state(state)
    }

    /// Serve the router over `listener`.
    ///
    /// `axum::serve` in axum 0.7 only accepts a `tokio::net::TcpListener`,
    /// so serving over a `UnixListener` means driving hyper directly —
    /// this mirrors axum's own `unix-domain-socket` example: accept a
    /// connection, wrap it for hyper via `TokioIo`, and hand it to
    /// `hyper_util`'s auto (h1/h2) connection builder with upgrade support
    /// (required for the WebSocket `Upgrade` handshake on `/stream`).
    pub async fn serve(self, listener: UnixListener) -> std::io::Result<()> {
        info!(socket = ?self.socket_path, "WS+HTTP server starting");
        let (history_control, pending) = self
            .history_gate
            .map(|gate| history_control::Service::channel(gate, self.history_rules))
            .unzip();
        let state = AppState {
            handles: self.handles,
            token: self.token,
            history_control,
            threat_feeds: self.threat_feeds,
            handshake_timeout: self.handshake_timeout,
        };
        let app = Self::router(state);

        tokio::select! {
            result = Self::accept(listener, app, self.handshake_timeout) => result,
            () = history_control::work(pending) => Err(std::io::Error::other("history control worker stopped")),
        }
    }

    async fn accept(
        listener: UnixListener,
        app: Router,
        handshake_timeout: Duration,
    ) -> std::io::Result<()> {
        let slots = WaitingSlots::new();
        loop {
            let free = slots.free().await?;
            let (stream, _peer_addr) = match listener.accept().await {
                Ok(accepted) => accepted,
                Err(e) if accept_error_passes(&e) => {
                    warn!(error = %e, "could not accept a GUI connection; retrying");
                    tokio::time::sleep(ACCEPT_RETRY).await;
                    continue;
                }
                Err(e) => return Err(e),
            };
            let peer_uid = PeerUid(stream.peer_cred().ok().map(|cred| cred.uid()));
            let Some(slot) = slots.take(free, peer_uid.0) else {
                debug!("connection closed: its user has too many waiting");
                continue;
            };
            let tower_service = app.clone();
            tokio::spawn(async move {
                let io = hyper_util::rt::TokioIo::new(stream);
                let hyper_service = hyper::service::service_fn(
                    move |mut request: hyper::Request<hyper::body::Incoming>| {
                        request.extensions_mut().insert(peer_uid);
                        request.extensions_mut().insert(slot.clone());
                        tower::Service::call(&mut tower_service.clone(), request)
                    },
                );
                let builder = hyper_util::server::conn::auto::Builder::new(
                    hyper_util::rt::TokioExecutor::new(),
                );
                // Ends when the socket is handed to the upgraded session, so
                // this limit never reaches a running one.
                let http = builder.serve_connection_with_upgrades(io, hyper_service);
                match tokio::time::timeout(handshake_timeout, http).await {
                    Ok(Ok(())) => {}
                    Ok(Err(err)) => debug!(error = %err, "connection error"),
                    Err(_) => debug!("connection closed: no WebSocket upgrade in time"),
                }
            });
        }
    }
}

/// Largest WebSocket message (and frame) a client may send. Client messages
/// are small (a blocklist URL is at most 2 KiB); axum's default is 64 MiB.
pub const MAX_CLIENT_MESSAGE_BYTES: usize = 1024 * 1024;

async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    peer: Option<Extension<PeerUid>>,
    Extension(slot): Extension<WaitingSlot>,
) -> impl IntoResponse {
    let peer_uid = peer.and_then(|Extension(PeerUid(uid))| uid);
    // The connection's number, taken once where it is accepted: it names this
    // session in every line its messages cause.
    let conn = crate::corr::next_conn();
    ws.max_message_size(MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| handle_socket(socket, state, peer_uid, conn, slot))
}

/// Wait for the handshake token as the first WS frame. Returns `true` if the
/// client presented the correct token and the connection should proceed,
/// `false` if it should be rejected (in which case the caller closes it and
/// does no further processing).
async fn await_handshake<S>(receiver: &mut S, token: &Token) -> bool
where
    S: futures_util::Stream<Item = Result<Message, axum::Error>> + Unpin,
{
    use futures_util::StreamExt;
    match receiver.next().await {
        Some(Ok(Message::Text(presented))) if token.matches(&presented) => true,
        Some(Ok(_)) => {
            warn!("WS client rejected: invalid or missing handshake token");
            false
        }
        Some(Err(e)) => {
            warn!(error = %e, "WS handshake read failed");
            false
        }
        None => {
            debug!("WS client disconnected before completing handshake");
            false
        }
    }
}

async fn handle_socket(
    socket: WebSocket,
    state: AppState,
    peer_uid: Option<u32>,
    conn: u64,
    slot: WaitingSlot,
) {
    use futures_util::{SinkExt, StreamExt};
    let AppState {
        handles,
        token,
        history_control,
        threat_feeds,
        handshake_timeout,
    } = state;
    let (mut sender, mut receiver) = socket.split();

    let handshake = await_handshake(&mut receiver, &token);
    let accepted = tokio::time::timeout(handshake_timeout, handshake)
        .await
        .unwrap_or_else(|_| {
            debug!("WS client rejected: no handshake token in time");
            false
        });
    if !accepted {
        // Bounded too: a peer that reads nothing must not keep its slot.
        let close = sender.send(Message::Close(None));
        let _ = tokio::time::timeout(handshake_timeout, close).await;
        return;
    }
    slot.release();

    // A successful write of the token does not prove to a client that the
    // server accepted it: the peer could close immediately after reading it.
    // Send an explicit, per-connection acknowledgement before subscribing to
    // broadcast traffic, making it the first server frame after a successful
    // handshake. The daemon's policy follows it (`DAEMON_POLICY_V1`):
    // subscribed first, so a version change after this read is re-sent.
    let history_client = history_control.and_then(history_control::Service::connect);
    let capabilities =
        crate::bridge_capabilities::for_services(history_client.is_some(), threat_feeds.is_some());
    let authenticated = ServerMessage::Authenticated { capabilities };
    if !send_frame(
        &mut sender,
        &authenticated,
        "authentication acknowledgement",
    )
    .await
    {
        return;
    }
    let mut version_rx = handles.daemon_version.subscribe();
    let policy = DaemonPolicy::for_daemon(*version_rx.borrow_and_update());
    if !send_frame(
        &mut sender,
        &ServerMessage::DaemonPolicy(policy),
        "daemon policy",
    )
    .await
    {
        return;
    }

    pump_authenticated(
        sender,
        receiver,
        handles,
        version_rx,
        peer_uid,
        history_client,
        threat_feeds,
        conn,
    )
    .await;
}

/// Send `message` as one text frame; `false` when the connection should end.
/// `what` names the frame in the log.
async fn send_frame<S>(sender: &mut S, message: &ServerMessage, what: &str) -> bool
where
    S: futures_util::Sink<Message> + Unpin,
{
    use futures_util::SinkExt;
    let text = match serde_json::to_string(message) {
        Ok(text) => text,
        Err(error) => {
            error!(error = %error, what, "failed to serialize a server frame");
            let _ = sender.send(Message::Close(None)).await;
            return false;
        }
    };
    if sender.send(Message::Text(text)).await.is_err() {
        debug!(what, "WS client disconnected before a server frame");
        return false;
    }
    true
}

/// Queue this connection a fresh `DaemonPolicy` on every change of the
/// daemon's version. Never completes: a version that can no longer change
/// (or a closed queue) must not end the connection.
async fn resend_daemon_policy(
    mut version_rx: watch::Receiver<Option<crate::daemon_config::DaemonVersion>>,
    reply_tx: mpsc::Sender<ServerMessage>,
) {
    while version_rx.changed().await.is_ok() {
        let policy = DaemonPolicy::for_daemon(*version_rx.borrow_and_update());
        if reply_tx
            .send(ServerMessage::DaemonPolicy(policy))
            .await
            .is_err()
        {
            break;
        }
    }
    std::future::pending::<()>().await;
}

/// Kept as sibling futures: failure of either direction releases the lease
/// and drops the other future, even when its peer never sends another frame.
#[allow(clippy::too_many_arguments)]
async fn pump_authenticated<S, R>(
    sender: S,
    mut receiver: R,
    handles: WsHandles,
    version_rx: watch::Receiver<Option<crate::daemon_config::DaemonVersion>>,
    peer_uid: Option<u32>,
    mut history_client: Option<history_control::Connection>,
    threat_feeds: Option<Arc<crate::threat_feeds::service::ThreatFeeds>>,
    conn: u64,
) where
    S: futures_util::Sink<Message> + Unpin,
    R: futures_util::Stream<Item = Result<Message, axum::Error>> + Unpin,
{
    use futures_util::StreamExt;
    let broadcast_rx = handles.broadcast.subscribe();
    // Answers meant for this connection only (rule import/export, P2.7).
    let (reply_tx, reply_rx) = mpsc::channel::<ServerMessage>(REPLY_QUEUE);
    let policy = resend_daemon_policy(version_rx, reply_tx.clone());
    let reply_to = crate::ws_messages::ReplyTo::new(reply_tx);
    let exports = crate::analysis_export::ExportSession::new();
    let export_outbound_guard = exports.drop_guard();
    let export_inbound_guard = exports.drop_guard();
    let intent = crate::curated::intent::IntentContext::websocket();
    let outbound_guard = intent.drop_guard();
    let inbound_guard = intent.drop_guard();
    let _session = handles.presence.authenticated_session();
    // Stable while `_session` is held: the generation only advances when the
    // last authenticated session ends.
    let generation = handles.presence.current_generation();
    let history_generation = history_client
        .as_ref()
        .map(history_control::Connection::generation);
    let pages = history_client
        .as_mut()
        .and_then(history_control::Connection::take_pages);
    let outbound = async {
        let _guard = outbound_guard;
        let _export_guard = export_outbound_guard;
        forward_outbound(
            sender,
            broadcast_rx,
            reply_rx,
            exports.clone(),
            pages,
            history_generation,
        )
        .await;
    };
    let inbound = async {
        let _guard = inbound_guard;
        let _export_guard = export_inbound_guard;
        // Counts this connection's decoded messages.
        let mut sequence = 0u64;
        while let Some(Ok(msg)) = receiver.next().await {
            match msg {
                // `ws_handler` sets the same bound on the transport; this
                // holds for any stream (rule import, P2.7).
                Message::Text(text) if text.len() > MAX_CLIENT_MESSAGE_BYTES => {
                    if let Ok(mut admission) = intent.admit() {
                        admission.invalidate();
                    }
                    warn!(
                        bytes = text.len(),
                        "dropping an oversized client message unparsed"
                    )
                }
                Message::Text(text) => match crate::ws_messages::decode_client_message(&text) {
                    Ok(parsed) => {
                        sequence += 1;
                        let corr = inbound_corr(&parsed, conn, sequence);
                        if threat_feeds::is_request(&parsed) {
                            debug!(corr = %corr, conn, action = parsed.action(), "routing WebSocket request");
                            if !threat_feeds::answer(threat_feeds.as_ref(), &parsed, &reply_to)
                                .await
                            {
                                break;
                            }
                            continue;
                        }
                        if let Some(request) = history_control::Request::from_client(&parsed) {
                            debug!(corr = %corr, conn, action = parsed.action(), "routing WebSocket request");
                            if !request.submit(history_client.as_ref(), &reply_to, corr) {
                                break;
                            }
                            continue;
                        }
                        let parsed = stamp_sender(parsed, generation, peer_uid);
                        let parsed = stamp_reply(parsed, &reply_to);
                        let parsed = stamp_intent(parsed, &intent);
                        let parsed = stamp_export_session(parsed, &exports);
                        if handles
                            .inbound
                            .send(Inbound {
                                corr,
                                message: parsed,
                            })
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(error) => {
                        if let Ok(mut admission) = intent.admit() {
                            admission.invalidate();
                        }
                        // Never log submitted fields or decoder errors: a
                        // malformed ticket may otherwise appear in diagnostics.
                        warn!("client message rejected by protocol validation");
                        if error.process_details {
                            if let Some(request_id) = error.request_id {
                                let _ = reply_to.try_send(ServerMessage::ProcessDetails {
                                    request_id,
                                    outcome:
                                        crate::ws_messages::ProcessDetailsOutcome::InvalidRequest,
                                });
                            }
                        } else if error.profile_audit {
                            if let Some(request_id) = error.request_id {
                                let _ = reply_to.try_send(ServerMessage::ProfileAudit {
                                    request_id,
                                    outcome:
                                        crate::ws_messages::ProfileAuditOutcome::InvalidRequest,
                                });
                            }
                        } else if error.threat_feeds {
                            if let Some(request_id) = error.request_id {
                                let _ = reply_to.try_send(ServerMessage::ThreatFeedsResult {
                                    request_id,
                                    outcome: crate::ws_messages::ThreatFeedsOutcome::InvalidRequest,
                                });
                            }
                        } else if error.history_api {
                            if let Some(request_id) = error.request_id {
                                let _ = reply_to.try_send(ServerMessage::HistoryResult {
                                    request_id,
                                    outcome: crate::ws_messages::HistoryOutcome::InvalidRequest,
                                });
                            }
                        } else if error.history_control {
                            if let Some(request_id) = error.request_id {
                                let _ = reply_to.try_send(ServerMessage::HistoryControlResult {
                                    request_id,
                                    outcome:
                                        crate::ws_messages::HistoryControlOutcome::InvalidRequest,
                                });
                            }
                        } else if let Some(reason) = error.export {
                            let _ = reply_to.try_send(ServerMessage::CacheSummaryExportRefused {
                                request_id: error.request_id.unwrap_or_default(),
                                reason,
                            });
                        } else if let Some(request_id) = error.request_id {
                            let _ = reply_to.try_send(ServerMessage::CuratedDefaultsRequestResult {
                                request_id: Some(request_id),
                                results: vec![crate::ws_messages::CuratedRequestResult {
                                    id: crate::curated::DNS_RESOLVED_ID.to_owned(),
                                    outcome: crate::ws_messages::CuratedRequestOutcome::InvalidIntent,
                                    reason: "Invalid curated opt-in request".to_owned(),
                                    choice_accepted: Some(false),
                                    persisted: Some(false),
                                }],
                            });
                        }
                    }
                },
                Message::Close(_) => break,
                _ => {}
            }
        }
    };
    tokio::select! {
        _ = outbound => {},
        _ = inbound => {},
        _ = policy => {},
    }
    debug!("WS client connection ended");
}

/// Send this connection everything broadcast, and the answers meant for it
/// alone, until either ends or the client goes away.
async fn forward_outbound<S>(
    mut sender: S,
    mut broadcast_rx: broadcast::Receiver<ServerMessage>,
    mut reply_rx: mpsc::Receiver<ServerMessage>,
    exports: crate::analysis_export::ExportSession,
    mut pages: Option<mpsc::Receiver<history_control::PendingPage>>,
    history_generation: Option<std::sync::Arc<crate::history::lifecycle::Generation>>,
) where
    S: futures_util::Sink<Message> + Unpin,
{
    use crate::ws_messages::{HistoryControlToken, HistoryOutcome};
    use futures_util::SinkExt;

    const HISTORY_SEND_SLICE: std::time::Duration = std::time::Duration::from_millis(250);

    let forward = async {
        let mut observed = history_generation
            .as_ref()
            .map_or(0, |generation| generation.current());
        loop {
            let msg = tokio::select! {
                current = async {
                    let Some(generation) = &history_generation else {
                        return std::future::pending().await;
                    };
                    generation.changed_from(observed).await;
                    generation.current()
                } => {
                    observed = current;
                    ServerMessage::HistoryInvalidated { generation: HistoryControlToken(current) }
                }
                received = broadcast_rx.recv() => match received {
                    Ok(ServerMessage::CuratedBroadOptInPrepared { .. }
                        | ServerMessage::CuratedDefaultsRequestResult { .. }
                        | ServerMessage::SupportBundle { .. }
                        | ServerMessage::ProcessDetails { .. }
                        | ServerMessage::CacheSummaryExport { .. }
                        | ServerMessage::CacheSummaryExportRefused { .. }
                        | ServerMessage::HistoryInvalidated { .. }
                        | ServerMessage::HistoryResult { .. }
                        | ServerMessage::HistoryControlResult { .. }
                        | ServerMessage::ThreatFeedsResult { .. }) => {
                        warn!("private response rejected from broadcast channel");
                        continue;
                    }
                    Ok(msg) => msg,
                    Err(_) => break,
                },
                Some(mut msg) = reply_rx.recv() => {
                    if matches!(msg, ServerMessage::CacheSummaryExport { .. }) {
                        warn!("artifact rejected from generic reply channel");
                        continue;
                    }
                    if let ServerMessage::HistoryResult { outcome, .. } = &mut msg {
                        if let HistoryOutcome::Status { status } | HistoryOutcome::Updated { status } = outcome {
                            if history_generation.as_ref().is_some_and(|generation| generation.current() != status.generation.0) {
                                *outcome = HistoryOutcome::Superseded;
                            }
                        }
                    }
                    msg
                },
                pending = history_control::receive_page(&mut pages) => {
                    let Some(pending) = pending else { break; };
                    let stale = pending.generation.current() != pending.expected;
                    let cancelled = pending.cancel.is_cancelled() || pending.slot.overdue();
                    if stale || cancelled {
                        ServerMessage::HistoryResult {
                            request_id: pending.request_id,
                            outcome: if stale { HistoryOutcome::Superseded } else { HistoryOutcome::Cancelled },
                        }
                    } else {
                        let Some(wire) = pending.slot.take() else { continue; };
                        let deadline = pending.expires.min(tokio::time::Instant::now() + HISTORY_SEND_SLICE);
                        let sent = tokio::select! {
                            biased;
                            _ = pending.cancel.cancelled() => false,
                            _ = pending.generation.changed_from(pending.expected) => false,
                            result = tokio::time::timeout_at(deadline,
                                sender.send(Message::Text(wire.to_string()))) => matches!(result, Ok(Ok(()))),
                        };
                        if !sent { break; }
                        continue;
                    }
                }
                pending = exports.next_reply() => {
                    let Some(pending) = pending else { break; };
                    if !pending.is_current() { continue; }
                    // The full already-capped JSON envelope is exactly one text
                    // frame. Both expiry and cancellation cover actual sink.send.
                    let sent = tokio::select! {
                        biased;
                        _ = pending.invalidated() => false,
                        result = tokio::time::timeout_at(pending.expires_at,
                            sender.send(Message::Text(pending.wire.to_string()))) => matches!(result, Ok(Ok(()))),
                    };
                    drop(pending);
                    // An interrupted sink may have partially accepted a frame;
                    // ending this connection avoids reusing uncertain sink state.
                    if !sent { break; }
                    continue;
                }
            };
            let json = match serde_json::to_string(&msg) {
                Ok(json) => json,
                Err(_) => {
                    error!("failed to serialize ServerMessage");
                    continue;
                }
            };
            let sent = match (&history_generation, &msg) {
                (
                    Some(generation),
                    ServerMessage::HistoryResult {
                        outcome:
                            HistoryOutcome::Status { status } | HistoryOutcome::Updated { status },
                        ..
                    },
                ) => {
                    tokio::select! {
                        biased;
                        _ = generation.changed_from(status.generation.0) => false,
                        result = tokio::time::timeout(HISTORY_SEND_SLICE, sender.send(Message::Text(json))) => matches!(result, Ok(Ok(()))),
                    }
                }
                (
                    _,
                    ServerMessage::HistoryInvalidated { .. }
                    | ServerMessage::HistoryResult { .. }
                    | ServerMessage::HistoryControlResult { .. },
                ) => matches!(
                    tokio::time::timeout(HISTORY_SEND_SLICE, sender.send(Message::Text(json)))
                        .await,
                    Ok(Ok(()))
                ),
                _ => sender.send(Message::Text(json)).await.is_ok(),
            };
            if !sent {
                break;
            }
        }
    };
    tokio::select! {
        _ = forward => {},
        _ = exports.expire_queued_replies() => {},
    }
}

/// Answers queued for one connection before its sender waits.
const REPLY_QUEUE: usize = 32;

/// Bind summary requests and cancellation to this authenticated connection.
fn stamp_export_session(
    mut message: ClientMessage,
    exports: &crate::analysis_export::ExportSession,
) -> ClientMessage {
    match &mut message {
        ClientMessage::RequestCacheSummaryExport { session, .. }
        | ClientMessage::CancelCacheSummaryExport { session, .. } => {
            *session = Some(exports.clone())
        }
        _ => {}
    }
    message
}

/// Stamp the sending connection's private channel; never accept one from JSON.
fn stamp_reply(
    mut message: ClientMessage,
    reply_to: &crate::ws_messages::ReplyTo,
) -> ClientMessage {
    match &mut message {
        ClientMessage::RequestCacheSummaryExport { reply, .. }
        | ClientMessage::CancelCacheSummaryExport { reply, .. }
        | ClientMessage::AddRule { reply, .. }
        | ClientMessage::UpdateRule { reply, .. }
        | ClientMessage::DeleteRule { reply, .. }
        | ClientMessage::ExportRules { reply, .. }
        | ClientMessage::CheckRuleExecutables { reply, .. }
        | ClientMessage::PreviewRulesImport { reply, .. }
        | ClientMessage::ApplyRulesImport { reply, .. }
        | ClientMessage::AddProfileRule { reply, .. }
        | ClientMessage::CreateProfile { reply, .. }
        | ClientMessage::UpdateProfile { reply, .. }
        | ClientMessage::RequestBlocklistEntries { reply, .. }
        | ClientMessage::SupportBundle { reply, .. }
        | ClientMessage::ProcessDetails { reply, .. }
        | ClientMessage::ProcessDetailsSettings { reply, .. }
        | ClientMessage::ProcessDetailsEnable { reply, .. }
        | ClientMessage::ProcessDetailsDisable { reply, .. }
        | ClientMessage::ProfileAudit { reply, .. }
        | ClientMessage::ProfileAuditClear { reply, .. }
        | ClientMessage::ProfileAuditNetworks { reply, .. } => *reply = Some(reply_to.clone()),
        ClientMessage::SetCuratedDefaults { reply, .. }
        | ClientMessage::PrepareCuratedBroadOptIn { reply, .. }
        | ClientMessage::EnableCuratedBroadDefault { reply, .. }
        | ClientMessage::KeepCuratedBroadDefault { reply, .. }
        | ClientMessage::CancelCuratedBroadOptIn { reply, .. } => *reply = Some(reply_to.clone()),
        _ => {}
    }
    message
}

fn stamp_intent(
    mut message: ClientMessage,
    intent: &crate::curated::intent::IntentContext,
) -> ClientMessage {
    match &mut message {
        ClientMessage::PrepareCuratedBroadOptIn { context, .. }
        | ClientMessage::EnableCuratedBroadDefault { context, .. }
        | ClientMessage::KeepCuratedBroadDefault { context, .. }
        | ClientMessage::CancelCuratedBroadOptIn { context, .. } => *context = Some(intent.clone()),
        _ => {}
    }
    message
}

/// Stamp the sender's uid on profile transitions (`SO_PEERCRED`; `None` when
/// unknown), and a pause request with its sender's GUI-session generation, so
/// `client_presence::apply_pause_request` ignores it once every GUI of that
/// generation has left (issue #47), and with its uid, so the outcome log
/// names who asked. Overwrites whatever the message carried; neither field is
/// ever deserialized from the wire anyway.
fn stamp_sender(message: ClientMessage, generation: u64, peer_uid: Option<u32>) -> ClientMessage {
    let mut message = message;
    match &mut message {
        ClientMessage::SupportBundle { sender_uid, .. }
        | ClientMessage::ProcessDetails { sender_uid, .. }
        | ClientMessage::ProcessDetailsEnable { sender_uid, .. }
        | ClientMessage::ProfileAuditClear { sender_uid, .. }
        | ClientMessage::ProfileAuditNetworks { sender_uid, .. } => *sender_uid = peer_uid,
        _ => {}
    }
    match message {
        ClientMessage::SetFilteringPaused {
            paused,
            duration_secs,
            ..
        } => {
            debug!(
                uid = ?peer_uid,
                session_generation = generation,
                paused,
                ?duration_secs,
                "GUI session requested a filtering pause change"
            );
            ClientMessage::SetFilteringPaused {
                paused,
                duration_secs,
                sender_generation: Some(generation),
                sender_uid: peer_uid,
            }
        }
        ClientMessage::DeleteProfile { id, .. } => ClientMessage::DeleteProfile {
            id,
            sender_uid: peer_uid,
        },
        ClientMessage::ActivateProfile { id, .. } => ClientMessage::ActivateProfile {
            id,
            sender_uid: peer_uid,
        },
        ClientMessage::DeactivateProfile { .. } => ClientMessage::DeactivateProfile {
            sender_uid: peer_uid,
        },
        other => other,
    }
}

/// The correlation tag for a message: the client's `requestId` when it is
/// valid, else `b-<conn>-<n>`. An invalid id is never read further, so its
/// text can reach no log line.
fn inbound_corr(message: &ClientMessage, conn: u64, sequence: u64) -> Corr {
    message
        .request_id()
        .and_then(Corr::from_request_id)
        .unwrap_or_else(|| Corr::assigned(conn, sequence))
        .on_conn(conn)
}

/// Boot a minimal WS server for integration tests. Returns the Unix socket
/// path, the handshake token, and a shutdown handle (abort the handle to
/// stop the server).
pub async fn serve_with_blocklists(
    socket_path: PathBuf,
    blocklists: Arc<BlocklistsManager>,
) -> anyhow::Result<(PathBuf, Token, tokio::task::JoinHandle<()>)> {
    let (broadcast_tx, _) = broadcast::channel(16);
    let (inbound_tx, mut inbound_rx) = mpsc::channel::<Inbound>(64);
    // This helper is blocklists-focused (see `blocklists_e2e.rs`); profiles
    // get a private in-memory manager so `WsHandles` stays fully populated
    // without changing this function's public signature.
    let profiles = Arc::new(ProfilesManager::new(Arc::new(
        crate::profiles::store::ProfileStore::open_in_memory()
            .context("failed to open in-memory profile store")?,
    )));
    let handles = WsHandles {
        broadcast: broadcast_tx.clone(),
        presence: Default::default(),
        inbound: inbound_tx,
        blocklists: blocklists.clone(),
        profiles,
        daemon_version: Default::default(),
    };
    let token = Token::generate();
    let server = WsServer::new(socket_path.clone(), token.clone(), handles);
    let listener = server.bind().await?;

    // The same blocklist worker and event pump the production bridge runs.
    let events = crate::blocklists::spawn_event_pump(blocklists.clone(), broadcast_tx.clone());
    let (worker, worker_handle) = crate::blocklists::worker::BlocklistWorker::spawn(blocklists);
    tokio::spawn(async move {
        while let Some(Inbound { corr, message }) = inbound_rx.recv().await {
            let _ = worker.try_route(message, &corr);
        }
        events.abort();
        worker_handle.abort();
    });

    let handle = tokio::spawn(async move {
        let _ = server.serve(listener).await;
    });
    Ok((socket_path, token, handle))
}

#[cfg(test)]
#[path = "ws_server/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "ws_server/corr_tests.rs"]
mod corr_tests;

#[cfg(test)]
#[path = "ws_server/daemon_policy_tests.rs"]
mod daemon_policy_tests;

#[cfg(test)]
#[path = "ws_server/admission_tests.rs"]
mod admission_tests;
