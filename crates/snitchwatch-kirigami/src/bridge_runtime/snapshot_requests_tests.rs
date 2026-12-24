//! Feeds that subscribe (or lag) close together share one `RequestSnapshot`,
//! and none is left without one.

use super::*;
use crate::bridge_dispatch::{interests_rules, spawn_feed};

/// Handles over a live session with room for `queue` client messages.
fn rig(queue: usize, broadcast: usize) -> (BridgeHandles, mpsc::Receiver<QueuedClientMessage>) {
    let connection = Arc::new(Mutex::new(ConnectionState::default()));
    mark_connected(&connection, false);
    let (broadcast_tx, _) = broadcast::channel(broadcast);
    let (inbound_tx, inbound_rx) = mpsc::channel(queue);
    let handles = BridgeHandles {
        broadcast_tx,
        inbound_tx,
        runtime: Handle::current(),
        connection,
        held_back: HeldBackNotices::default(),
    };
    (handles, inbound_rx)
}

fn feed(handles: &BridgeHandles) {
    spawn_feed(handles, "test", interests_rules, |_, _, _| {});
}

async fn after(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// The snapshot requests queued so far.
fn requests(inbound: &mut mpsc::Receiver<QueuedClientMessage>) -> usize {
    std::iter::from_fn(|| inbound.try_recv().ok())
        .filter(|queued| queued.message == ClientMessage::RequestSnapshot)
        .count()
}

#[tokio::test(start_paused = true)]
async fn feeds_started_together_share_one_request_sent_after_the_last() {
    let (handles, mut inbound) = rig(64, 16);
    for _ in 0..5 {
        feed(&handles);
        after(10).await;
    }
    assert_eq!(requests(&mut inbound), 0, "sent before the last subscribe");
    // The last feed waits well under 200 ms.
    after(150).await;
    assert_eq!(requests(&mut inbound), 1);
    after(1_000).await;
    assert_eq!(requests(&mut inbound), 0);
}

#[tokio::test(start_paused = true)]
async fn a_feed_started_later_sends_its_own_request() {
    let (handles, mut inbound) = rig(64, 16);
    feed(&handles);
    after(500).await;
    assert_eq!(requests(&mut inbound), 1);
    feed(&handles);
    after(150).await;
    assert_eq!(requests(&mut inbound), 1);
}

#[tokio::test(start_paused = true)]
async fn a_request_that_cannot_be_sent_is_retried_once_for_all_feeds() {
    // Disconnected.
    let (handles, mut inbound) = rig(64, 16);
    handles.connection.lock().unwrap().connected = false;
    for _ in 0..3 {
        feed(&handles);
    }
    after(1_000).await;
    assert_eq!(requests(&mut inbound), 0);
    mark_connected(&handles.connection, false);
    after(150).await;
    assert_eq!(requests(&mut inbound), 1);
    after(1_000).await;
    assert_eq!(requests(&mut inbound), 0);

    // Full.
    let (handles, mut inbound) = rig(1, 16);
    handles
        .try_send(ClientMessage::DeactivateProfile { sender_uid: None })
        .unwrap();
    for _ in 0..3 {
        feed(&handles);
    }
    after(1_000).await;
    assert_eq!(requests(&mut inbound), 0, "only the filler was queued");
    after(150).await;
    assert_eq!(requests(&mut inbound), 1);
    after(1_000).await;
    assert_eq!(requests(&mut inbound), 0);
}

#[tokio::test(start_paused = true)]
async fn lag_after_a_snapshot_requests_one_again_for_all_lagging_feeds() {
    let (handles, mut inbound) = rig(64, 1);
    feed(&handles);
    feed(&handles);
    after(500).await;
    requests(&mut inbound);
    // Past the capacity of one with no await between: both feeds lag.
    for _ in 0..3 {
        let _ = handles.broadcast_tx.send(ReceivedServerMessage {
            connection_id: 1,
            message: ServerMessage::ClearConnectionRows,
        });
    }
    after(150).await;
    assert_eq!(requests(&mut inbound), 1);
}

/// The cap: feeds that keep asking cannot postpone the request for good.
#[tokio::test(start_paused = true)]
async fn a_steady_stream_of_feeds_cannot_postpone_the_request() {
    let (handles, mut inbound) = rig(64, 16);
    for _ in 0..12 {
        feed(&handles);
        after(10).await;
    }
    assert_eq!(requests(&mut inbound), 1, "none sent after 120 ms");
}
