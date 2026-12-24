//! Bridge orchestrator — testable library entry point.
//!
//! This crate's binary (`main.rs`) is a thin wrapper around [`run`]. Tests
//! construct a [`BridgeConfig`] and call `run` directly so they don't have
//! to spawn the CLI as a subprocess.
//!
//! What `run` wires together:
//!
//! 1. Binds the WebSocket server on the Unix domain socket at
//!    `ws_socket_path` and writes a fresh handshake token alongside it.
//! 2. Binds the gRPC `Ui` server on `grpc_listen` — opensnitchd dials in here.
//!    The default is a per-user Unix socket; loopback TCP exists only as
//!    [`GrpcListen::DevTcp`], reached from the CLI only with
//!    `SNITCHWATCH_DEV_TCP=1` (#35).
//! 3. Inbound `AskRule` RPCs insert a pending row into the cache, broadcast
//!    it on the WebSocket, and await a `oneshot<Verdict>` from the WS layer.
//! 4. Inbound WebSocket `ClientMessage`s go through `upstream::apply`, which
//!    mutates the cache (resolving pending rows by firing the oneshot).

pub mod activation;
mod analysis_export;
mod busy;
pub mod cli;
mod config;
pub mod curated_storage;
pub mod logging;
mod profile_actions;
#[cfg(test)]
mod profile_audit_tests;
mod profile_storage;
mod relays;
mod replier;
mod rule_commands;
mod rule_effect;
mod rule_hits_storage;
mod rules_import;
mod running;
mod storage;
#[cfg(test)]
mod support_bundle_tests;
#[cfg(test)]
mod test_daemon;
mod user_socket;

pub use config::{
    reject_dev_tcp_in_system_mode, BridgeConfig, GrpcEndpoint, GrpcListen, DEV_TCP_ENV,
};
pub use running::RunningBridge;

use activation::{OwnerUnixIncoming, RootUnixIncoming};
use profile_storage::is_profile_message;

pub use storage::{
    resolve_storage, BridgeMode, EphemeralReason, RunOptions, Storage, PER_USER_REASON,
};

use anyhow::{Context, Result};
use snitchwatch_bridge::auth::{self, Token};
use snitchwatch_bridge::blocklists::worker::{BlocklistTasks, DEFAULT_REFRESH_TICK};
use snitchwatch_bridge::cache::connections::ConnectionCache;
use snitchwatch_bridge::cache::rules::{prune_expired_rules_every, publish_rules};
use snitchwatch_bridge::corr::Inbound;
use snitchwatch_bridge::curated::manager::CuratedDefaults;
use snitchwatch_bridge::daemon_commands::DaemonTransport;
use snitchwatch_bridge::deferred_answers::ANSWER_TIMEOUT;
use snitchwatch_bridge::filter_pause::{FilterPause, PauseRequest};
use snitchwatch_bridge::grpc_server::UiService;
use snitchwatch_bridge::notice::NoticeBus;
use snitchwatch_bridge::profiles::network_watcher;
use snitchwatch_bridge::translator::downstream;
use snitchwatch_bridge::translator::upstream::{self, UpstreamEffect};
use snitchwatch_bridge::tray_state::TrayStatePublisher;
use snitchwatch_bridge::ws_messages::{ClientMessage, ServerMessage};
use snitchwatch_bridge::ws_server::{WsHandles, WsServer};
#[cfg(test)]
use snitchwatch_bridge::{notice::Notice, tray_state::TrayState};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UnixListener;
use tokio::sync::{broadcast, mpsc, oneshot, Mutex};
use tonic::transport::Server;
use tracing::{error, info, info_span, warn};

/// How long a rule command waits for the daemon's reply before the GUI's
/// optimistic change is rolled back (#48).
const RULE_COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

/// How often expired temporary rules are pruned from the rules cache (#48).
const RULE_EXPIRY_TICK: Duration = Duration::from_secs(30);

/// Start the bridge and return as soon as every background task is running.
///
/// Both the WebSocket server and the gRPC `Ui` server are bound and accepting
/// connections by the time this returns. opensnitchd can dial in immediately.
///
/// For in-process callers (tests): blocklists are never
/// persisted ([`RunOptions::in_process`]).
pub async fn run(config: BridgeConfig) -> Result<RunningBridge> {
    run_with_options(config, RunOptions::in_process()).await
}

/// [`run`] with explicit [`RunOptions`]: `main.rs` passes the resolved state
/// directory; tests may also inject a blocklist fetcher.
pub async fn run_with_options(config: BridgeConfig, options: RunOptions) -> Result<RunningBridge> {
    run_listening(config, options, ANSWER_TIMEOUT).await
}

/// [`run`] with a shorter wait before the bridge answers a prompt nobody
/// answers (`snitchwatch_bridge::deferred_answers`), for tests that watch
/// one time out.
#[doc(hidden)]
pub async fn run_with_answer_timeout(
    config: BridgeConfig,
    answer_timeout: std::time::Duration,
) -> Result<RunningBridge> {
    run_listening(config, RunOptions::in_process(), answer_timeout).await
}

/// The gate (#35): the listener comes from the typed `grpc_listen`, so TCP
/// is only reachable by naming `GrpcListen::DevTcp`.
async fn run_listening(
    config: BridgeConfig,
    options: RunOptions,
    answer_timeout: std::time::Duration,
) -> Result<RunningBridge> {
    match config.grpc_listen.clone() {
        GrpcListen::DevTcp(addr) => run_dev_tcp(config, addr, options, answer_timeout).await,
        GrpcListen::UserUnix(path) => run_user_unix(config, path, options, answer_timeout).await,
    }
}

async fn run_user_unix(
    config: BridgeConfig,
    path: PathBuf,
    options: RunOptions,
    answer_timeout: std::time::Duration,
) -> Result<RunningBridge> {
    let listener = user_socket::bind_user_socket(&path)?;
    let incoming = OwnerUnixIncoming {
        listener,
        owner_uid: unsafe { libc::geteuid() },
    };
    run_with_incoming(
        config,
        GrpcEndpoint::UserUnix(path),
        incoming,
        None,
        None,
        options,
        answer_timeout,
        #[cfg(test)]
        Default::default(),
    )
    .await
}

async fn run_dev_tcp(
    config: BridgeConfig,
    addr: std::net::SocketAddr,
    options: RunOptions,
    answer_timeout: std::time::Duration,
) -> Result<RunningBridge> {
    let grpc_listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("failed to bind gRPC listener on {addr}"))?;
    let endpoint = GrpcEndpoint::Tcp(grpc_listener.local_addr()?);
    // #35: any local process that binds the port first, or while this
    // bridge is down, gets the daemon's UI authority.
    warn!(
        %addr,
        "SNITCHWATCH_DEV_TCP=1: the daemon connection is TCP, which is not deny-safe: a \
         process that binds the port first answers for the daemon. Dev only; the system \
         bridge's Unix socket (SNITCHWATCH_SYSTEM_BRIDGE=1) is the shipped path"
    );
    run_with_incoming(
        config,
        endpoint,
        tokio_stream::wrappers::TcpListenerStream::new(grpc_listener),
        None,
        None,
        options,
        answer_timeout,
        #[cfg(test)]
        Default::default(),
    )
    .await
}

/// Start exclusively on service-manager-owned sockets. Never binds, removes,
/// or changes permissions on either socket or its parent directory.
pub async fn run_system(listeners: activation::ActivatedListeners) -> Result<RunningBridge> {
    activation::validate_paths(&listeners)?;
    let bridge = run_with_incoming(
        BridgeConfig::system(),
        GrpcEndpoint::Unix(PathBuf::from(activation::GRPC_SOCKET_PATH)),
        RootUnixIncoming(listeners.grpc),
        Some(listeners.gui),
        Some(PathBuf::from(activation::TOKEN_PATH)),
        RunOptions {
            storage: resolve_storage(BridgeMode::System),
            blocklist_fetcher: None,
            threat_feed_fetcher: None,
            mode: BridgeMode::System,
        },
        ANSWER_TIMEOUT,
        #[cfg(test)]
        Default::default(),
    )
    .await?;
    // The one bridge that installs recommended rules reads the host's
    // accounts; a pass before this one withholds, never deletes (#157).
    bridge.set_curated_account_lookups(
        snitchwatch_bridge::accounts::system_uid_lookup(),
        snitchwatch_bridge::accounts::system_lookup(),
    );
    Ok(bridge)
}

/// This bridge's history control gate: it finishes what a crashed removal
/// left, takes the writer lock when a history directory exists, and records
/// if history is enabled. `None` without a persistent state directory.
fn history_gate(options: &RunOptions) -> Option<snitchwatch_bridge::history::control::ControlGate> {
    let Storage::Persistent(dir) = &options.storage else {
        return None;
    };
    // Not a `match` naming `BridgeMode::System`: only `run_system` may say
    // that (`blocklist_wiring.rs`); the other variant is the only way here.
    let mode = if matches!(options.mode, BridgeMode::User) {
        snitchwatch_bridge::history::Mode::User
    } else {
        snitchwatch_bridge::history::Mode::System
    };
    Some(snitchwatch_bridge::history::control::ControlGate::start(
        mode,
        Some(dir),
        snitchwatch_bridge::history::control::Limits::default(),
    ))
}

/// The opt-in threat feed service. Only with a state folder, where the
/// owner's choice and the downloaded lists are kept: without one it would
/// forget the choice on every start, so the bridge doesn't offer it (and
/// doesn't advertise `threatFeedsV1`).
fn threat_feeds(
    options: &mut RunOptions,
) -> Option<Arc<snitchwatch_bridge::threat_feeds::service::ThreatFeeds>> {
    use snitchwatch_bridge::threat_feeds::{
        fetch::HttpsFeedFetcher, service::ThreatFeeds, store::Store,
    };
    let Storage::Persistent(dir) = &options.storage else {
        return None;
    };
    let fetcher = options
        .threat_feed_fetcher
        .take()
        .unwrap_or_else(|| Arc::new(HttpsFeedFetcher::new()));
    Some(ThreatFeeds::new(fetcher, Some(Store::new(dir))))
}

#[cfg(test)]
#[derive(Default)]
struct TestGates {
    audit: snitchwatch_bridge::profiles::audit_writer_gates::Gates,
    support: Option<Arc<dyn Fn() + Send + Sync>>,
}

// Only regression tests inject the audit and support gates.
#[cfg_attr(test, allow(clippy::too_many_arguments))]
async fn run_with_incoming<I, IO>(
    config: BridgeConfig,
    grpc_endpoint: GrpcEndpoint,
    incoming: I,
    activated_ws: Option<UnixListener>,
    system_token_path: Option<PathBuf>,
    mut options: RunOptions,
    answer_timeout: std::time::Duration,
    #[cfg(test)] test_gates: TestGates,
) -> Result<RunningBridge>
where
    I: tokio_stream::Stream<Item = std::io::Result<IO>> + Send + 'static,
    IO: tokio::io::AsyncRead
        + tokio::io::AsyncWrite
        + tonic::transport::server::Connected
        + Unpin
        + Send
        + 'static,
    IO::ConnectInfo: Clone + Send + Sync + 'static,
{
    let support_started = std::time::Instant::now();
    let support_mode = options
        .mode
        .support_mode(matches!(grpc_endpoint, GrpcEndpoint::Tcp(_)));
    info!(?grpc_endpoint, ws_socket = %config.ws_socket_path.display(), cache_capacity = config.cache_capacity, "starting snitchwatch-bridge");

    // Channels between the WS server and the orchestrator.
    let (broadcast_tx, _) = broadcast::channel::<ServerMessage>(256);
    let (inbound_tx, mut inbound_rx) = mpsc::channel::<Inbound>(256);

    // Tray-state publisher, constructed up front so the cache can wire its
    // pending-count transitions into it (see `with_tray_publisher` below) —
    // `TrayStatePublisher::set()` is otherwise never called in production,
    // which left the tray icon stuck at `Idle` regardless of real state.
    let tray_pub = Arc::new(TrayStatePublisher::new());

    let process_details = Arc::new(snitchwatch_bridge::process_details::ProcessDetails::load(
        match &options.storage {
            storage::Storage::Persistent(dir) => Some(dir.as_path()),
            storage::Storage::Ephemeral(_) => None,
        },
    ));

    // Shared connection cache (pending-row state + decided-row history).
    // `with_tray_publisher` (not `::new`) so `insert_pending`/`resolve`
    // republish `TrayState::Pending(n)`/`Idle` on every change — see
    // `cache::connections`'s `tray_state_tests` module for the existing
    // coverage this wiring already had, just never used in production.
    let filter_pause = Arc::new(FilterPause::new());
    let cache = Arc::new(Mutex::new(
        ConnectionCache::with_tray_publisher(config.cache_capacity, tray_pub.clone())
            .with_filter_pause(filter_pause.clone())
            .with_process_details(process_details.clone()),
    ));

    // The daemon side comes first: the blocklist sink sends through its rule
    // commands (#45). Nothing here spawns or serves yet.
    let client_presence = snitchwatch_bridge::client_presence::ClientPresence::default();
    let notice_bus = Arc::new(NoticeBus::new());
    let ui_service_inner = UiService::new(
        cache.clone(),
        broadcast_tx.clone(),
        tray_pub.clone(),
        notice_bus.clone(),
        filter_pause.clone(),
    )
    .with_client_presence(client_presence.clone())
    .with_answer_timeout(answer_timeout)
    .with_account_lookup(snitchwatch_bridge::accounts::system_lookup())
    .with_process_details(process_details.clone())
    .with_daemon_transport(match grpc_endpoint {
        GrpcEndpoint::Tcp(_) => DaemonTransport::Tcp,
        GrpcEndpoint::Unix(_) => DaemonTransport::Unix,
        GrpcEndpoint::UserUnix(_) => DaemonTransport::UnixUser,
    });
    // Connection history is off unless the owner enabled it: `start` reads
    // the state (creating nothing) and gives `None` for off, so a bridge with
    // history off starts no writer, makes no directory and allocates no queue.
    // The gate is stored in `RunningBridge`: it holds the writer lock.
    let gate = history_gate(&options);
    let recorder = gate.as_ref().map(|gate| gate.slot());
    let ui_service_inner = match recorder.clone() {
        Some(slot) => ui_service_inner.with_history_slot(slot),
        None => ui_service_inner,
    };
    let threat_feeds = threat_feeds(&mut options);
    let ui_service_inner = match threat_feeds.clone() {
        Some(service) => ui_service_inner.with_threat_feeds(service),
        None => ui_service_inner,
    };
    // Taken before the gRPC server starts, so no rules snapshot is missed.
    let rules_synced = ui_service_inner.rules_synced();
    let profile_rules_synced = ui_service_inner.rules_synced();
    let profile_version_changed = ui_service_inner.daemon_version_changed();
    let curated_synced = rules_synced.clone();
    // The recommended background-service rules (prompt-slot D).
    let curated = CuratedDefaults::new(
        ui_service_inner.daemon_commands(),
        ui_service_inner.rules_handle(),
        broadcast_tx.clone(),
    );
    // This crate's own tests confirm the accounts with a fake (#120 item
    // 38); without one every account is unknown (#157).
    #[cfg(test)]
    curated.set_uid_lookup(Arc::new(|name| match name {
        "systemd-resolve" => Some(990),
        "chrony" => Some(994),
        "avahi" => Some(70),
        _ => None,
    }));
    curated_storage::configure(&curated, &options.storage, options.mode);

    // --- BlocklistsManager: persisted and enforced only when `Persistent` ---
    // The profile store opens in the same state directory but tracks its
    // own storage status (issue #46 Part 1).
    let profiles_storage = options.storage.clone();
    let audit_storage = profiles_storage.clone();
    let profiles_mode = options.mode;
    let rule_hits = ui_service_inner.rule_hits_handle();
    rule_hits_storage::configure(&rule_hits, &options.storage);
    let rule_hits_ticker = rule_hits.spawn_ticker();
    let daemon_rules = storage::DaemonRules {
        commands: ui_service_inner.daemon_commands(),
        rules: ui_service_inner.rules_handle(),
    };
    let blocklists_mgr = storage::build_blocklists_manager(options, daemon_rules)?;

    // --- ProfilesManager: persisted when `Persistent`, enforced only by the
    // system bridge (issue #46 Part 2) ---
    let profiles_mgr = profile_storage::build_profiles_manager(
        profiles_storage,
        profiles_mode,
        storage::DaemonRules {
            commands: ui_service_inner.daemon_commands(),
            rules: ui_service_inner.rules_handle(),
        },
    )?;
    // --- WebSocket server ---------------------------------------------------
    // Generate a fresh handshake token and write it to a file alongside the
    // socket (see `snitchwatch_bridge::auth` for why this is a file, not an
    // env var: a Flatpak-sandboxed GUI client won't share this process's
    // environment, but can read a file under the same
    // `$XDG_RUNTIME_DIR/snitchwatch/` the socket lives under).
    let token = Token::generate();
    let ws_token_path = system_token_path.clone().unwrap_or_else(|| {
        config
            .ws_socket_path
            .parent()
            .map(|p| p.join("token"))
            .unwrap_or_else(|| PathBuf::from("token"))
    });
    if system_token_path.is_some() {
        auth::write_system_token_file(&token, &ws_token_path)
            .context("failed to write system token file")?;
    } else {
        auth::write_token_file(&token, &ws_token_path).context("failed to write token file")?;
    }

    #[cfg(test)]
    let daemon_version = ui_service_inner.daemon_version_handle();
    let ws_handles = WsHandles {
        broadcast: broadcast_tx.clone(),
        presence: client_presence.clone(),
        inbound: inbound_tx.clone(),
        blocklists: blocklists_mgr.clone(),
        profiles: profiles_mgr.clone(),
        // The same handle the gRPC service writes; a `Default` here would
        // compile and leave every GUI on v1.8.0's policy.
        daemon_version: ui_service_inner.daemon_version_handle(),
    };
    let support_capabilities = snitchwatch_bridge::bridge_capabilities::for_services(
        gate.is_some(),
        threat_feeds.is_some(),
    );
    let ws_server = WsServer::new(config.ws_socket_path.clone(), token.clone(), ws_handles)
        .with_history_control(gate.clone())
        .with_history_rules(ui_service_inner.rules_handle())
        .with_threat_feeds(threat_feeds.clone());
    let ws_listener = match activated_ws {
        Some(listener) => listener,
        None => ws_server
            .bind()
            .await
            .context("failed to bind WebSocket unix socket")?,
    };
    // NetworkManager/D-Bus failure leaves manual activation available.
    let network_watcher = network_watcher::connect_watcher().await;
    // Attach the audit writer and record startup before any profile task or
    // GUI can change the restored active profile.
    let audit_clock = snitchwatch_bridge::profiles::audit_writer::system_clock();
    let audit_store = match audit_storage {
        storage::Storage::Persistent(dir) => snitchwatch_bridge::profiles::audit::AuditStore::load(
            dir.join(snitchwatch_bridge::profiles::audit::AUDIT_FILE_NAME),
            audit_clock(),
        ),
        storage::Storage::Ephemeral(_) => {
            snitchwatch_bridge::profiles::audit::AuditStore::in_memory()
        }
    };
    #[cfg(not(test))]
    let (audit_writer, audit_task) =
        snitchwatch_bridge::profiles::audit_writer::spawn(audit_store, audit_clock);
    #[cfg(test)]
    let (audit_writer, audit_task) = snitchwatch_bridge::profiles::audit_writer::spawn_with_gates(
        audit_store,
        audit_clock,
        test_gates.audit,
    );
    profiles_mgr.attach_audit(audit_writer.clone()).await;
    let mut profile_tasks = profiles_mgr
        .clone()
        .spawn_enforcer(vec![profile_rules_synced, profile_version_changed]);
    profile_tasks.push(profiles_mgr.clone().spawn_auto_switch(network_watcher));
    profile_tasks.push(audit_task);
    let profile_audit = snitchwatch_bridge::profiles::audit_router::ProfileAuditRouter::new(
        audit_writer.clone(),
        profiles_mgr.clone(),
    );
    let (process_details_router, process_settings_task) =
        snitchwatch_bridge::process_details::ProcessDetailsRouter::spawn(process_details.clone());
    let process_expiry_task = tokio::spawn(async move { process_details.expire_entries().await });
    let blocklist_tasks = BlocklistTasks::spawn(
        blocklists_mgr.clone(),
        broadcast_tx.clone(),
        DEFAULT_REFRESH_TICK,
        Some(rules_synced),
    );
    let curated_handle = curated.spawn(curated_synced);
    // After the last fallible step, like the blocklist tasks: idle until the
    // owner enables it, then a jittered refresh about every six hours.
    let threat_feed_task = threat_feeds.map(|service| tokio::spawn(service.run()));
    let (ws_shutdown_tx, ws_shutdown_rx) = oneshot::channel::<()>();

    let ws_server_handle = tokio::spawn(async move {
        tokio::select! {
            res = ws_server.serve(ws_listener) => {
                if let Err(e) = res {
                    error!(error = %e, "ws_server::serve exited");
                }
            }
            _ = ws_shutdown_rx => {
                info!("ws server shutdown signal received");
            }
        }
    });

    // --- gRPC Ui server -----------------------------------------------------
    let tray_rx = tray_pub.subscribe();

    // Subscribe before spawning the relays (see `relays::spawn_tray_and_notice_relays`).
    relays::spawn_tray_and_notice_relays(&tray_pub, &notice_bus, &broadcast_tx);
    let (pause_clear_handle, pause_expiry_handle) = relays::spawn_pause_tasks(
        &client_presence,
        &filter_pause,
        &cache,
        &broadcast_tx,
        &notice_bus,
    );

    // Grabbed before `.into_server()` consumes `ui_service_inner` — the
    // daemon-down watchdog below needs this to watch daemon liveness.
    let liveness = ui_service_inner.liveness_handle();

    // Outbound rule commands (enable/disable/delete) for the connected daemon,
    // and the bridge's copy of its rules (#48). Same "grab before
    // into_server()" reason as `liveness` above.
    let daemon_commands = ui_service_inner.daemon_commands();
    let daemon_stream_ready = daemon_commands.stream_ready();
    let rules = ui_service_inner.rules_handle();
    // Names a rule command or an import is changing; neither may race the
    // other on one name (P2.1).
    let busy_names = busy::BusyNames::default();
    // Rule import/export (roadmap P2.7): its own task; the pump only routes.
    let rules_import = rules_import::RulesImport::spawn(
        daemon_commands.clone(),
        rules.clone(),
        broadcast_tx.clone(),
        busy_names.clone(),
    );
    // Rule commands (P2.1 editor checks and results); the pump only routes.
    let rule_commands = rule_commands::RuleCommands::new(
        daemon_commands.clone(),
        rules.clone(),
        broadcast_tx.clone(),
        busy_names.clone(),
    )
    .with_curated(curated.clone());
    tokio::spawn(prune_expired_rules_every(
        RULE_EXPIRY_TICK,
        Arc::downgrade(&rules),
        broadcast_tx.clone(),
        ui_service_inner.rule_hits_handle(),
    ));

    // Diagnostics: combines daemon-reachability (`liveness`), opensnitchd's
    // reported firewall status, and local kernel probes into the four-check
    // report the GUI renders. Constructed here (before `.into_server()`
    // consumes `ui_service_inner`) so `firewall_status_handle()` is still
    // reachable.
    let firewall_status = ui_service_inner.firewall_status_handle();
    let alert_store = ui_service_inner.alert_store_handle();
    let kernel_probe: Arc<dyn snitchwatch_bridge::diagnostics::kernel_probe::KernelProbe> =
        Arc::new(snitchwatch_bridge::diagnostics::kernel_probe::RealKernelProbe);
    let diagnostics_ctx = Arc::new(snitchwatch_bridge::diagnostics::DiagnosticsCtx::new(
        liveness.clone(),
        firewall_status,
        kernel_probe,
        alert_store,
    ));
    // Late-bind the assembler into `UiService` so `post_alert` can push a
    // fresh report the moment a daemon alert arrives, not just on the next
    // poll/recheck — see `UiService::diagnostics_ctx`'s doc comment for why
    // this can't be a constructor parameter.
    let support_sources = snitchwatch_bridge::support_bundle::Sources {
        mode: support_mode,
        capabilities: support_capabilities,
        started: support_started,
        token: token.clone(),
        daemon: daemon_commands.clone(),
        daemon_config: ui_service_inner.daemon_config_handle(),
        diagnostics: diagnostics_ctx.clone(),
        presence: client_presence.clone(),
        read_recording_overview: gate.as_ref().map(|gate| gate.support_read_summary()),
        profiles: profiles_mgr.clone(),
        blocklists: blocklists_mgr.clone(),
    };
    let support_bundle = snitchwatch_bridge::support_bundle::SupportBundleRouter::new(
        Some(audit_writer),
        move |audit| {
            #[cfg(test)]
            if let Some(gate) = &test_gates.support {
                gate();
            }
            support_sources.build(audit)
        },
    );
    ui_service_inner.set_diagnostics_ctx(diagnostics_ctx.clone());
    // No startup broadcast here: no client has subscribed to `broadcast_tx`
    // yet at this point in `run()`, so a send would always be dropped. The
    // GUI's `DaemonHealthModel::start_bridge_feed` sends
    // `ClientMessage::RecheckDiagnostics` immediately after subscribing,
    // which is the actual startup-report delivery path.

    // Same "grab before into_server()" reason: the snapshot answer.
    let prompt_slot_for_pump = ui_service_inner.prompt_slot_handle();
    let daemon_config_for_pump = ui_service_inner.daemon_config_handle();
    let rule_hits_for_pump = rule_hits.clone();
    let ui_service = ui_service_inner.into_server();
    let (grpc_shutdown_tx, grpc_shutdown_rx) = oneshot::channel::<()>();

    // Daemon-down watchdog: republishes TrayState::DaemonDown when opensnitchd
    // goes unreachable (no gRPC activity and no open Notifications stream),
    // and resyncs to the cache's real Idle/Pending(n) once it's reachable
    // again. See daemon_watchdog's module doc for the timeout rationale.
    let watchdog_handle = tokio::spawn(snitchwatch_bridge::daemon_watchdog::run_with_history(
        liveness,
        tray_pub.clone(),
        cache.clone(),
        diagnostics_ctx.clone(),
        broadcast_tx.clone(),
        recorder,
    ));

    let grpc_server_handle = tokio::spawn(async move {
        let serve = Server::builder()
            // Dead-peer detection: if the TCP connection to opensnitchd dies
            // without a clean FIN/RST (network drop, host crash, VM pause),
            // a still-pending Notifications stream would otherwise sit open
            // forever, wedging DaemonLiveness::open_notification_streams
            // above zero and making the daemon read as permanently alive.
            // HTTP/2 PING frames every 5s (with a 10s reply timeout) surface
            // that as a real stream close well inside DAEMON_DOWN_TIMEOUT
            // (10s) — see `daemon_liveness`'s module doc for the liveness
            // model this closes the loop on.
            .http2_keepalive_interval(Some(Duration::from_secs(5)))
            .http2_keepalive_timeout(Some(Duration::from_secs(10)))
            .add_service(ui_service)
            .serve_with_incoming_shutdown(incoming, async {
                let _ = grpc_shutdown_rx.await;
            });
        if let Err(e) = serve.await {
            error!(error = %e, "grpc Ui server exited");
        } else {
            info!("grpc Ui server stopped");
        }
    });

    relays::spawn_profile_event_relay(&profiles_mgr, &broadcast_tx);

    // --- Upstream pump: WS client messages → cache (→ oneshot resolve) -------
    // Profile-related messages are routed to `ProfilesManager` directly
    // (mirroring `handle_blocklist_action`'s treatment of blocklist
    // messages); everything else goes through the connection-cache pump.
    let analysis_exports = analysis_export::AnalysisExports::new(cache.clone());
    let exports_for_pump = analysis_exports.clone();
    let cache_for_upstream = cache.clone();
    let profiles_for_upstream = profiles_mgr;
    let blocklists_for_upstream = blocklists_mgr;
    let snapshot_tx = broadcast_tx.clone();
    let tray_pub_for_snapshot = tray_pub.clone();
    let filter_pause_for_pump = filter_pause.clone();
    let presence_for_pump = client_presence.clone();
    let diagnostics_ctx_for_pump = diagnostics_ctx.clone();
    let commands_for_pump = daemon_commands;
    let rules_for_pump = rules.clone();
    let blocklist_worker = blocklist_tasks.worker.clone();
    let curated_for_pump = curated.clone();
    tokio::spawn(async move {
        while let Some(Inbound { corr, message }) = inbound_rx.recv().await {
            // The span covers the synchronous routing only (O04-1): a task a
            // router spawns gets a clone of `corr` and logs it as a field.
            let span = info_span!(
                "ws_request",
                corr = %corr,
                conn = corr.conn(),
                action = message.action()
            );
            let routed = span.in_scope(|| {
                let msg = process_details_router.try_route(message, &corr)?;
                let msg = profile_audit.try_route(msg, &corr)?;
                let msg = support_bundle.try_route(msg, &corr)?;
                let msg = exports_for_pump.try_route(msg, &corr)?;
                // Blocklist messages go to the single blocklist worker;
                // queueing never waits on a fetch (issue #45).
                let msg = blocklist_worker.try_route(msg, &corr)?;
                let msg = rules_import.try_route(msg, &corr)?;
                let msg = rule_commands.try_route(msg, &corr)?;
                curated_for_pump.try_route(msg, &corr)
            });
            let Some(msg) = routed else {
                continue;
            };
            // Special-cased before is_profile_message/upstream::apply — this
            // changes the shared filter pause + tray state, not cache state
            // those own. See docs/superpowers/plans/2026-07-12-tray-filter-off.md.
            if let ClientMessage::SetFilteringPaused {
                paused,
                duration_secs,
                sender_generation,
                sender_uid,
            } = msg
            {
                // Every pause goes through `apply_pause_request` (#47): it is
                // timed, and it applies only while its sender's GUI session
                // generation is current.
                snitchwatch_bridge::client_presence::apply_pause_request(
                    &presence_for_pump,
                    &filter_pause_for_pump,
                    PauseRequest::from_wire(paused, duration_secs),
                    sender_generation,
                    sender_uid,
                );
                // A pause also lets the prompts already waiting through,
                // Allow once (issue #78). A no-op unless a pause applies.
                snitchwatch_bridge::pause_answers::answer_waiting(
                    &filter_pause_for_pump,
                    &cache_for_upstream,
                    &snapshot_tx,
                )
                .await;
                // Always, even for an ignored or rejected request, so every
                // GUI and the tray show the state that is actually in effect.
                relays::announce_pause_state(
                    &filter_pause_for_pump,
                    &cache_for_upstream,
                    &snapshot_tx,
                )
                .await;
                continue;
            }
            if let ClientMessage::DecideLater { row_id } = &msg {
                // Needs the daemon's settings, which `upstream::apply` doesn't
                // have (prompt-slot plan Part C).
                if let Err(e) = snitchwatch_bridge::deferred_answers::decide_later(
                    &cache_for_upstream,
                    &daemon_config_for_pump,
                    &snapshot_tx,
                    row_id,
                )
                .await
                {
                    warn!(error = %e, "decide later not applied");
                }
                continue;
            }
            if let ClientMessage::RecheckDiagnostics = msg {
                // The user-driven "re-baseline": clear stored daemon alerts
                // before re-running the report, rather than on every
                // subscribe() — see `daemon_alerts`'s module doc for why a
                // fresh subscribe is the wrong trigger. A problem that
                // persists will re-alert on the daemon's next restart.
                diagnostics_ctx_for_pump.clear_alerts();
                let _ = diagnostics_ctx_for_pump.publish(&snapshot_tx);
                continue;
            }
            if is_profile_message(&msg) {
                profile_actions::handle(profiles_for_upstream.clone(), msg, &snapshot_tx, &corr)
                    .await;
                continue;
            }
            let effect = {
                let mut cache = cache_for_upstream.lock().await;
                upstream::apply(&mut cache, msg)
            };
            match effect {
                Ok(UpstreamEffect::SnapshotRequested) => {
                    // A feed consumer lagged past delta messages and asked for
                    // full state. Re-broadcast the snapshots the bridge itself
                    // owns: connection rows (clear + full insert, the same
                    // sequence a fresh view needs), blocklists, profiles,
                    // the daemon's rules (empty until a snapshot has been
                    // committed, see `ClientMessage::RequestSnapshot`), diagnostics,
                    // tray and filter-pause state.
                    let rows: Vec<_> = {
                        let cache = cache_for_upstream.lock().await;
                        cache.rows().iter().cloned().collect()
                    };
                    let _ = snapshot_tx.send(ServerMessage::ClearConnectionRows);
                    if !rows.is_empty() {
                        let _ = snapshot_tx.send(ServerMessage::InsertConnectionRows { rows });
                    }
                    match downstream::build_set_blocklists(&blocklists_for_upstream).await {
                        Ok(m) => {
                            let _ = snapshot_tx.send(m);
                            let _ = snapshot_tx.send(downstream::build_set_blocklist_leftovers(
                                &blocklists_for_upstream,
                            ));
                        }
                        Err(e) => warn!(error = %e, "snapshot: blocklists rebuild failed"),
                    }
                    match downstream::build_set_profiles(&profiles_for_upstream).await {
                        Ok(m) => {
                            let _ = snapshot_tx.send(m);
                        }
                        Err(e) => warn!(error = %e, "snapshot: profiles rebuild failed"),
                    }
                    publish_rules(&rules_for_pump, &snapshot_tx);
                    let _ = diagnostics_ctx_for_pump.publish(&snapshot_tx);
                    let _ = snapshot_tx.send(ServerMessage::TrayState {
                        state: tray_pub_for_snapshot.subscribe().borrow().clone(),
                    });
                    prompt_slot_for_pump.announce(&snapshot_tx);
                    rule_hits_for_pump.announce(&snapshot_tx);
                    curated_for_pump.announce();
                    // Including `paused: false`: a GUI that was away when a
                    // pause ended learns it here. Sent under the cache lock,
                    // like every other pause announcement, so it can't
                    // overtake a newer one.
                    {
                        let _cache = cache_for_upstream.lock().await;
                        let _ = snapshot_tx.send(filter_pause_for_pump.state().to_message());
                    }
                    info!("re-broadcast state snapshots after feed lag");
                }
                Ok(UpstreamEffect::VerdictApplied { row_id, .. }) => {
                    // `ConnectionCache::resolve` updates its authoritative row
                    // and wakes the blocked AskRule RPC, but the cache itself
                    // deliberately has no broadcast dependency. Fan the updated
                    // row back out here so every live UI replaces its pending
                    // row immediately after an Allow/Deny click.
                    let updated_row = cache_for_upstream
                        .lock()
                        .await
                        .rows()
                        .iter()
                        .find(|row| row.id == row_id)
                        .cloned();
                    if let Some(row) = updated_row {
                        if let Err(e) = snapshot_tx
                            .send(ServerMessage::UpdateConnectionRows { rows: vec![row] })
                        {
                            warn!(error = %e, "verdict update broadcast failed");
                        }
                    } else {
                        error!(%row_id, "verdict applied but resolved row is absent from cache");
                    }
                    // The answer to the prompt `row_id`: its row and the
                    // verdict's corr, nothing of the connection's content.
                    info!(row = %row_id, corr = %corr, conn = corr.conn(), "applied verdict and broadcast row update");
                }
                Ok(effect) => {
                    rule_effect::send(
                        &effect,
                        &commands_for_pump,
                        &rules_for_pump,
                        &snapshot_tx,
                        &corr,
                    );
                }
                Err(e) => error!(error = %e, "upstream apply failed"),
            }
        }
    });

    relays::spawn_traffic_pump(&broadcast_tx);

    Ok(RunningBridge {
        ws_socket_path: config.ws_socket_path,
        ws_token_path,
        ws_token: token,
        grpc_endpoint,
        broadcast_tx,
        inbound_tx,
        tray_rx,
        daemon_stream_ready,
        #[cfg(test)]
        client_presence,
        #[cfg(test)]
        daemon_version,
        servers: running::Servers {
            gui: ws_server_handle,
            daemon: grpc_server_handle,
        },
        ws_shutdown_tx: Some(ws_shutdown_tx),
        grpc_shutdown_tx: Some(grpc_shutdown_tx),
        watchdog_handle,
        pause_expiry_handle,
        pause_clear_handle,
        blocklist_tasks,
        analysis_exports,
        profile_tasks,
        process_details_tasks: [process_settings_task, process_expiry_task],
        rule_hits,
        rule_hits_ticker,
        curated_handle,
        curated,
        threat_feed_task,
        history_gate: gate,
    })
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;

#[cfg(test)]
mod pause_tests;

#[cfg(test)]
mod leftover_unix_tests;

#[cfg(test)]
mod rule_hits_restart_tests;

#[cfg(test)]
mod rules_count_hint_unix_tests;

#[cfg(test)]
mod unix_peer_key_tests;

#[cfg(test)]
mod server_ended_tests;
