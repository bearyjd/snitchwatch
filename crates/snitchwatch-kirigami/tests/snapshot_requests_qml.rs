//! How many `RequestSnapshot`s the registered controllers and models send,
//! and whether a closed page's feeds end. Authenticated fixture WebSocket, no
//! live daemon or bridge.
use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
use futures_util::{SinkExt, StreamExt};
use snitchwatch_bridge::ws_messages::ClientMessage;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio_tungstenite::tungstenite::Message;
mod common;

/// Longer than the window feeds share a request in.
const SETTLE: Duration = Duration::from_millis(600);

/// The window's long-lived feeds, as `main.qml` starts them.
const STATE_FEEDS: &str = "
    RulesModel { Component.onCompleted: startBridgeFeed() }
    BlocklistsModel { Component.onCompleted: startBridgeFeed() }
    TrafficModel { Component.onCompleted: startBridgeFeed() }
    ProfilesModel { Component.onCompleted: startBridgeFeed() }
    GeoModel { Component.onCompleted: startBridgeFeed() }
";
const LATE_FEED: &str = "DaemonHealthModel { Component.onCompleted: startBridgeFeed() }";
/// What opening the Rules page creates, plus the other result-only feeds.
const PAGE: &str = "
    RulesIoController { Component.onCompleted: startBridgeFeed() }
    RulesIoController { Component.onCompleted: startBridgeFeed() }
    RuleEditorController { Component.onCompleted: startBridgeFeed() }
    AnalysisExportController { Component.onCompleted: startBridgeFeed() }
    BlocklistEntriesModel { Component.onCompleted: startBridgeFeed() }
";

fn load(children: &str) -> cxx::UniquePtr<QQmlApplicationEngine> {
    let qml = format!("import QtQuick\nimport com.snitchwatch.shell\nItem {{\n{children}\n}}\n");
    let mut engine = QQmlApplicationEngine::new();
    let stderr = common::capture_stderr(|| {
        engine.as_mut().unwrap().load_data(
            &QByteArray::from(&qml),
            &QUrl::from("qrc:/snapshot_requests_probe.qml"),
        );
    });
    assert!(!stderr.contains("snapshot_requests_probe"), "{stderr}");
    engine
}

fn wait_until(what: &str, done: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        if Instant::now() > deadline {
            eprintln!("timed out: {what}");
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

#[test]
fn page_feeds_ask_for_no_snapshot_shared_feeds_ask_once_and_closed_ones_end() {
    common::init_headless_qt_env();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("bridge.sock");
    let token = dir.path().join("token");
    std::fs::write(&token, "fixture-token").unwrap();
    std::env::set_var("SNITCHWATCH_WS_SOCKET", &socket);
    std::env::set_var("SNITCHWATCH_WS_TOKEN_PATH", &token);
    let snapshots = Arc::new(AtomicUsize::new(0));
    let (to_client, mut from_test) = tokio::sync::mpsc::unbounded_channel::<String>();
    let listener = runtime.block_on(async { tokio::net::UnixListener::bind(&socket).unwrap() });
    runtime.spawn({
        let snapshots = snapshots.clone();
        async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _token = ws.next().await;
            ws.send(Message::Text(r#"{"action":"authenticated"}"#.into()))
                .await
                .unwrap();
            loop {
                tokio::select! {
                    incoming = ws.next() => match incoming {
                        Some(Ok(Message::Text(text))) => {
                            if let Ok(ClientMessage::RequestSnapshot) = serde_json::from_str(&text) {
                                snapshots.fetch_add(1, Ordering::SeqCst);
                            }
                        }
                        Some(Ok(_)) => {}
                        _ => break,
                    },
                    Some(text) = from_test.recv() => ws.send(Message::Text(text)).await.unwrap(),
                }
            }
        }
    });
    snitchwatch_kirigami::bridge_runtime::ensure_started();
    let handles = snitchwatch_kirigami::bridge_runtime::handles().unwrap();
    assert!(wait_until("the runtime's own request", || {
        handles.is_connected() && snapshots.load(Ordering::SeqCst) == 1
    }));
    let _app = QGuiApplication::new();
    let requested = || {
        std::thread::sleep(SETTLE);
        snapshots.load(Ordering::SeqCst)
    };
    // Any message no page feed wants: it wakes every feed.
    let poke = || {
        to_client
            .send(r#"{"action":"clearConnectionRows"}"#.into())
            .unwrap()
    };
    // Collected, so one run shows every broken promise.
    let mut failures = Vec::new();

    let baseline = handles.subscriber_count();
    let page = load(PAGE);
    // Five feeds, and a link watcher for each of the three rule controllers.
    assert_eq!(handles.subscriber_count(), baseline + 8, "page feeds");
    let after_page = requested();
    if after_page != 1 {
        failures.push(format!("result-only feeds asked {} times", after_page - 1));
    }
    drop(page);
    poke();
    if !wait_until("closed page", || handles.subscriber_count() == baseline) {
        failures.push(format!(
            "{} subscribers outlived the closed page",
            handles.subscriber_count() - baseline
        ));
    }

    let (before, held) = (snapshots.load(Ordering::SeqCst), handles.subscriber_count());
    let shared = load(STATE_FEEDS);
    assert_eq!(handles.subscriber_count(), held + 5, "state feeds");
    let asked = requested() - before;
    if asked != 1 {
        failures.push(format!("5 feeds started together asked {asked} times"));
    }
    let before = snapshots.load(Ordering::SeqCst);
    let late = load(LATE_FEED);
    let asked = requested() - before;
    if asked != 1 {
        failures.push(format!("a feed started later asked {asked} times"));
    }
    drop((shared, late));
    poke();
    if !wait_until("closed models", || handles.subscriber_count() == held) {
        failures.push(format!(
            "{} subscribers outlived the closed models",
            handles.subscriber_count() - held
        ));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
