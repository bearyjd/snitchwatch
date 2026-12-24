use super::admission::{MAX_UNAUTHENTICATED, MAX_UNAUTHENTICATED_PER_USER};
use super::tests::{connect, default_handles};
use super::*;
use futures_util::{SinkExt, StreamExt};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::UnixStream;
use tokio_tungstenite::tungstenite::Message as TMessage;

type Client = tokio_tungstenite::WebSocketStream<UnixStream>;

/// The handshake limit the tests that wait for it use. Real time: Tokio's
/// paused clock moves on while socket data is still on its way.
const SHORT: Duration = Duration::from_secs(2);
/// Only reached when a test fails, so it can be generous to a busy machine.
const LONG: Duration = Duration::from_secs(60);

struct Server {
    path: PathBuf,
    token: Token,
    broadcast: broadcast::Sender<ServerMessage>,
    _dir: tempfile::TempDir,
}

async fn start(handshake_timeout: Duration) -> Server {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bridge.sock");
    let handles = default_handles();
    let broadcast = handles.broadcast.clone();
    let token = Token::generate();
    let mut server = WsServer::new(path.clone(), token.clone(), handles);
    server.handshake_timeout = handshake_timeout;
    let listener = server.bind().await.unwrap();
    tokio::spawn(server.serve(listener));
    Server {
        path,
        token,
        broadcast,
        _dir: dir,
    }
}

async fn authenticate(server: &Server) -> Client {
    let mut client = connect(&server.path).await;
    client
        .send(TMessage::Text(server.token.as_str().into()))
        .await
        .unwrap();
    let ack = client.next().await.unwrap().unwrap();
    assert!(matches!(ack, TMessage::Text(ref text) if text.contains("authenticated")));
    client
}

#[tokio::test]
async fn a_connection_that_never_upgrades_is_closed() {
    let server = start(SHORT).await;
    let mut silent = UnixStream::connect(&server.path).await.unwrap();
    let read = tokio::time::timeout(LONG, silent.read(&mut [0; 16])).await;
    assert_eq!(read.expect("still open").unwrap_or(0), 0);
}

#[tokio::test]
async fn an_upgraded_connection_that_sends_no_token_is_closed() {
    let server = start(SHORT).await;
    let mut silent = connect(&server.path).await;
    let ended = async {
        loop {
            match silent.next().await {
                Some(Ok(TMessage::Ping(_))) => {}
                Some(Ok(TMessage::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(other)) => panic!("answered without a token: {other:?}"),
            }
        }
    };
    tokio::time::timeout(LONG, ended).await.expect("still open");
}

#[tokio::test]
async fn an_authenticated_session_has_no_time_limit() {
    let server = start(SHORT).await;
    let mut client = authenticate(&server).await;
    tokio::time::sleep(SHORT * 2).await;
    server
        .broadcast
        .send(ServerMessage::ClearConnectionRows)
        .unwrap();
    let marker = serde_json::to_string(&ServerMessage::ClearConnectionRows).unwrap();
    let delivered = async {
        loop {
            match client.next().await {
                Some(Ok(TMessage::Text(text))) if text == marker => break,
                Some(Ok(_)) => {}
                other => panic!("session ended: {other:?}"),
            }
        }
    };
    tokio::time::timeout(LONG, delivered).await.unwrap();
}

#[tokio::test]
async fn one_user_can_only_have_so_many_connections_waiting() {
    let server = start(LONG * 10).await;
    let mut silent = Vec::new();
    for _ in 0..MAX_UNAUTHENTICATED_PER_USER {
        silent.push(UnixStream::connect(&server.path).await.unwrap());
    }
    // None of those runs out of time here, so only the limit closes this one.
    let mut extra = UnixStream::connect(&server.path).await.unwrap();
    let read = tokio::time::timeout(LONG, extra.read(&mut [0; 16])).await;
    assert_eq!(read.expect("still open").unwrap_or(0), 0);

    drop(silent);
    let retried = async {
        loop {
            let stream = UnixStream::connect(&server.path).await.unwrap();
            if tokio_tungstenite::client_async("ws://localhost/stream", stream)
                .await
                .is_ok()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(LONG, retried)
        .await
        .expect("the slots were never freed");
}

#[tokio::test]
async fn no_user_can_take_every_slot_and_all_together_have_a_limit() {
    let slots = WaitingSlots::new();
    let mut held = Vec::new();
    for user in [Some(1000), None] {
        for _ in 0..MAX_UNAUTHENTICATED_PER_USER {
            let free = slots.free().await.unwrap();
            held.push(slots.take(free, user).expect("within the limit"));
        }
        if held.len() < MAX_UNAUTHENTICATED {
            let free = slots.free().await.unwrap();
            assert!(slots.take(free, user).is_none(), "{user:?}");
        }
    }
    let full = tokio::time::timeout(Duration::from_millis(50), slots.free()).await;
    assert!(full.is_err(), "more than the total were let in");
    // Authenticating frees the slot even while its connection lives on.
    held[0].release();
    let free = slots.free().await.unwrap();
    assert!(slots.take(free, Some(1000)).is_some());
}

#[tokio::test]
async fn authenticated_sessions_do_not_use_the_waiting_slots() {
    // No slot frees by running out of time here, so a session that kept its
    // own would leave the last client waiting.
    let server = start(LONG * 10).await;
    let mut sessions = Vec::new();
    for _ in 0..=MAX_UNAUTHENTICATED {
        let session = tokio::time::timeout(LONG, authenticate(&server));
        sessions.push(session.await.expect("no slot was free"));
    }
}

#[test]
fn only_passing_accept_errors_are_retried() {
    for code in [
        libc::EMFILE,
        libc::ENFILE,
        libc::ENOBUFS,
        libc::ENOMEM,
        libc::ECONNABORTED,
        libc::EINTR,
    ] {
        assert!(accept_error_passes(&std::io::Error::from_raw_os_error(
            code
        )));
    }
    for code in [libc::EBADF, libc::EINVAL, libc::ENOTSOCK] {
        assert!(!accept_error_passes(&std::io::Error::from_raw_os_error(
            code
        )));
    }
}
