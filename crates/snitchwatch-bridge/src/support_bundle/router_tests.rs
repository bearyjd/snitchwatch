use std::sync::Condvar;

use super::*;
use crate::ws_messages::ReplyTo;
use tokio::sync::mpsc;

type Started = mpsc::UnboundedReceiver<()>;

struct Gate(Arc<(Mutex<bool>, Condvar)>);

impl Drop for Gate {
    fn drop(&mut self) {
        let (open, changed) = &*self.0;
        *open.lock().unwrap() = true;
        changed.notify_all();
    }
}

fn gated_router() -> (SupportBundleRouter, Gate, Started) {
    let gate = Gate(Arc::default());
    let closure_gate = gate.0.clone();
    let (entered, started) = mpsc::unbounded_channel();
    let router = SupportBundleRouter::new(None, move |_| {
        let (open, changed) = &*closure_gate;
        let _ = entered.send(());
        let _released = changed
            .wait_timeout_while(open.lock().unwrap(), Duration::from_secs(10), |open| !*open)
            .unwrap();
        Ok(serde_json::json!({"bridge":{}}))
    });
    (router, gate, started)
}

fn connection() -> (ReplyTo, mpsc::Receiver<ServerMessage>) {
    let (tx, rx) = mpsc::channel(8);
    (ReplyTo::new(tx), rx)
}

fn request(router: &SupportBundleRouter, reply: &ReplyTo, uid: Option<u32>, id: &str) {
    assert!(router
        .try_route(
            ClientMessage::SupportBundle {
                request_id: id.into(),
                sender_uid: uid,
                reply: Some(reply.clone()),
            },
            &Corr::local()
        )
        .is_none());
}

async fn receive(rx: &mut mpsc::Receiver<ServerMessage>, id: &str) -> Outcome {
    let message = rx.recv().await.unwrap();
    let ServerMessage::SupportBundle {
        request_id,
        outcome,
    } = message
    else {
        panic!("unexpected support bundle frame: {message:?}");
    };
    assert_eq!(request_id, id);
    outcome
}

#[tokio::test]
async fn independent_connection_and_uid_admission_with_shared_unknown_bucket() {
    let (router, gate, mut starts) = gated_router();
    let (a, mut rx_a) = connection();
    let (b, mut rx_b) = connection();
    let (c, mut rx_c) = connection();
    let (d, mut rx_d) = connection();
    let (unknown1, mut rx_unknown1) = connection();
    let (unknown2, mut rx_unknown2) = connection();
    let (unknown3, mut rx_unknown3) = connection();
    request(&router, &a, Some(10), "a");
    request(&router, &b, Some(10), "b");
    request(&router, &a, Some(11), "same-connection");
    request(&router, &c, Some(10), "same-uid");
    request(&router, &d, Some(11), "other-uid");
    request(&router, &unknown1, None, "unknown-1");
    request(&router, &unknown2, None, "unknown-2");
    request(&router, &unknown3, None, "unknown-3");
    assert!(matches!(
        receive(&mut rx_a, "same-connection").await,
        Outcome::Busy
    ));
    assert!(matches!(
        receive(&mut rx_c, "same-uid").await,
        Outcome::Busy
    ));
    assert!(matches!(
        receive(&mut rx_unknown3, "unknown-3").await,
        Outcome::Busy
    ));
    for _ in 0..5 {
        tokio::time::timeout(Duration::from_secs(2), starts.recv())
            .await
            .unwrap()
            .unwrap();
    }
    drop(gate);
    for (rx, id) in [
        (&mut rx_a, "a"),
        (&mut rx_b, "b"),
        (&mut rx_d, "other-uid"),
        (&mut rx_unknown1, "unknown-1"),
        (&mut rx_unknown2, "unknown-2"),
    ] {
        assert!(matches!(receive(rx, id).await, Outcome::Section { .. }));
    }
    assert!(rx_c.try_recv().is_err() && rx_unknown3.try_recv().is_err());
    assert!(router.uids.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn timeout_keeps_both_slots_until_blocking_builder_releases_them() {
    let (router, gate, mut starts) = gated_router();
    let (a, mut rx_a) = connection();
    let (b, mut rx_b) = connection();
    let (c, mut rx_c) = connection();
    request(&router, &a, Some(10), "first");
    request(&router, &b, Some(10), "second");
    starts.recv().await.unwrap();
    starts.recv().await.unwrap();
    tokio::time::advance(TIMEOUT).await;
    assert!(matches!(
        receive(&mut rx_a, "first").await,
        Outcome::Unavailable
    ));
    assert!(matches!(
        receive(&mut rx_b, "second").await,
        Outcome::Unavailable
    ));
    request(&router, &a, Some(11), "connection-still-busy");
    request(&router, &c, Some(10), "uid-still-busy");
    assert!(matches!(
        receive(&mut rx_a, "connection-still-busy").await,
        Outcome::Busy
    ));
    assert!(matches!(
        receive(&mut rx_c, "uid-still-busy").await,
        Outcome::Busy
    ));
    drop(gate);
    tokio::task::spawn_blocking({
        let uids = router.uids.clone();
        move || {
            for _ in 0..200 {
                if uids.lock().unwrap().is_empty() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("still holding admission after the worker ended");
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn full_reply_channel_drops_request_without_starting_work() {
    let (router, _gate, mut starts) = gated_router();
    let (tx, mut rx) = mpsc::channel(1);
    let reply = ReplyTo::new(tx);
    assert!(reply.try_send(ServerMessage::SupportBundle {
        request_id: "existing".into(),
        outcome: Outcome::Busy
    }));
    request(&router, &reply, Some(10), "dropped");
    assert!(matches!(receive(&mut rx, "existing").await, Outcome::Busy));
    assert!(starts.try_recv().is_err());
    assert!(router.uids.lock().unwrap().is_empty());
}
