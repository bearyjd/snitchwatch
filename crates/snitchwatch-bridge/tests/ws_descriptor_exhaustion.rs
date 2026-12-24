//! Alone in its test binary: `setrlimit` applies to the whole process.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use snitchwatch_bridge::blocklists::{store::BlocklistStore, BlocklistsManager};
use tokio::net::UnixStream;
use tokio_tungstenite::tungstenite::Message;

/// Low enough that descriptors run out before the limit on waiting clients.
const LOW_LIMIT: libc::rlim_t = 64;

fn set_soft_limit(soft: libc::rlim_t) -> libc::rlim_t {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is a valid rlimit for both calls.
    unsafe {
        assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit), 0);
        let before = limit.rlim_cur;
        limit.rlim_cur = soft;
        assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &limit), 0);
        before
    }
}

#[tokio::test]
async fn the_gui_server_outlives_running_out_of_descriptors() {
    let dir = tempfile::tempdir().unwrap();
    let manager = Arc::new(BlocklistsManager::new(Arc::new(
        BlocklistStore::open_in_memory().unwrap(),
    )));
    let (path, token, server) = snitchwatch_bridge::ws_server::serve_with_blocklists(
        dir.path().join("bridge.sock"),
        manager,
    )
    .await
    .unwrap();

    let before = set_soft_limit(LOW_LIMIT);
    let mut held = Vec::new();
    while let Ok(stream) = UnixStream::connect(&path).await {
        held.push(stream);
        assert!(held.len() < 1000, "descriptors never ran out");
        tokio::task::yield_now().await;
    }
    // The table is full and connections wait in the queue: accept fails now.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!server.is_finished(), "the GUI server stopped");
    drop(held);
    set_soft_limit(before);

    let handshake = async {
        let stream = UnixStream::connect(&path).await.unwrap();
        let (mut client, _) = tokio_tungstenite::client_async("ws://localhost/stream", stream)
            .await
            .unwrap();
        client
            .send(Message::Text(token.as_str().to_string()))
            .await
            .unwrap();
        client.next().await.unwrap().unwrap()
    };
    let ack = tokio::time::timeout(Duration::from_secs(10), handshake)
        .await
        .expect("no answer after the descriptors came back");
    assert!(matches!(ack, Message::Text(text) if text.contains("authenticated")));
}
