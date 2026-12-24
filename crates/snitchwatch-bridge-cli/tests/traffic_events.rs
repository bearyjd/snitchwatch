//! The daemon reports no byte counts, so the bridge sends GUIs no
//! `trafficEvents`: they could only be zeros, one for every connection row.

mod count_hint_support;

use std::time::Duration;

use count_hint_support::{start, WAIT};
use futures_util::{SinkExt, Stream, StreamExt};
use mock_opensnitchd::MockOpensnitchd;
use snitchwatch_bridge::ws_messages::{ClientMessage, ServerMessage};
use snitchwatch_proto::protocol::{Connection, Event, Rule, Statistics};
use tokio::net::UnixStream;
use tokio::time::{timeout_at, Instant};
use tokio_tungstenite::tungstenite::{Error, Message};

/// How long after the rows a GUI is watched for anything about them.
const AFTER_ROWS: Duration = Duration::from_secs(2);

fn event(n: u32) -> Event {
    Event {
        connection: Some(Connection {
            process_path: "/usr/bin/curl".into(),
            dst_host: format!("h{n}.example"),
            dst_port: 443,
            protocol: "tcp".into(),
            ..Default::default()
        }),
        rule: Some(Rule {
            name: "r".into(),
            action: "allow".into(),
            ..Default::default()
        }),
        unixnano: i64::from(n) * 1_000_000_000,
        ..Default::default()
    }
}

/// Everything sent up to the connection rows and for [`AFTER_ROWS`] after
/// them: how many rows, and how many `trafficEvents` frames, empty ones
/// included. Only the time running out ends the watch.
async fn rows_and_traffic<S>(gui: &mut S) -> (usize, usize)
where
    S: Stream<Item = Result<Message, Error>> + Unpin,
{
    let (mut rows, mut traffic) = (0, 0);
    let mut deadline = Instant::now() + WAIT;
    while let Ok(next) = timeout_at(deadline, gui.next()).await {
        let frame = next.expect("the socket ended early").unwrap();
        assert!(!frame.is_close(), "the socket closed early");
        let Message::Text(text) = frame else {
            continue;
        };
        match serde_json::from_str::<ServerMessage>(&text) {
            Ok(ServerMessage::InsertConnectionRows { rows: new }) => {
                rows += new.len();
                deadline = Instant::now() + AFTER_ROWS;
            }
            Ok(ServerMessage::TrafficEvents { .. }) => traffic += 1,
            _ => {}
        }
    }
    (rows, traffic)
}

#[tokio::test]
async fn connection_rows_reach_a_gui_without_empty_traffic_events() {
    let (_sockets, bridge) = start().await;
    let transport = UnixStream::connect(&bridge.ws_socket_path).await.unwrap();
    let (mut gui, _) = tokio_tungstenite::client_async("ws://localhost/stream", transport)
        .await
        .unwrap();
    gui.send(Message::Text(bridge.ws_token.as_str().into()))
        .await
        .unwrap();
    let ack = gui.next().await.unwrap().unwrap();
    assert!(ack.to_string().contains("authenticated"));

    let mut daemon = MockOpensnitchd::connect_unix(bridge.grpc_endpoint.unix_path().unwrap())
        .await
        .unwrap();
    daemon
        .ping_with_stats(
            1,
            Statistics {
                events: (1..=3).map(event).collect(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let live = rows_and_traffic(&mut gui).await;
    assert_eq!(live, (3, 0), "(rows, traffic events) for new connections");

    let ask = serde_json::to_string(&ClientMessage::RequestSnapshot).unwrap();
    gui.send(Message::Text(ask)).await.unwrap();
    let snapshot = rows_and_traffic(&mut gui).await;
    assert_eq!(snapshot, (3, 0), "(rows, traffic events) for a snapshot");
    bridge.shutdown();
}
