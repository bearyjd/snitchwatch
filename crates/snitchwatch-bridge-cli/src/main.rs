//! Bridge CLI — runs the bridge that exposes a gRPC `Ui` server (which
//! opensnitchd dials in to) and a WebSocket server for the GUI front-end.
//!
//! Usage:
//!   snitchwatch-bridge-cli [-h | --help] [-V | --version]
//!
//! `--help` and `--version` print and exit 0 *before* the async runtime,
//! tracing, or any socket/token/bind exist: `main` is synchronous and classifies
//! argv first, and only builds the tokio runtime for a real bridge start. A
//! closed stdout (`--help | head -c0`) is not an error. Every other argument is
//! ignored.
//!
//! Env vars (all optional):
//!   SNITCHWATCH_DEV_TCP=1   Dev only: allow loopback TCP for gRPC (#35). Without
//!                           it the gRPC listener is the per-user Unix socket
//!                           $XDG_RUNTIME_DIR/snitchwatch-grpc/opensnitchd.sock.
//!   SNITCHWATCH_GRPC_BIND   gRPC bind address, loopback only (default: 127.0.0.1:0);
//!                           an error unless SNITCHWATCH_DEV_TCP=1 is also set.
//!   SNITCHWATCH_WS_SOCKET   Unix domain socket path for the WS server
//!                           (default: $XDG_RUNTIME_DIR/snitchwatch/bridge.sock)
//!   SNITCHWATCH_SYSTEM_BRIDGE=1  Strict systemd socket activation: root-only
//!                           daemon Unix socket and group-accessible GUI socket.
//!   STATE_DIRECTORY         Set by systemd's `StateDirectory=`: where blocklist
//!                           subscriptions (`blocklists.sqlite3`) and profiles
//!                           (`profiles.sqlite3`) persist. The system bridge
//!                           accepts only /var/lib/snitchwatch.
//!   SNITCHWATCH_STATE_DIR   Used when STATE_DIRECTORY is unset. With neither,
//!                           subscriptions and profiles are kept in memory only.
//!
//! On startup the CLI prints machine-parseable lines to stdout so test
//! harnesses and wrapping processes (and the GUI shell) can discover the
//! gRPC port, the WS Unix socket, and the handshake token:
//!
//!   GRPC_SOCKET_PATH=<path>
//!   WS_SOCKET_PATH=<path>
//!   WS_TOKEN_PATH=<path>
//! With SNITCHWATCH_DEV_TCP=1 it reports GRPC_LISTEN_ADDR=<addr> instead of
//! GRPC_SOCKET_PATH. System mode writes its token to /run/snitchwatch-auth/token with mode 0640.
//!
//! The token file is written with mode 0600 under the same directory the
//! socket lives in.
//!
//! All of the orchestration logic lives in `snitchwatch_bridge_cli::run` so
//! integration tests can exercise it without spawning a subprocess.

use std::io::{ErrorKind, Write};

use anyhow::{Context, Result};
use snitchwatch_bridge_cli::cli::{self, EarlyExit};
use snitchwatch_bridge_cli::{
    activation, reject_dev_tcp_in_system_mode, resolve_storage, run_system, run_with_options,
    BridgeConfig, BridgeMode, GrpcEndpoint, RunOptions, DEV_TCP_ENV,
};
use tracing::info;

/// How long unfinished blocking work may hold up the exit; below the unit's
/// `TimeoutStopSec`.
const EXIT_GRACE: std::time::Duration = std::time::Duration::from_secs(8);

fn main() -> Result<()> {
    // Before anything else — before the async runtime, tracing, or any
    // socket/token/bind: these flags must never touch the socket, the token
    // file, or the gRPC port (a bridge may already be running with them).
    if let Some(early) = cli::early_exit(std::env::args_os()) {
        return match print_early_exit(early) {
            // The reader went away (`--help | head -c0`): nothing left to say.
            Err(e) if e.kind() != ErrorKind::BrokenPipe => {
                Err(anyhow::Error::new(e).context("failed to write to stdout"))
            }
            _ => Ok(()),
        };
    }

    // The same runtime `#[tokio::main]` would build.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to build the tokio runtime")?;
    let outcome = runtime.block_on(run_bridge());
    // Dropping the runtime would wait without limit for blocking work, and a
    // bridge that stopped serving must exit to be restarted.
    runtime.shutdown_timeout(EXIT_GRACE);
    outcome
}

/// Write the `--help` / `--version` text to stdout. Not `print!`: that panics
/// on a closed pipe (Rust ignores SIGPIPE, so the write fails with EPIPE).
fn print_early_exit(early: EarlyExit) -> std::io::Result<()> {
    let text = match early {
        EarlyExit::Help => cli::usage(),
        EarlyExit::Version => format!("{}\n", cli::version_line()),
    };
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(text.as_bytes())?;
    stdout.flush()
}

async fn run_bridge() -> Result<()> {
    snitchwatch_bridge_cli::logging::init();

    let mut bridge = match std::env::var_os("SNITCHWATCH_SYSTEM_BRIDGE") {
        Some(mode) if mode == std::ffi::OsStr::new("1") => {
            reject_dev_tcp_in_system_mode(std::env::var_os(DEV_TCP_ENV).as_deref())?;
            run_system(activation::load().context("system socket activation failed")?).await?
        }
        Some(_) => anyhow::bail!("SNITCHWATCH_SYSTEM_BRIDGE must be 1 when set"),
        None => {
            // Resolved before storage or any bind: a bad listener choice
            // (#35) must fail with no I/O.
            let config = BridgeConfig::from_env()?;
            let options = RunOptions {
                storage: resolve_storage(BridgeMode::User),
                blocklist_fetcher: None,
                threat_feed_fetcher: None,
                mode: BridgeMode::User,
            };
            run_with_options(config, options).await?
        }
    };

    // Machine-parseable lines for test harnesses / the GUI launcher. Order
    // matters: opensnitchd wrappers grep for the gRPC line first.
    match &bridge.grpc_endpoint {
        GrpcEndpoint::Tcp(addr) => println!("GRPC_LISTEN_ADDR={addr}"),
        GrpcEndpoint::Unix(path) | GrpcEndpoint::UserUnix(path) => {
            println!("GRPC_SOCKET_PATH={}", path.display())
        }
    }
    println!("WS_SOCKET_PATH={}", bridge.ws_socket_path.display());
    println!("WS_TOKEN_PATH={}", bridge.ws_token_path.display());

    let failed = tokio::select! {
        signal = wait_for_shutdown_signal() => {
            signal?;
            info!("shutdown signal received");
            None
        }
        server = bridge.server_ended() => Some(server),
    };
    if failed.is_some() {
        exit_after(EXIT_GRACE)?;
    }
    bridge.shutdown();
    match failed {
        None => Ok(()),
        // A failed exit, so `Restart=on-failure` starts a working bridge.
        Some(server) => anyhow::bail!("the {server} server stopped unexpectedly"),
    }
}

/// Exit with a failure `grace` from now, whatever is still running then.
/// `RunningBridge::shutdown` saves state on this thread, and a save stuck on
/// a bad disk must not keep a bridge that stopped serving from restarting.
fn exit_after(grace: std::time::Duration) -> Result<()> {
    std::thread::Builder::new()
        .name("exit-deadline".into())
        .spawn(move || {
            std::thread::sleep(grace);
            tracing::error!("the final saves did not finish in time; exiting without them");
            std::process::exit(1);
        })
        .context("failed to start the exit deadline")?;
    Ok(())
}

/// Block until the process is asked to stop.
///
/// Handles both SIGINT (Ctrl-C in an interactive shell) and SIGTERM (what
/// `systemctl stop snitchwatch-system-bridge.service` sends). Without the
/// SIGTERM arm, running under systemd would fall back to the default SIGTERM
/// disposition (immediate termination) and skip the clean `bridge.shutdown()`
/// path — the bridge is packaged as a systemd service, so a graceful
/// SIGTERM stop is the common case, not the exception.
#[cfg(unix)]
async fn wait_for_shutdown_signal() -> Result<()> {
    use tokio::signal::unix::{signal, SignalKind};

    let mut sigterm = signal(SignalKind::terminate())?;
    tokio::select! {
        res = tokio::signal::ctrl_c() => res?,
        _ = sigterm.recv() => {}
    }
    Ok(())
}

#[cfg(not(unix))]
async fn wait_for_shutdown_signal() -> Result<()> {
    tokio::signal::ctrl_c().await?;
    Ok(())
}
