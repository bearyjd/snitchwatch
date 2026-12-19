//! The bridge's blocklist wiring (issue #45 PR A), driven through
//! `run_with_options` with a test fetcher (no network):
//! - subscribe messages reach the manager, and persist in the state
//!   directory across a restart, where the refresh loop picks them up;
//! - a slow fetch never stalls a verdict;
//! - `SetBlocklists.storage` reports the resolved storage;
//! - only `main.rs` and `run_system` resolve the state directory.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use mock_opensnitchd::MockOpensnitchd;
use snitchwatch_bridge::blocklists::fetcher::{process_body, BlocklistFetch, FetchOutcome};
use snitchwatch_bridge::blocklists::store::BlocklistStore;
use snitchwatch_bridge::ws_messages::{
    BlocklistSummary, ClientMessage, ServerMessage, StorageStatus, VerdictAction, VerdictDuration,
    VerdictScope, ENFORCEMENT_NOT_ENFORCED,
};
use snitchwatch_bridge_cli::{
    run, run_with_options, BridgeConfig, BridgeMode, EphemeralReason, RunOptions, RunningBridge,
    Storage, PER_USER_REASON,
};
use snitchwatch_proto::protocol::Connection;
use tokio::sync::{broadcast, Notify};
use tokio_tungstenite::tungstenite::Message;

const LIST_URL: &str = "https://lists.invalid/ads.txt";
const LIST_BODY: &str = "0.0.0.0 ads.example\n0.0.0.0 tracker.example\n";
const WAIT: Duration = Duration::from_secs(10);

/// Serves [`LIST_BODY`] for every URL. Counts calls per URL.
#[derive(Default)]
struct TestFetcher {
    calls: Mutex<HashMap<String, usize>>,
}

impl TestFetcher {
    fn calls(&self, url: &str) -> usize {
        self.calls.lock().unwrap().get(url).copied().unwrap_or(0)
    }
}

#[async_trait::async_trait]
impl BlocklistFetch for TestFetcher {
    async fn fetch(&self, url: &str) -> FetchOutcome {
        *self
            .calls
            .lock()
            .unwrap()
            .entry(url.to_string())
            .or_default() += 1;
        process_body(LIST_BODY)
    }
}

/// Blocks every fetch until `release` is notified.
#[derive(Default)]
struct GatedFetcher {
    started: Notify,
    release: Notify,
}

#[async_trait::async_trait]
impl BlocklistFetch for GatedFetcher {
    async fn fetch(&self, _url: &str) -> FetchOutcome {
        self.started.notify_one();
        self.release.notified().await;
        process_body(LIST_BODY)
    }
}

fn config(dir: &Path) -> BridgeConfig {
    BridgeConfig {
        cache_capacity: 64,
        ..BridgeConfig::user_unix_for_tests(dir)
    }
}

fn options(storage: Storage, fetcher: Arc<dyn BlocklistFetch>) -> RunOptions {
    RunOptions {
        storage,
        blocklist_fetcher: Some(fetcher),
        threat_feed_fetcher: None,
        mode: BridgeMode::User,
    }
}

/// Ask for a snapshot and return its `SetBlocklists`.
async fn snapshot(
    bridge: &RunningBridge,
    rx: &mut broadcast::Receiver<ServerMessage>,
) -> (Vec<BlocklistSummary>, Option<StorageStatus>) {
    bridge
        .inbound_tx
        .send(ClientMessage::RequestSnapshot.into())
        .await
        .unwrap();
    tokio::time::timeout(WAIT, async {
        loop {
            if let ServerMessage::SetBlocklists {
                blocklists,
                storage,
            } = rx.recv().await.expect("broadcast closed")
            {
                return (blocklists, storage);
            }
        }
    })
    .await
    .expect("no SetBlocklists in the snapshot")
}

/// Snapshot until the subscription list satisfies `done`.
async fn snapshot_until(
    bridge: &RunningBridge,
    rx: &mut broadcast::Receiver<ServerMessage>,
    what: &str,
    done: impl Fn(&[BlocklistSummary]) -> bool,
) -> (Vec<BlocklistSummary>, Option<StorageStatus>) {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (lists, storage) = snapshot(bridge, rx).await;
        if done(&lists) {
            return (lists, storage);
        }
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Subscribe and download, restart on the same state directory: the
/// subscription and its download are still there, and a fresh list is not
/// downloaded again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subscriptions_persist_across_a_restart() {
    let sockets = tempfile::tempdir().unwrap();
    let state_dir = tempfile::tempdir().unwrap();
    let state = state_dir.path().canonicalize().unwrap();

    let first_fetcher = Arc::new(TestFetcher::default());
    let bridge = run_with_options(
        config(sockets.path()),
        options(Storage::Persistent(state.clone()), first_fetcher.clone()),
    )
    .await
    .unwrap();
    let mut rx = bridge.broadcast_tx.subscribe();
    bridge
        .inbound_tx
        .send(ClientMessage::SubscribeBlocklist {
            url: LIST_URL.into(),
        }.into())
        .await
        .unwrap();
    let (_, storage) = snapshot_until(&bridge, &mut rx, "the first download", |l| {
        l.first().is_some_and(|l| l.status == "ok")
    })
    .await;
    assert_eq!(
        storage,
        Some(StorageStatus {
            unreadable: false,
            persistent: true,
            reason: None
        })
    );
    bridge.shutdown();
    assert!(state.join("blocklists.sqlite3").is_file());

    let second_fetcher = Arc::new(TestFetcher::default());
    let bridge = run_with_options(
        config(sockets.path()),
        options(Storage::Persistent(state), second_fetcher.clone()),
    )
    .await
    .unwrap();
    let mut rx = bridge.broadcast_tx.subscribe();
    let (restored, _) = snapshot(&bridge, &mut rx).await;
    // Give the startup refresh tick its chance: a fresh list isn't due.
    tokio::time::sleep(Duration::from_millis(300)).await;
    bridge.shutdown();
    assert_eq!(second_fetcher.calls(LIST_URL), 0);
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].url, LIST_URL);
    assert_eq!(restored[0].status, "ok");
    assert_eq!(restored[0].entry_count, 2);
    // Downloaded, but a per-user bridge never installs blocklist rules
    // (issue #45 review M3); it says why.
    assert_eq!(restored[0].enforcement, ENFORCEMENT_NOT_ENFORCED);
    assert_eq!(
        restored[0].enforcement_reason.as_deref(),
        Some(PER_USER_REASON)
    );
}

/// A stored list that was never downloaded is fetched by the refresh loop's
/// first tick at startup.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_due_stored_subscription_is_refreshed_at_startup() {
    let sockets = tempfile::tempdir().unwrap();
    let state_dir = tempfile::tempdir().unwrap();
    let state = state_dir.path().canonicalize().unwrap();
    seed_never_downloaded(&state);
    let fetcher = Arc::new(TestFetcher::default());
    let bridge = run_with_options(
        config(sockets.path()),
        options(Storage::Persistent(state), fetcher.clone()),
    )
    .await
    .unwrap();
    let mut rx = bridge.broadcast_tx.subscribe();
    let (refreshed, _) = snapshot_until(&bridge, &mut rx, "the startup refresh", |l| {
        l.first().is_some_and(|l| l.status == "ok")
    })
    .await;
    bridge.shutdown();
    assert_eq!(fetcher.calls(LIST_URL), 1);
    assert_eq!(refreshed[0].entry_count, 2);
}

/// Store one subscription to [`LIST_URL`] that was never attempted.
fn seed_never_downloaded(state: &Path) {
    let store = BlocklistStore::open(&state.join("blocklists.sqlite3")).unwrap();
    store
        .upsert_subscription(&snitchwatch_bridge::blocklists::store::Subscription {
            id: "due".into(),
            url: LIST_URL.into(),
            display_name: "due".into(),
            format_hint: None,
            refresh_interval_secs: 86_400,
            last_fetched_at: None,
            last_attempt_at: None,
            last_fetch_status: snitchwatch_bridge::blocklists::store::FetchStatus::Pending,
            entry_count: 0,
        })
        .unwrap();
}

/// L7: the blocklist worker and refresh loop start only once nothing else
/// can fail; a failed start leaves no task downloading in the background.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_start_runs_no_blocklist_tasks() {
    let state_dir = tempfile::tempdir().unwrap();
    let state = state_dir.path().canonicalize().unwrap();
    seed_never_downloaded(&state);
    // The socket's parent is a regular file: writing the token fails.
    let sockets = tempfile::tempdir().unwrap();
    let not_a_dir = sockets.path().join("file");
    std::fs::write(&not_a_dir, b"").unwrap();
    let fetcher = Arc::new(TestFetcher::default());
    let started = run_with_options(
        config(&not_a_dir),
        options(Storage::Persistent(state), fetcher.clone()),
    )
    .await;
    assert!(started.is_err(), "the bridge started without its token");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        fetcher.calls(LIST_URL),
        0,
        "a blocklist task outlived the failed start"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn set_blocklists_reports_the_resolved_storage() {
    let sockets = tempfile::tempdir().unwrap();

    let bridge = run(config(sockets.path())).await.unwrap();
    let mut rx = bridge.broadcast_tx.subscribe();
    let (_, storage) = snapshot(&bridge, &mut rx).await;
    bridge.shutdown();
    assert_eq!(
        storage,
        Some(StorageStatus {
            unreadable: false,
            persistent: false,
            reason: None
        }),
        "run() is in-process and never persistent"
    );

    // A directory where the database file should be: the store can't open,
    // the bridge still starts, in memory, and says why.
    let state_dir = tempfile::tempdir().unwrap();
    let state = state_dir.path().canonicalize().unwrap();
    std::fs::create_dir(state.join("blocklists.sqlite3")).unwrap();
    let bridge = run_with_options(
        config(sockets.path()),
        options(Storage::Persistent(state), Arc::new(TestFetcher::default())),
    )
    .await
    .unwrap();
    let mut rx = bridge.broadcast_tx.subscribe();
    let (_, storage) = snapshot(&bridge, &mut rx).await;
    bridge.shutdown();
    let storage = storage.expect("storage status");
    assert!(!storage.persistent);
    assert!(
        storage
            .reason
            .as_deref()
            .is_some_and(|r| r.starts_with("blocklist store: ")),
        "{storage:?}"
    );

    let bridge = run_with_options(
        config(sockets.path()),
        options(
            Storage::Ephemeral(EphemeralReason::Unusable(
                "unexpected state directory /x".into(),
            )),
            Arc::new(TestFetcher::default()),
        ),
    )
    .await
    .unwrap();
    let mut rx = bridge.broadcast_tx.subscribe();
    let (_, storage) = snapshot(&bridge, &mut rx).await;
    bridge.shutdown();
    assert_eq!(
        storage,
        Some(StorageStatus {
            unreadable: false,
            persistent: false,
            reason: Some("unexpected state directory /x".into())
        })
    );
}

/// The pump only enqueues blocklist work: with a fetch stuck in flight, a
/// verdict for a pending prompt still applies at once (issue #45).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_fetch_never_stalls_a_verdict() {
    let sockets = tempfile::tempdir().unwrap();
    let fetcher = Arc::new(GatedFetcher::default());
    let bridge = run_with_options(
        config(sockets.path()),
        options(
            Storage::Ephemeral(EphemeralReason::InProcess),
            fetcher.clone(),
        ),
    )
    .await
    .unwrap();
    let mut rx = bridge.broadcast_tx.subscribe();

    // `ask_rule` only prompts while an authenticated GUI is attached.
    let transport = tokio::net::UnixStream::connect(&bridge.ws_socket_path)
        .await
        .unwrap();
    let (mut gui, _) = tokio_tungstenite::client_async("ws://localhost/stream", transport)
        .await
        .unwrap();
    gui.send(Message::Text(bridge.ws_token.as_str().into()))
        .await
        .unwrap();
    let ack = gui.next().await.unwrap().unwrap();
    assert!(matches!(ack, Message::Text(ref text) if text.contains("authenticated")));

    bridge
        .inbound_tx
        .send(ClientMessage::SubscribeBlocklist {
            url: LIST_URL.into(),
        }.into())
        .await
        .unwrap();
    tokio::time::timeout(WAIT, fetcher.started.notified())
        .await
        .expect("the subscribe never started its fetch");

    let grpc_path = bridge.grpc_endpoint.unix_path().unwrap().to_path_buf();
    let ask = tokio::spawn(async move {
        let mut daemon = MockOpensnitchd::connect_unix(&grpc_path).await.unwrap();
        daemon
            .ask_rule(Connection {
                protocol: "tcp".into(),
                dst_host: "example.com".into(),
                dst_ip: "93.184.216.34".into(),
                dst_port: 443,
                process_path: "/usr/bin/curl".into(),
                ..Default::default()
            })
            .await
            .unwrap()
    });
    let pending_id = tokio::time::timeout(WAIT, async {
        loop {
            if let ServerMessage::InsertConnectionRows { rows } = rx.recv().await.unwrap() {
                if let Some(row) = rows.into_iter().find(|row| row.action.is_none()) {
                    break row.id;
                }
            }
        }
    })
    .await
    .expect("no pending row");

    bridge
        .inbound_tx
        .send(ClientMessage::SetVerdict {
            row_id: pending_id.clone(),
            verdict: VerdictAction::Allow,
            scope: VerdictScope::ThisHost,
            duration: Some(VerdictDuration::Once),
            remember: None,
        }.into())
        .await
        .unwrap();
    // The fetch stays gated until released below, so a verdict that waited
    // on it would never arrive: the bound only has to outlast a loaded
    // machine, not measure speed (#110).
    let applied = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if let ServerMessage::UpdateConnectionRows { rows } = rx.recv().await.unwrap() {
                if rows.iter().any(|row| row.id == pending_id) {
                    break;
                }
            }
        }
    })
    .await;
    fetcher.release.notify_one();
    assert!(
        applied.is_ok(),
        "the verdict waited for the blocklist fetch"
    );
    let rule = tokio::time::timeout(WAIT, ask)
        .await
        .expect("AskRule never answered")
        .unwrap();
    assert_eq!(rule.action, "allow");
    bridge.shutdown();
}

/// Lines of `source` with whole-line `//` comments dropped.
fn code(source: &str) -> String {
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The state directory is resolved once, by `main.rs` (per-user) and
/// `run_system`. `run()` / `run_with_incoming` never read it, so tests
/// can't pick up a stray `STATE_DIRECTORY`.
#[test]
fn only_main_and_run_system_resolve_the_state_directory() {
    let lib = code(include_str!("../src/lib.rs"));
    let main = code(include_str!("../src/main.rs"));
    let calls: Vec<usize> = lib
        .match_indices("resolve_storage(")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(calls.len(), 1, "lib.rs must resolve storage exactly once");
    let start = lib
        .find("pub async fn run_system(")
        .expect("run_system moved");
    let end = start + lib[start..].find("\n}\n").expect("end of run_system");
    assert!(
        (start..end).contains(&calls[0]),
        "lib.rs resolves storage outside run_system"
    );
    assert_eq!(main.matches("resolve_storage(").count(), 1);
    // Issue #45 review M3: only the system bridge installs blocklist rules,
    // and only `run_system` may say it is one.
    assert!(
        !main.contains("BridgeMode::System"),
        "main.rs runs a per-user bridge as the system one"
    );
    let run_system = &lib[start..end];
    assert!(run_system.contains("mode: BridgeMode::System"));
    assert_eq!(
        lib.matches("BridgeMode::System").count(),
        run_system.matches("BridgeMode::System").count(),
        "lib.rs says BridgeMode::System outside run_system"
    );
    for (name, source) in [
        ("lib.rs", &lib),
        ("main.rs", &main),
        ("activation.rs", &code(include_str!("../src/activation.rs"))),
        ("cli.rs", &code(include_str!("../src/cli.rs"))),
        (
            "profile_storage.rs",
            &code(include_str!("../src/profile_storage.rs")),
        ),
    ] {
        for forbidden in ["var_os(\"STATE_DIRECTORY\")", "var(\"STATE_DIRECTORY\")"] {
            assert!(!source.contains(forbidden), "{name} reads STATE_DIRECTORY");
        }
        for forbidden in [
            "var_os(\"SNITCHWATCH_STATE_DIR\")",
            "var(\"SNITCHWATCH_STATE_DIR\")",
        ] {
            assert!(
                !source.contains(forbidden),
                "{name} reads SNITCHWATCH_STATE_DIR"
            );
        }
    }
    assert!(
        !include_str!("../src/activation.rs").contains("resolve_storage"),
        "activation.rs resolves storage"
    );
    // Issue #46: profiles use the storage `run_with_incoming` was given.
    assert!(
        !code(include_str!("../src/profile_storage.rs")).contains("resolve_storage("),
        "profile_storage.rs resolves storage"
    );
    let storage = code(include_str!("../src/storage.rs"));
    assert_eq!(
        storage.matches("std::env::var_os(").count(),
        2,
        "storage.rs reads the environment only in resolve_storage"
    );
}
