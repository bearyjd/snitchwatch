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
const SHORT: Duration = Duration::from_millis(300);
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
    let ended = async { while let Some(Ok(TMessage::Ping(_))) = silent.next().await {} };
    tokio::time::timeout(LONG, ended).await.expect("still open");
}

#[tokio::test]
async fn an_authenticated_session_has_no_time_limit() {
    let server = start(SHORT).await;
    let mut client = authenticate(&server).await;
    tokio::time::sleep(SHORT * 4).await;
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
async fn waiting_connections_are_limited_and_only_delay_a_client() {
    let server = start(SHORT).await;
    let started = std::time::Instant::now();
    let mut silent = Vec::new();
    for _ in 0..MAX_UNAUTHENTICATED {
        silent.push(UnixStream::connect(&server.path).await.unwrap());
    }
    tokio::time::timeout(LONG, authenticate(&server))
        .await
        .expect("the client never got in");
    // It had to wait until a silent connection ran out of time.
    assert!(started.elapsed() >= SHORT);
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
