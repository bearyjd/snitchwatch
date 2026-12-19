//! A whole bridge with the threat feeds: opt-in, off by default, refreshed
//! through the injected fetcher (never the network), the choice kept across a
//! restart, and no capability on a bridge that has nowhere to keep it.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use snitchwatch_bridge::threat_feeds::fetch::ThreatFeedFetch;
use snitchwatch_bridge_cli::{run_with_options, BridgeConfig, RunOptions, RunningBridge, Storage};
use tokio::{net::UnixStream, time::timeout};
use tokio_tungstenite::{client_async, tungstenite::Message, WebSocketStream};

const WAIT: Duration = Duration::from_secs(10);
type Client = WebSocketStream<UnixStream>;

struct Fake;

#[async_trait::async_trait]
impl ThreatFeedFetch for Fake {
    async fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        if url.contains("feodotracker") {
            Ok(b"# Feodo\n203.0.113.77\n".to_vec())
        } else {
            Err("Couldn't download the list".to_owned())
        }
    }
}

async fn start(dir: &std::path::Path, state: Option<&std::path::Path>) -> RunningBridge {
    let storage = match state {
        Some(state) => Storage::Persistent(state.to_path_buf()),
        None => RunOptions::in_process().storage,
    };
    run_with_options(
        BridgeConfig::user_unix_for_tests(dir),
        RunOptions {
            storage,
            threat_feed_fetcher: Some(Arc::new(Fake)),
            ..RunOptions::in_process()
        },
    )
    .await
    .unwrap()
}

async fn connect(bridge: &RunningBridge) -> (Client, bool) {
    timeout(WAIT, async {
        let transport = UnixStream::connect(&bridge.ws_socket_path).await.unwrap();
        let (mut client, _) = client_async("ws://localhost/stream", transport)
            .await
            .unwrap();
        client
            .send(Message::Text(bridge.ws_token.as_str().into()))
            .await
            .unwrap();
        let ack = client.next().await.unwrap().unwrap().into_text().unwrap();
        let ack: Value = serde_json::from_str(&ack).unwrap();
        assert_eq!(ack["action"], "authenticated");
        let caps = ack["capabilities"].as_array().unwrap();
        let has = caps.iter().any(|value| value == "threatFeedsV1");
        (client, has)
    })
    .await
    .expect("WebSocket authentication timed out")
}

async fn ask(client: &mut Client, request: Value) -> Value {
    timeout(WAIT, async {
        client
            .send(Message::Text(request.to_string()))
            .await
            .unwrap();
        while let Some(message) = client.next().await {
            let Message::Text(text) = message.unwrap() else {
                continue;
            };
            let reply: Value = serde_json::from_str(&text).unwrap();
            if reply["action"] == "threatFeedsResult" {
                return reply;
            }
        }
        panic!("connection closed");
    })
    .await
    .expect("no threat feeds reply")
}

#[tokio::test]
async fn off_until_enabled_then_refreshes_and_keeps_the_choice_across_a_restart() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let first_dir = temp.path().join("a");
    std::fs::create_dir(&first_dir).unwrap();
    let bridge = start(&first_dir, Some(&state)).await;
    let (mut client, advertised) = connect(&bridge).await;
    assert!(
        advertised,
        "a bridge with a state folder offers threat feeds"
    );

    let off = ask(
        &mut client,
        json!({"action":"threatFeedsStatus","requestId":"1"}),
    )
    .await;
    assert_eq!(off["status"]["enabled"], false, "off by default: {off}");
    assert_eq!(off["status"]["persistent"], true);
    assert!(
        off["status"]["feeds"]
            .as_array()
            .unwrap()
            .iter()
            .all(|feed| feed["lastAttemptMs"].is_null()),
        "nothing was fetched before the owner said yes: {off}"
    );

    let on = ask(
        &mut client,
        json!({"action":"threatFeedsEnable","requestId":"2","consentTextId":"threat-feeds-v1"}),
    )
    .await;
    assert_eq!(on["status"]["enabled"], true);

    // The bridge's own loop fetches through the injected fetcher.
    let status = timeout(WAIT, async {
        let mut n = 0;
        loop {
            n += 1;
            let reply = ask(
                &mut client,
                json!({"action":"threatFeedsStatus","requestId":format!("p{n}")}),
            )
            .await;
            // Feeds are fetched in order: the last one tried means all were.
            if reply["status"]["feeds"][2]["lastAttemptMs"].is_u64() {
                return reply;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the refresh loop never loaded the list");
    assert!(status["status"]["feeds"][1]["lastError"].is_string());
    drop(client);
    bridge.shutdown();

    // A restart keeps the choice and the list, with no new consent.
    let second_dir = temp.path().join("b");
    std::fs::create_dir(&second_dir).unwrap();
    let bridge = start(&second_dir, Some(&state)).await;
    let (mut client, _) = connect(&bridge).await;
    let again = ask(
        &mut client,
        json!({"action":"threatFeedsStatus","requestId":"3"}),
    )
    .await;
    assert_eq!(again["status"]["enabled"], true, "{again}");
    assert_eq!(again["status"]["feeds"][0]["entries"], 1, "{again}");

    let off = ask(
        &mut client,
        json!({"action":"threatFeedsDisable","requestId":"4"}),
    )
    .await;
    assert_eq!(off["status"]["enabled"], false);
    bridge.shutdown();
}

#[tokio::test]
async fn a_bridge_with_no_state_folder_does_not_offer_threat_feeds() {
    let temp = tempfile::tempdir().unwrap();
    let bridge = start(temp.path(), None).await;
    let (mut client, advertised) = connect(&bridge).await;
    assert!(!advertised);
    let reply = ask(
        &mut client,
        json!({"action":"threatFeedsStatus","requestId":"1"}),
    )
    .await;
    assert_eq!(reply["outcome"], "unavailable");
    bridge.shutdown();
}
