//! Threat feeds over the real Unix WebSocket: the capability is only
//! advertised when the bridge has the service, results go to the asking
//! connection alone, and nothing here touches the network (a fake fetcher
//! stands in for the feed hosts).

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use snitchwatch_bridge::auth::Token;
use snitchwatch_bridge::blocklists::store::BlocklistStore;
use snitchwatch_bridge::blocklists::BlocklistsManager;
use snitchwatch_bridge::profiles::store::ProfileStore;
use snitchwatch_bridge::profiles::ProfilesManager;
use snitchwatch_bridge::threat_feeds::fetch::ThreatFeedFetch;
use snitchwatch_bridge::threat_feeds::service::ThreatFeeds;
use snitchwatch_bridge::ws_messages::{ConnectionRow, ServerMessage, ThreatFeedsOutcome};
use snitchwatch_bridge::ws_server::{WsHandles, WsServer};
use tokio::net::UnixStream;
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::{tungstenite::Message, WebSocketStream};

const DEADLINE: Duration = Duration::from_secs(5);
type Socket = WebSocketStream<UnixStream>;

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

fn row(ip: &str) -> ConnectionRow {
    ConnectionRow {
        id: "r".into(),
        process: "curl".into(),
        process_path: Some("/usr/bin/curl".into()),
        dst_host: "c2.example".into(),
        dst_ip: ip.into(),
        dst_port: 443,
        protocol: "tcp".into(),
        src_ip: None,
        src_port: None,
        direction: "outgoing".into(),
        action: Some("allow".into()),
        bytes_sent: 0,
        bytes_received: 0,
        started_at_ms: 1,
        matched_rule: None,
        auto_answer: None,
        answer_deadline_ms: None,
        deferred: false,
        decided_by_default: false,
    }
}

struct Bridge {
    path: std::path::PathBuf,
    token: Token,
    broadcast: broadcast::Sender<ServerMessage>,
    _dir: tempfile::TempDir,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
    _inbound: mpsc::Receiver<snitchwatch_bridge::ws_messages::ClientMessage>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn boot(service: Option<Arc<ThreatFeeds>>) -> Bridge {
    let dir = tempfile::Builder::new()
        .prefix("tf-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .unwrap();
    let path = dir.path().join("b.sock");
    let token = Token::generate();
    let (inbound, inbound_rx) = mpsc::channel(8);
    let (broadcast, _) = broadcast::channel(8);
    let handles = WsHandles {
        broadcast: broadcast.clone(),
        presence: Default::default(),
        inbound,
        blocklists: Arc::new(BlocklistsManager::new(Arc::new(
            BlocklistStore::open_in_memory().unwrap(),
        ))),
        profiles: Arc::new(ProfilesManager::new(Arc::new(
            ProfileStore::open_in_memory().unwrap(),
        ))),
        daemon_version: Default::default(),
    };
    let server = WsServer::new(path.clone(), token.clone(), handles).with_threat_feeds(service);
    let listener = server.bind().await.unwrap();
    let task = tokio::spawn(server.serve(listener));
    Bridge {
        path,
        token,
        broadcast,
        _dir: dir,
        task,
        _inbound: inbound_rx,
    }
}

async fn next_json(socket: &mut Socket) -> Value {
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Message::Text(text) = socket.next().await.unwrap().unwrap() {
                return serde_json::from_str::<Value>(&text).unwrap();
            }
        }
    })
    .await
    .expect("the bridge sent nothing")
}

/// Connects and returns the socket and the acknowledged capabilities.
async fn connect(bridge: &Bridge) -> (Socket, Vec<String>) {
    let transport = UnixStream::connect(&bridge.path).await.unwrap();
    let (mut socket, _) = tokio_tungstenite::client_async("ws://localhost/stream", transport)
        .await
        .unwrap();
    socket
        .send(Message::Text(bridge.token.as_str().into()))
        .await
        .unwrap();
    let ack = next_json(&mut socket).await;
    assert_eq!(ack["action"], "authenticated");
    let caps = ack["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect();
    (socket, caps)
}

/// Sends a request and returns the first `threatFeedsResult` that follows.
async fn ask(socket: &mut Socket, request: Value) -> Value {
    socket
        .send(Message::Text(request.to_string()))
        .await
        .unwrap();
    loop {
        let value = next_json(socket).await;
        if value["action"] == "threatFeedsResult" {
            return value;
        }
    }
}

#[tokio::test]
async fn a_bridge_without_the_service_neither_advertises_nor_pretends() {
    let bridge = boot(None).await;
    let (mut socket, caps) = connect(&bridge).await;
    assert!(!caps.iter().any(|c| c == "threatFeedsV1"), "{caps:?}");
    assert!(
        !caps.iter().any(|c| c == "threatFeedsConsentV2"),
        "{caps:?}"
    );
    let answer = ask(
        &mut socket,
        json!({"action":"threatFeedsStatus","requestId":"s1"}),
    )
    .await;
    assert_eq!(
        (answer["requestId"].as_str(), answer["outcome"].as_str()),
        (Some("s1"), Some("unavailable"))
    );
}

#[tokio::test]
async fn enable_status_and_findings_round_trip_to_the_asker_only() {
    let service = ThreatFeeds::new(Arc::new(Fake), None);
    let bridge = boot(Some(service.clone())).await;
    let (mut first, caps) = connect(&bridge).await;
    assert!(caps.iter().any(|c| c == "threatFeedsV1"), "{caps:?}");
    assert!(caps.iter().any(|c| c == "threatFeedsConsentV2"), "{caps:?}");
    let (mut second, _) = connect(&bridge).await;

    let off = ask(
        &mut first,
        json!({"action":"threatFeedsStatus","requestId":"a1"}),
    )
    .await;
    assert_eq!(off["outcome"], "status");
    assert_eq!(off["status"]["enabled"], false);
    assert_eq!(off["status"]["feeds"].as_array().unwrap().len(), 3);
    assert!(off["status"]["feeds"][0]["url"]
        .as_str()
        .unwrap()
        .starts_with("https://"));

    // The status names the list a consent binds to; a digest of another list
    // is refused with the list to show, and enables nothing.
    let digest = off["status"]["feedsDigest"].as_str().unwrap().to_owned();
    assert_eq!(digest.len(), 64, "{off}");
    assert_eq!(off["status"]["reconsentRequired"], false);
    assert_eq!(off["status"]["maxListAgeSecs"], 3 * 24 * 3600);
    let stale = ask(
        &mut first,
        json!({"action":"threatFeedsEnable","requestId":"a1b","consentTextId":"threat-feeds-v1",
               "feedsDigest":"0".repeat(64)}),
    )
    .await;
    assert_eq!(stale["outcome"], "consentStale", "{stale}");
    assert_eq!(stale["status"]["enabled"], false);
    assert_eq!(stale["status"]["feedsDigest"], digest.as_str());
    assert!(!service.is_enabled());

    let on = ask(
        &mut first,
        json!({"action":"threatFeedsEnable","requestId":"a2","consentTextId":"threat-feeds-v1",
               "feedsDigest": digest}),
    )
    .await;
    assert_eq!(on["status"]["enabled"], true);

    // The bridge's own refresh and its connection hook, driven by hand.
    service.tick().await;
    service.observe(&row("203.0.113.77"));
    service.observe(&row("93.184.216.34"));

    let found = ask(
        &mut first,
        json!({"action":"threatFeedsFindings","requestId":"a3"}),
    )
    .await;
    assert_eq!(found["outcome"], "findings");
    assert_eq!(found["cap"], 200);
    let findings = found["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["matchedEntry"], "203.0.113.77");
    assert_eq!(findings[0]["feedName"], "abuse.ch Feodo Tracker");
    assert_eq!(findings[0]["connection"]["dstPort"], 443);
    let feeds = found["status"]["feeds"].as_array().unwrap();
    assert_eq!(feeds[0]["entries"], 1);
    assert!(feeds[1]["lastError"].is_string());

    // The other connection saw none of that: its first result is its own.
    let own = ask(
        &mut second,
        json!({"action":"threatFeedsStatus","requestId":"b1"}),
    )
    .await;
    assert_eq!(own["requestId"], "b1");

    let off = ask(
        &mut first,
        json!({"action":"threatFeedsDisable","requestId":"a4"}),
    )
    .await;
    assert_eq!(off["status"]["enabled"], false);
    let gone = ask(
        &mut first,
        json!({"action":"threatFeedsFindings","requestId":"a5"}),
    )
    .await;
    assert_eq!(gone["findings"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn malformed_requests_get_an_invalid_request_answer_and_change_nothing() {
    let service = ThreatFeeds::new(Arc::new(Fake), None);
    let bridge = boot(Some(service.clone())).await;
    let (mut socket, _) = connect(&bridge).await;
    for request in [
        json!({"action":"threatFeedsEnable","requestId":"m1","consentTextId":"wrong"}),
        json!({"action":"threatFeedsEnable","requestId":"m1","consentTextId":"threat-feeds-v1","url":"https://evil.example/"}),
        json!({"action":"threatFeedsEnable","requestId":"m1","consentTextId":"threat-feeds-v1","feedsDigest":"not-a-digest"}),
        json!({"action":"threatFeedsStatus","requestId":"m1","extra":true}),
    ] {
        let answer = ask(&mut socket, request).await;
        assert_eq!(answer["requestId"], "m1");
        assert_eq!(answer["outcome"], "invalidRequest");
    }
    assert!(!service.is_enabled());
}

#[tokio::test]
async fn a_result_pushed_onto_the_broadcast_never_reaches_a_client() {
    let service = ThreatFeeds::new(Arc::new(Fake), None);
    let bridge = boot(Some(service)).await;
    let (mut socket, _) = connect(&bridge).await;
    // Answered, so this connection is subscribed to the broadcast by now.
    ask(
        &mut socket,
        json!({"action":"threatFeedsStatus","requestId":"warm"}),
    )
    .await;
    bridge
        .broadcast
        .send(ServerMessage::ThreatFeedsResult {
            request_id: "leak".into(),
            outcome: ThreatFeedsOutcome::Failed,
        })
        .unwrap();
    let answer = ask(
        &mut socket,
        json!({"action":"threatFeedsStatus","requestId":"real"}),
    )
    .await;
    assert_eq!(answer["requestId"], "real");
}
