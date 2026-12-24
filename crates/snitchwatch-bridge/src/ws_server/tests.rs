use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio::net::UnixStream;
use tokio_tungstenite::tungstenite::Message as TMessage;

fn socket_path(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("bridge.sock")
}

pub(super) fn default_handles() -> WsHandles {
    let (broadcast_tx, _) = broadcast::channel(16);
    let (inbound_tx, _) = mpsc::channel(16);
    let store = Arc::new(crate::blocklists::store::BlocklistStore::open_in_memory().unwrap());
    let profile_store = Arc::new(crate::profiles::store::ProfileStore::open_in_memory().unwrap());
    WsHandles {
        broadcast: broadcast_tx,
        presence: Default::default(),
        inbound: inbound_tx,
        blocklists: Arc::new(BlocklistsManager::new(store)),
        profiles: Arc::new(crate::profiles::ProfilesManager::new(profile_store)),
        daemon_version: Default::default(),
    }
}

/// A version receiver for the pump tests: no daemon, never a change.
pub(super) fn no_version() -> watch::Receiver<Option<crate::daemon_config::DaemonVersion>> {
    crate::daemon_config::SharedDaemonVersion::default().subscribe()
}

/// Spawn a `WsServer` bound to a fresh Unix socket in `dir`, returning
/// the socket path plus the broadcast sender / inbound receiver so tests
/// can drive and observe it.
pub(super) async fn spawn_server_with_inbound(
    dir: &tempfile::TempDir,
    token: Token,
) -> (
    PathBuf,
    broadcast::Sender<ServerMessage>,
    mpsc::Receiver<Inbound>,
    tokio::task::JoinHandle<()>,
) {
    let (broadcast_tx, _) = broadcast::channel(16);
    let (inbound_tx, inbound_rx) = mpsc::channel(16);
    let store = Arc::new(crate::blocklists::store::BlocklistStore::open_in_memory().unwrap());
    let profile_store = Arc::new(crate::profiles::store::ProfileStore::open_in_memory().unwrap());
    let handles = WsHandles {
        broadcast: broadcast_tx.clone(),
        presence: Default::default(),
        inbound: inbound_tx,
        blocklists: Arc::new(BlocklistsManager::new(store)),
        profiles: Arc::new(crate::profiles::ProfilesManager::new(profile_store)),
        daemon_version: Default::default(),
    };

    let path = socket_path(dir);
    let server = WsServer::new(path.clone(), token, handles);
    let listener = server.bind().await.expect("bind should succeed");
    let join = tokio::spawn(async move {
        let _ = server.serve(listener).await;
    });
    (path, broadcast_tx, inbound_rx, join)
}

pub(super) async fn connect(path: &PathBuf) -> tokio_tungstenite::WebSocketStream<UnixStream> {
    // Retry briefly: the listener may not have finished binding yet
    // since `spawn_server` returns as soon as the spawn is scheduled.
    let mut last_err = None;
    for _ in 0..50 {
        match UnixStream::connect(path).await {
            Ok(stream) => {
                let (ws, _resp) = tokio_tungstenite::client_async("ws://localhost/stream", stream)
                    .await
                    .expect("ws handshake should succeed");
                return ws;
            }
            Err(e) => {
                last_err = Some(e);
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }
    }
    panic!("failed to connect to unix socket: {last_err:?}");
}

#[tokio::test]
async fn only_acknowledged_authenticated_clients_establish_presence() {
    let dir = tempfile::tempdir().unwrap();
    let handles = default_handles();
    let presence = handles.presence.clone();
    let token = Token::generate();
    let path = socket_path(&dir);
    let server = WsServer::new(path.clone(), token.clone(), handles);
    let listener = server.bind().await.unwrap();
    let server = tokio::spawn(server.serve(listener));
    let mut stalled = connect(&path).await;
    assert!(presence.admit().is_none());
    let mut invalid = connect(&path).await;
    invalid
        .send(TMessage::Text("invalid-token".into()))
        .await
        .unwrap();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), invalid.next())
        .await
        .unwrap();
    assert!(presence.admit().is_none());
    let mut first = connect(&path).await;
    first
        .send(TMessage::Text(token.as_str().into()))
        .await
        .unwrap();
    let ack = first.next().await.unwrap().unwrap();
    assert!(matches!(ack, TMessage::Text(ref text) if text.contains("authenticated")));
    let mut second = connect(&path).await;
    second
        .send(TMessage::Text(token.as_str().into()))
        .await
        .unwrap();
    let _ = second.next().await.unwrap().unwrap();
    let mut admitted = presence.admit().unwrap();
    first.close(None).await.unwrap();
    // Second authenticated client keeps the request admitted; stalled
    // and invalid transports must not affect this count.
    tokio::task::yield_now().await;
    assert!(admitted.while_current(|| ()).is_some());
    second.close(None).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), admitted.lost())
        .await
        .unwrap();
    assert!(presence.admit().is_none());
    stalled.close(None).await.unwrap();
    server.abort();
}

#[tokio::test]
async fn outbound_failure_releases_presence_with_stalled_inbound() {
    let handles = default_handles();
    let presence = handles.presence.clone();
    let broadcast = handles.broadcast.clone();
    let failing_sink = Box::pin(futures_util::sink::unfold(
        (),
        |(), _message: Message| async {
            Err::<(), std::io::Error>(std::io::Error::other("outbound failed"))
        },
    ));
    let never_receives = futures_util::stream::pending::<Result<Message, axum::Error>>();
    let pump = tokio::spawn(pump_authenticated(
        failing_sink,
        never_receives,
        handles,
        no_version(),
        None,
        None,
        None,
        1,
    ));
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while presence.admit().is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let mut admission = presence.admit().unwrap();
    broadcast
        .send(ServerMessage::Authenticated {
            capabilities: Vec::new(),
        })
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(1), pump)
        .await
        .unwrap()
        .unwrap();
    admission.lost().await;
    assert!(presence.admit().is_none());
}

#[tokio::test]
async fn pause_requests_carry_the_sender_session_generation() {
    // Issue #47: the stamp is what lets `apply_pause_request` ignore a
    // pause queued by a GUI whose generation has ended. A client-supplied
    // value must never survive.
    let dir = tempfile::tempdir().unwrap();
    let (inbound_tx, mut inbound_rx) = mpsc::channel(16);
    let handles = WsHandles {
        inbound: inbound_tx,
        ..default_handles()
    };
    let presence = handles.presence.clone();
    // Move past generation 0, so a default value can't pass by accident.
    drop(presence.authenticated_session());
    let token = Token::generate();
    let path = socket_path(&dir);
    let server = WsServer::new(path.clone(), token.clone(), handles);
    let listener = server.bind().await.unwrap();
    let server = tokio::spawn(server.serve(listener));

    let mut gui = connect(&path).await;
    gui.send(TMessage::Text(token.as_str().into()))
        .await
        .unwrap();
    let _ack = gui.next().await.unwrap().unwrap();
    gui.send(TMessage::Text(
        r#"{"action":"setFilteringPaused","paused":true,"durationSecs":1800,"senderGeneration":999}"#
            .into(),
    ))
    .await
    .unwrap();

    let received = tokio::time::timeout(std::time::Duration::from_secs(2), inbound_rx.recv())
        .await
        .expect("pause request was not forwarded")
        .unwrap();
    assert_eq!(presence.current_generation(), 1);
    use std::os::unix::fs::MetadataExt;
    let own_uid = fs::metadata(dir.path()).unwrap().uid();
    assert_eq!(
        received.message,
        ClientMessage::SetFilteringPaused {
            paused: true,
            duration_secs: Some(1800),
            sender_generation: Some(1),
            sender_uid: Some(own_uid),
        }
    );
    server.abort();
}

#[tokio::test]
async fn server_state_carries_blocklists_manager() {
    use crate::blocklists::BlocklistsManager;
    use crate::blocklists::store::BlocklistStore;
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(BlocklistStore::open_in_memory().unwrap());
    let mgr = Arc::new(BlocklistsManager::new(store));
    let handles = default_handles();
    let server =
        WsServer::new_with_blocklists(socket_path(&dir), Token::generate(), handles, mgr.clone());
    assert!(Arc::ptr_eq(server.blocklists(), &mgr));
}

#[tokio::test]
async fn server_binds_unix_socket_with_expected_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let handles = default_handles();
    let path = socket_path(&dir);
    let server = WsServer::new(path.clone(), Token::generate(), handles);
    let _listener = server.bind().await.expect("bind should succeed");

    assert!(path.exists(), "socket file should exist after bind");
    let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "socket file should be mode 0600");

    let parent_mode = fs::metadata(path.parent().unwrap())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(parent_mode, 0o700, "parent dir should be mode 0700");
}

#[tokio::test]
async fn connection_without_token_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let token = Token::generate();
    let (path, _broadcast_tx, mut inbound_rx, _join) = spawn_server_with_inbound(&dir, token).await;

    let mut ws = connect(&path).await;

    // Send a ClientMessage-shaped frame *without* presenting the token
    // first — this should be consumed as the (failed) handshake attempt
    // and the connection closed, never reaching `handles.inbound`.
    ws.send(TMessage::Text(
        serde_json::json!({
            "action": "setVerdict",
            "rowId": "ask-1",
            "verdict": "allow",
            "scope": "this_host",
            "duration": "once"
        })
        .to_string(),
    ))
    .await
    .expect("send should not fail at the transport level");

    // The server should close the connection right after rejecting the
    // handshake.
    let next = tokio::time::timeout(std::time::Duration::from_secs(2), ws.next()).await;
    match next {
        Ok(Some(Ok(TMessage::Close(_)))) | Ok(None) => {}
        other => panic!("expected connection close after failed handshake, got {other:?}"),
    }

    let got_inbound =
        tokio::time::timeout(std::time::Duration::from_millis(200), inbound_rx.recv()).await;
    assert!(
        got_inbound.is_err(),
        "no ClientMessage should reach handles.inbound without a valid token"
    );
}

#[tokio::test]
async fn connection_with_wrong_token_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let token = Token::generate();
    let (path, _broadcast_tx, mut inbound_rx, _join) = spawn_server_with_inbound(&dir, token).await;

    let mut ws = connect(&path).await;
    ws.send(TMessage::Text("definitely-not-the-token".to_string()))
        .await
        .unwrap();

    let next = tokio::time::timeout(std::time::Duration::from_secs(2), ws.next()).await;
    match next {
        Ok(Some(Ok(TMessage::Close(_)))) | Ok(None) => {}
        other => panic!("expected connection close after wrong token, got {other:?}"),
    }

    let got_inbound =
        tokio::time::timeout(std::time::Duration::from_millis(200), inbound_rx.recv()).await;
    assert!(
        got_inbound.is_err(),
        "wrong token must not unlock the stream"
    );
}

#[tokio::test]
async fn connection_with_correct_token_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let token = Token::generate();
    let (path, broadcast_tx, mut inbound_rx, _join) =
        spawn_server_with_inbound(&dir, token.clone()).await;

    let mut ws = connect(&path).await;

    // 1. Present the token first.
    ws.send(TMessage::Text(token.as_str().to_string()))
        .await
        .unwrap();

    // The acknowledgement is deliberately the first server frame. A
    // client must wait for this rather than assuming its token write was
    // accepted.
    let acknowledgement = tokio::time::timeout(std::time::Duration::from_secs(2), ws.next())
        .await
        .expect("should receive authentication acknowledgement")
        .expect("stream should not end")
        .expect("frame should not error");
    // The acknowledgement advertises app-bound rules (inline-Deny plan):
    // Kirigami only remembers an inline Deny when it is present.
    assert!(matches!(
        acknowledgement,
        TMessage::Text(ref text)
            if matches!(
                serde_json::from_str(text),
                Ok(ServerMessage::Authenticated { ref capabilities })
                    if capabilities.iter().any(|c| c == crate::bridge_capabilities::APP_BOUND_RULES)
            )
    ));

    // 2. Now a real ClientMessage should reach `handles.inbound`.
    let verdict = serde_json::json!({
        "action": "setVerdict",
        "rowId": "ask-1",
        "verdict": "allow",
        "scope": "this_host",
        "duration": "once"
    });
    ws.send(TMessage::Text(verdict.to_string())).await.unwrap();

    let received = tokio::time::timeout(std::time::Duration::from_secs(2), inbound_rx.recv())
        .await
        .expect("should receive a ClientMessage")
        .expect("channel should not be closed");
    match received.message {
        ClientMessage::SetVerdict { row_id, .. } => assert_eq!(row_id, "ask-1"),
        other => panic!("expected SetVerdict, got {other:?}"),
    }

    // The daemon's policy is the second frame (`DAEMON_POLICY_V1`).
    let policy = tokio::time::timeout(std::time::Duration::from_secs(2), ws.next())
        .await
        .expect("should receive the daemon policy")
        .expect("stream should not end")
        .expect("frame should not error");
    assert!(matches!(policy, TMessage::Text(ref text) if text.contains("daemonPolicy")));

    // 3. Broadcast messages still flow to the client after handshake.
    broadcast_tx
        .send(ServerMessage::InsertConnectionRows { rows: vec![] })
        .unwrap();
    let outbound = tokio::time::timeout(std::time::Duration::from_secs(2), ws.next())
        .await
        .expect("should receive a broadcast message")
        .expect("stream should not end")
        .expect("frame should not error");
    match outbound {
        TMessage::Text(t) => {
            let v: serde_json::Value = serde_json::from_str(&t).unwrap();
            assert_eq!(
                v.get("action").and_then(|a| a.as_str()),
                Some("insertConnectionRows")
            );
        }
        other => panic!("expected a text frame, got {other:?}"),
    }
}

/// Only `/stream` is served: every other path, with any method, is a
/// bodiless 404/405, so the socket has no unauthenticated routes and never
/// echoes the token.
#[tokio::test]
async fn only_stream_is_served() {
    use axum::body::to_bytes;
    use axum::http::Request;
    use tower::ServiceExt;

    let token = Token::generate();
    let secret = token.as_str().to_owned();
    for method in ["GET", "HEAD", "POST", "PUT", "OPTIONS"] {
        for uri in [
            "/",
            "/index.html",
            "/assets/x",
            "/assets/js/app.js",
            "/stream/",
            "/stream/x",
            "/%2e%2e/etc/passwd",
            "/x",
        ] {
            let state = AppState {
                threat_feeds: None,
                handles: default_handles(),
                token: token.clone(),
                history_control: None,
                handshake_timeout: HANDSHAKE_TIMEOUT,
            };
            let response = WsServer::router(state)
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status().as_u16();
            assert!(
                status == 404 || status == 405,
                "{method} {uri} must not be served, got {status}"
            );
            let headers = format!("{:?}", response.headers());
            let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
            assert!(body.is_empty(), "{method} {uri} body: {body:?}");
            assert!(!headers.contains(&secret), "{method} {uri} leaked token");
        }
    }
}

/// Source guard: the router fn builds exactly one route (`/stream`) and no
/// fallback / static-file service. Scoped to `fn router` so the rest of
/// `ws_server.rs` cannot trip it; a rename of the fn fails loudly.
#[test]
fn router_source_has_exactly_one_route_and_no_fallback() {
    let src = include_str!("../ws_server.rs");
    let start = src
        .find("fn router(")
        .expect("ws_server.rs must define `fn router(`");
    let body = &src[start..];
    let body = &body[..body.find("\n    }\n").expect("end of fn router")];
    assert_eq!(body.matches(".route(").count(), 1, "router: {body}");
    assert!(body.contains(".route(\"/stream\""), "router: {body}");
    for banned in [".fallback", "nest_service", "fallback_service", "ServeDir"] {
        assert!(!body.contains(banned), "router must not use {banned}");
    }
}

/// Issue #45 (S5): a client frame over [`MAX_CLIENT_MESSAGE_BYTES`] ends the
/// connection instead of being buffered and parsed (axum's default is
/// 64 MiB).
#[tokio::test]
async fn an_oversized_client_message_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let token = Token::generate();
    let (path, _broadcast_tx, mut inbound_rx, _join) =
        spawn_server_with_inbound(&dir, token.clone()).await;
    let mut ws = connect(&path).await;
    ws.send(TMessage::Text(token.as_str().to_string()))
        .await
        .unwrap();
    let _ack = ws.next().await;

    let huge = serde_json::json!({
        "action": "subscribeBlocklist",
        "url": format!("https://x.example/{}", "a".repeat(MAX_CLIENT_MESSAGE_BYTES)),
    });
    let _ = ws.send(TMessage::Text(huge.to_string())).await;
    let received =
        tokio::time::timeout(std::time::Duration::from_millis(500), inbound_rx.recv()).await;
    assert!(
        !matches!(received, Ok(Some(_))),
        "an oversized message reached the bridge"
    );
    // A normal-size message right after it still fits the limit.
    let small = serde_json::json!({ "action": "undo" });
    assert!(MAX_CLIENT_MESSAGE_BYTES > small.to_string().len());
}

/// Rule import (P2.7): `pump_authenticated` checks a text frame's length
/// before `from_str::<ClientMessage>`, even when the transport's own limit
/// was bypassed, and the session keeps going.
#[tokio::test]
async fn pump_drops_an_oversized_frame_before_parsing_it() {
    let (inbound_tx, mut inbound_rx) = mpsc::channel(16);
    let handles = WsHandles {
        inbound: inbound_tx,
        ..default_handles()
    };
    // A well-formed ClientMessage: it would be forwarded if it were parsed.
    let oversized = serde_json::json!({
        "action": "previewRulesImport",
        "document": { "pad": "a".repeat(MAX_CLIENT_MESSAGE_BYTES) },
    })
    .to_string();
    assert!(oversized.len() > MAX_CLIENT_MESSAGE_BYTES);
    let frames = futures_util::stream::iter(vec![
        Ok(Message::Text(oversized)),
        Ok(Message::Text(r#"{"action":"undo"}"#.to_string())),
    ])
    .chain(futures_util::stream::pending());
    let sink = Box::pin(futures_util::sink::drain::<Message>());
    let pump = tokio::spawn(pump_authenticated(
        sink,
        Box::pin(frames),
        handles,
        no_version(),
        None,
        None,
        None,
        1,
    ));

    let first = tokio::time::timeout(std::time::Duration::from_secs(2), inbound_rx.recv())
        .await
        .expect("the session ended")
        .unwrap();
    assert!(
        matches!(first.message, ClientMessage::Undo),
        "the oversized frame was parsed"
    );
    pump.abort();
}

/// Rule import/export (P2.7 review #8): an import request is stamped with a
/// channel back to its own connection, and what is sent on it reaches that
/// connection only, never the broadcast.
#[tokio::test]
async fn import_requests_carry_a_reply_channel_to_their_connection() {
    let (inbound_tx, mut inbound_rx) = mpsc::channel(16);
    let handles = WsHandles {
        inbound: inbound_tx,
        ..default_handles()
    };
    let frames = futures_util::stream::iter(vec![Ok(Message::Text(
        r#"{"action":"exportRules","requestId":"r1"}"#.to_string(),
    ))])
    .chain(futures_util::stream::pending());
    let (sink_tx, mut sink_rx) = mpsc::channel::<Message>(16);
    let sink = Box::pin(futures_util::sink::unfold(
        sink_tx,
        |tx, message: Message| async move {
            tx.send(message)
                .await
                .map_err(|_| std::io::Error::other("closed"))?;
            Ok::<_, std::io::Error>(tx)
        },
    ));
    let pump = tokio::spawn(pump_authenticated(
        sink,
        Box::pin(frames),
        handles,
        no_version(),
        None,
        None,
        None,
        1,
    ));

    let request = tokio::time::timeout(std::time::Duration::from_secs(2), inbound_rx.recv())
        .await
        .unwrap()
        .unwrap();
    let ClientMessage::ExportRules {
        request_id,
        reply: Some(reply),
    } = request.message
    else {
        panic!("no reply channel: {request:?}");
    };
    assert_eq!(request_id, "r1");
    assert!(
        reply
            .send(ServerMessage::RulesExportUnavailable {
                request_id: "r1".into(),
                reason: "x".into(),
            })
            .await
    );
    let Message::Text(text) =
        tokio::time::timeout(std::time::Duration::from_secs(2), sink_rx.recv())
            .await
            .unwrap()
            .unwrap()
    else {
        panic!("not text")
    };
    assert!(
        text.contains("rulesExportUnavailable") && text.contains("r1"),
        "{text}"
    );
    pump.abort();
}

#[tokio::test]
async fn modern_context_dies_on_both_pump_directions_and_task_cancellation() {
    use std::sync::atomic::{AtomicBool, Ordering};
    for mode in ["inbound", "outbound", "cancellation"] {
        let (inbound_tx, mut inbound_rx) = mpsc::channel(8);
        let handles = WsHandles {
            inbound: inbound_tx,
            ..default_handles()
        };
        let broadcasts = handles.broadcast.clone();
        let (frame_tx, frame_rx) = mpsc::channel::<Result<Message, axum::Error>>(8);
        let failed = Arc::new(AtomicBool::new(false));
        let failed_sink = failed.clone();
        let sink = futures_util::sink::unfold((), move |(), _: Message| {
            let failed = failed_sink.clone();
            async move {
                if failed.load(Ordering::SeqCst) {
                    Err(())
                } else {
                    Ok(())
                }
            }
        });
        let task = tokio::spawn(pump_authenticated(
            Box::pin(sink),
            tokio_stream::wrappers::ReceiverStream::new(frame_rx),
            handles,
            no_version(),
            Some(1000),
            None,
            None,
        1,
        ));
        frame_tx.send(Ok(Message::Text(r#"{"action":"prepareCuratedBroadOptIn","requestId":"prepare-1","id":"dns-resolved","purpose":"enable"}"#.into()))).await.unwrap();
        let ClientMessage::PrepareCuratedBroadOptIn {
            context: Some(context),
            reply: Some(_),
            ..
        } = inbound_rx.recv().await.unwrap().message
        else {
            panic!("missing server stamp")
        };
        assert!(context.admit().is_ok());
        match mode {
            "inbound" => drop(frame_tx),
            "outbound" => {
                failed.store(true, Ordering::SeqCst);
                broadcasts.send(ServerMessage::ClearConnectionRows).unwrap();
            }
            _ => task.abort(),
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), task)
            .await
            .unwrap();
        assert!(
            matches!(
                context.admit(),
                Err(crate::curated::intent::IntentError::StaleIntent)
            ),
            "{mode}"
        );
    }
}

#[tokio::test]
async fn malformed_modern_result_is_private_and_invalidates_only_sender_ticket() {
    use crate::ws_messages::CuratedIntentPurpose;
    let dir = tempfile::tempdir().unwrap();
    let token = Token::generate();
    let (path, _broadcasts, mut inbound, server) =
        spawn_server_with_inbound(&dir, token.clone()).await;
    let mut first = connect(&path).await;
    let mut other = connect(&path).await;
    let mut contexts = Vec::new();
    for client in [&mut first, &mut other] {
        client
            .send(TMessage::Text(token.as_str().into()))
            .await
            .unwrap();
        let ack = client.next().await.unwrap().unwrap();
        assert!(ack.into_text().unwrap().contains("curatedBroadOptInV1"));
        let daemon_policy = client.next().await.unwrap().unwrap();
        assert!(daemon_policy.into_text().unwrap().contains("daemonPolicy"));
        client.send(TMessage::Text(r#"{"action":"prepareCuratedBroadOptIn","requestId":"p1","id":"dns-resolved","purpose":"enable"}"#.into())).await.unwrap();
        let ClientMessage::PrepareCuratedBroadOptIn {
            context: Some(context),
            ..
        } = inbound.recv().await.unwrap().message
        else {
            panic!()
        };
        contexts.push(context);
    }
    let first_context = &contexts[0];
    let other_context = &contexts[1];
    let policy = "a".repeat(64);
    let first_ticket = first_context
        .admit()
        .unwrap()
        .prepare(
            "p1",
            "dns-resolved",
            CuratedIntentPurpose::Enable,
            &policy,
            0,
        )
        .unwrap();
    let other_ticket = other_context
        .admit()
        .unwrap()
        .prepare(
            "p1",
            "dns-resolved",
            CuratedIntentPurpose::Enable,
            &policy,
            0,
        )
        .unwrap();
    first.send(TMessage::Text(r#"{"action":"prepareCuratedBroadOptIn","requestId":"bad-1","id":"dns-resolved","purpose":"enable","purpose":"enable"}"#.into())).await.unwrap();
    let reply = tokio::time::timeout(std::time::Duration::from_secs(1), first.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .into_text()
        .unwrap();
    let result: ServerMessage = serde_json::from_str(&reply).unwrap();
    assert!(
        matches!(result,ServerMessage::CuratedDefaultsRequestResult { request_id:Some(id),.. } if id=="bad-1")
    );
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), other.next())
            .await
            .is_err()
    );
    assert!(inbound.try_recv().is_err());
    assert!(
        first_context
            .admit()
            .unwrap()
            .consume(
                "p1",
                &first_ticket,
                "dns-resolved",
                CuratedIntentPurpose::Enable,
                &policy,
                0,
                crate::curated::intent::CONSENT_VERSION
            )
            .is_err()
    );
    assert!(
        other_context
            .admit()
            .unwrap()
            .consume(
                "p1",
                &other_ticket,
                "dns-resolved",
                CuratedIntentPurpose::Enable,
                &policy,
                0,
                crate::curated::intent::CONSENT_VERSION
            )
            .is_ok()
    );
    server.abort();
}

#[tokio::test]
async fn curated_tickets_cannot_be_forwarded_from_broadcast() {
    let (broadcasts, broadcast_rx) = broadcast::channel(8);
    let (_reply_tx, reply_rx) = mpsc::channel(8);
    let (sent_tx, mut sent_rx) = mpsc::channel::<Message>(8);
    let sink = futures_util::sink::unfold(sent_tx, |sent_tx, message| async move {
        sent_tx.send(message).await.map_err(|_| ())?;
        Ok::<_, ()>(sent_tx)
    });
    let task = tokio::spawn(forward_outbound(
        Box::pin(sink),
        broadcast_rx,
        reply_rx,
        crate::analysis_export::ExportSession::new(),
        None,
        None,
    ));
    broadcasts
        .send(ServerMessage::CuratedBroadOptInPrepared {
            request_id: "req".into(),
            id: "dns-resolved".into(),
            purpose: crate::ws_messages::CuratedIntentPurpose::Enable,
            ticket: "a".repeat(64),
        })
        .unwrap();
    broadcasts
        .send(ServerMessage::CuratedDefaultsRequestResult {
            request_id: Some("req".into()),
            results: vec![],
        })
        .unwrap();
    broadcasts.send(ServerMessage::ClearConnectionRows).unwrap();
    let Message::Text(sent) =
        tokio::time::timeout(std::time::Duration::from_secs(1), sent_rx.recv())
            .await
            .unwrap()
            .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        serde_json::from_str::<ServerMessage>(&sent).unwrap(),
        ServerMessage::ClearConnectionRows
    );
    assert!(sent_rx.try_recv().is_err());
    task.abort();
}

#[tokio::test]
async fn analysis_export_private_real_websocket_and_refusals() {
    use crate::analysis_export::*;
    let dir = tempfile::tempdir().unwrap();
    let token = Token::generate();
    let (path, broadcasts, mut inbound, server) =
        spawn_server_with_inbound(&dir, token.clone()).await;
    let mut requester = connect(&path).await;
    let mut observer = connect(&path).await;
    for socket in [&mut requester, &mut observer] {
        socket
            .send(TMessage::Text(token.as_str().into()))
            .await
            .unwrap();
        assert!(
            socket
                .next()
                .await
                .unwrap()
                .unwrap()
                .into_text()
                .unwrap()
                .contains("authenticated")
        );
        // The daemon's policy always follows the acknowledgement.
        assert!(
            socket
                .next()
                .await
                .unwrap()
                .unwrap()
                .into_text()
                .unwrap()
                .contains("daemonPolicy")
        );
    }
    requester.send(TMessage::Text(r#"{"action":"requestCacheSummaryExport","requestId":"private-1","schemaVersion":1,"filters":{}}"#.into())).await.unwrap();
    let message = inbound.recv().await.unwrap().message;
    let ClientMessage::RequestCacheSummaryExport {
        reply: Some(_),
        session: Some(session),
        request_id,
        ..
    } = message
    else {
        panic!("trusted session required")
    };
    observer.send(TMessage::Text(r#"{"action":"requestCacheSummaryExport","requestId":"private-1","schemaVersion":1,"filters":{}}"#.into())).await.unwrap();
    let ClientMessage::RequestCacheSummaryExport {
        session: Some(observer_session),
        request_id: observer_id,
        ..
    } = inbound.recv().await.unwrap().message
    else {
        panic!("observer context missing")
    };
    assert_eq!(observer_id, request_id);
    assert_ne!(observer_session, session);
    observer
        .send(TMessage::Text(
            r#"{"action":"cancelCacheSummaryExport","requestId":"private-1","schemaVersion":1}"#
                .into(),
        ))
        .await
        .unwrap();
    let ClientMessage::CancelCacheSummaryExport {
        session: Some(observer_cancel),
        ..
    } = inbound.recv().await.unwrap().message
    else {
        panic!("observer cancel context missing")
    };
    assert_eq!(observer_cancel, observer_session);
    assert_ne!(observer_cancel, session);
    let run = session
        .admit(
            &request_id,
            std::time::Instant::now() + std::time::Duration::from_secs(10),
        )
        .unwrap();
    let snapshot = capture(&[], 100, run.control()).unwrap();
    let document = build(
        &snapshot,
        &ExportFilters::default(),
        &fresh_key().unwrap(),
        run.control(),
    )
    .unwrap();
    let prepared = prepare_reply(&request_id, document, run.control()).unwrap();
    let exact_wire = prepared.wire.clone();
    assert!(run.publish(prepared));
    drop(run);
    let TMessage::Text(wire) = requester.next().await.unwrap().unwrap() else {
        panic!("one text frame required")
    };
    assert_eq!(wire, &*exact_wire);
    assert!(wire.len() + 14 <= 1_052_672);
    broadcasts
        .send(ServerMessage::CacheSummaryExport {
            request_id: "broadcast-canary".into(),
            artifact: "secret-broadcast-canary".into(),
        })
        .unwrap();
    broadcasts
        .send(ServerMessage::CacheSummaryExportRefused {
            request_id: "broadcast-canary".into(),
            reason: ExportError::Internal,
        })
        .unwrap();
    broadcasts.send(ServerMessage::ClearConnectionRows).unwrap();
    for socket in [&mut requester, &mut observer] {
        assert_eq!(
            socket.next().await.unwrap().unwrap().into_text().unwrap(),
            r#"{"action":"clearConnectionRows"}"#
        );
    }
    requester.send(TMessage::Text(r#"{"action":"requestCacheSummaryExport","requestId":"invalid-1","schemaVersion":1,"filters":{"window":{"fromMs":0,"fromMs":1,"toMs":2}}}"#.into())).await.unwrap();
    let reply: ServerMessage = serde_json::from_str(
        &requester
            .next()
            .await
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        reply,
        ServerMessage::CacheSummaryExportRefused {
            request_id: "invalid-1".into(),
            reason: ExportError::InvalidRequest
        }
    );
    requester
        .send(TMessage::Text(
            r#"{"action":"cancelCacheSummaryExport","requestId":"private-1","schemaVersion":1}"#
                .into(),
        ))
        .await
        .unwrap();
    let ClientMessage::CancelCacheSummaryExport {
        session: Some(cancel_session),
        reply: Some(_),
        ..
    } = inbound.recv().await.unwrap().message
    else {
        panic!("cancel context missing")
    };
    assert_eq!(cancel_session, session);
    assert_ne!(cancel_session, observer_session);
    requester.send(TMessage::Text(r#"{"action":"requestCacheSummaryExport","requestId":"bad id","schemaVersion":1,"filters":{}}"#.into())).await.unwrap();
    let refusal: ServerMessage = serde_json::from_str(
        &requester
            .next()
            .await
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        refusal,
        ServerMessage::CacheSummaryExportRefused {
            request_id: String::new(),
            reason: ExportError::InvalidRequest
        }
    );
    broadcasts.send(ServerMessage::ClearConnectionRows).unwrap();
    assert_eq!(
        observer.next().await.unwrap().unwrap().into_text().unwrap(),
        r#"{"action":"clearConnectionRows"}"#
    );
    requester.close(None).await.unwrap();
    // Dropping either socket future cancels an already stamped, retained context.
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(1), session.next_reply())
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        session.admit(
            "disconnect",
            std::time::Instant::now() + std::time::Duration::from_secs(1)
        ),
        Err(ExportError::Unavailable)
    ));
    server.abort();
}

#[tokio::test(start_paused = true)]
async fn analysis_export_socket_send_deadline_releases_only_after_send_drop() {
    use crate::analysis_export::*;
    let (_broadcasts, broadcast_rx) = broadcast::channel(8);
    let (_reply_tx, reply_rx) = mpsc::channel(8);
    let session = ExportSession::new();
    let run = session
        .admit(
            "r",
            std::time::Instant::now() + std::time::Duration::from_secs(10),
        )
        .unwrap();
    let entered = Arc::new(tokio::sync::Notify::new());
    let entered_sink = entered.clone();
    let sink = futures_util::sink::unfold((), move |(), _: Message| {
        entered_sink.notify_one();
        std::future::pending::<Result<(), ()>>()
    });
    let task = tokio::spawn(forward_outbound(
        Box::pin(sink),
        broadcast_rx,
        reply_rx,
        session.clone(),
        None,
        None,
    ));
    assert!(run.publish(PreparedExport {
        artifact: Arc::from("{}"),
        wire: Arc::from("{}")
    }));
    entered.notified().await;
    tokio::time::advance(std::time::Duration::from_secs(5)).await;
    task.await.unwrap();
    assert!(matches!(
        session.admit(
            "replacement",
            std::time::Instant::now() + std::time::Duration::from_secs(10)
        ),
        Err(ExportError::Busy)
    ));
    drop(run);
    assert!(
        session
            .admit(
                "replacement",
                std::time::Instant::now() + std::time::Duration::from_secs(10)
            )
            .is_ok()
    );
}

#[tokio::test(start_paused = true)]
async fn analysis_export_queued_bytes_expire_while_unrelated_send_stalls() {
    use crate::analysis_export::*;
    let (broadcasts, broadcast_rx) = broadcast::channel(8);
    let (_reply_tx, reply_rx) = mpsc::channel(8);
    let session = ExportSession::new();
    let entered = Arc::new(tokio::sync::Notify::new());
    let entered_sink = entered.clone();
    let sink = futures_util::sink::unfold((), move |(), _: Message| {
        entered_sink.notify_one();
        std::future::pending::<Result<(), ()>>()
    });
    let task = tokio::spawn(forward_outbound(
        Box::pin(sink),
        broadcast_rx,
        reply_rx,
        session.clone(),
        None,
        None,
    ));
    broadcasts.send(ServerMessage::ClearConnectionRows).unwrap();
    entered.notified().await;
    let run = session
        .admit(
            "r",
            std::time::Instant::now() + std::time::Duration::from_secs(10),
        )
        .unwrap();
    let wire: Arc<str> = Arc::from("private-queued-canary");
    let bytes = Arc::downgrade(&wire);
    assert!(run.publish(PreparedExport {
        artifact: Arc::from("{}"),
        wire
    }));
    tokio::task::yield_now().await;
    tokio::time::advance(std::time::Duration::from_secs(5)).await;
    tokio::task::yield_now().await;
    assert!(bytes.upgrade().is_none());
    assert!(matches!(
        session.admit(
            "next",
            std::time::Instant::now() + std::time::Duration::from_secs(10)
        ),
        Err(ExportError::Busy)
    ));
    task.abort();
    let _ = task.await;
}

#[tokio::test]
async fn analysis_export_outbound_failure_cancels_retained_worker() {
    use crate::analysis_export::*;
    let mut handles = default_handles();
    let (inbound_tx, mut inbound_rx) = mpsc::channel(8);
    handles.inbound = inbound_tx;
    let _broadcast_keepalive = handles.broadcast.clone();
    let frames = futures_util::stream::iter([Ok(Message::Text(
        r#"{"action":"requestCacheSummaryExport","requestId":"r","schemaVersion":1,"filters":{}}"#
            .into(),
    ))])
    .chain(futures_util::stream::pending());
    let sink = futures_util::sink::unfold((), |(), _: Message| async { Err::<(), ()>(()) });
    let task = tokio::spawn(pump_authenticated(
        Box::pin(sink),
        Box::pin(frames),
        handles,
        no_version(),
        None,
        None,
        None,
        1,
    ));
    let ClientMessage::RequestCacheSummaryExport {
        session: Some(session),
        ..
    } = inbound_rx.recv().await.unwrap().message
    else {
        panic!("session missing")
    };
    let run = session
        .admit(
            "r",
            std::time::Instant::now() + std::time::Duration::from_secs(10),
        )
        .unwrap();
    assert!(run.publish(PreparedExport {
        artifact: Arc::from("{}"),
        wire: Arc::from("{}")
    }));
    task.await.unwrap();
    assert_eq!(run.control().check(), Err(ExportError::Cancelled));
    assert!(!run.publish(PreparedExport {
        artifact: Arc::from("{}"),
        wire: Arc::from("{}")
    }));
    assert!(session.next_reply().await.is_none());
}

#[tokio::test]
async fn history_invalidation_drops_stale_private_status_and_data() {
    use crate::history::lifecycle::Generation;
    use crate::history::reader_registry::{CancelToken, ResponseSlots};
    use crate::ws_messages::{HistoryControlToken, HistoryHealth, HistoryOutcome, HistoryStatus};

    let (broadcast_tx, broadcast_rx) = broadcast::channel(8);
    let (reply_tx, reply_rx) = mpsc::channel(8);
    let (page_tx, page_rx) = mpsc::channel(1);
    let (sent_tx, mut sent_rx) = mpsc::channel::<Message>(8);
    let sink = futures_util::sink::unfold(sent_tx, |tx, message| async move {
        tx.send(message).await.map_err(|_| ())?;
        Ok::<_, ()>(tx)
    });
    let generation = Arc::new(Generation::new(11));
    let task = tokio::spawn(forward_outbound(
        Box::pin(sink),
        broadcast_rx,
        reply_rx,
        crate::analysis_export::ExportSession::new(),
        Some(page_rx),
        Some(generation.clone()),
    ));
    broadcast_tx
        .send(ServerMessage::ClearConnectionRows)
        .unwrap();
    sent_rx.recv().await.unwrap();
    assert_eq!(generation.advance_for_test().unwrap(), 12);
    let message = sent_rx.recv().await.unwrap().into_text().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&message).unwrap(),
        serde_json::json!({"action": "historyInvalidated", "generation": "000000000000000c"})
    );

    reply_tx
        .send(ServerMessage::HistoryResult {
            request_id: "old-status".into(),
            outcome: HistoryOutcome::Status {
                status: HistoryStatus {
                    generation: HistoryControlToken(11),
                    enabled: true,
                    recording: true,
                    retention_days: 30,
                    budget_mib: 64,
                    consent: None,
                    database_path: Some("private/path".into()),
                    health: HistoryHealth::Ready,
                },
            },
        })
        .await
        .unwrap();
    let status = sent_rx.recv().await.unwrap().into_text().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&status).unwrap(),
        serde_json::json!({"action": "historyResult", "requestId": "old-status", "outcome": "superseded"})
    );

    let slots = ResponseSlots::with_deadline(1, std::time::Duration::from_secs(5));
    let slot = slots.acquire().unwrap();
    slot.fill("private-page".to_owned()).unwrap();
    assert!(
        page_tx
            .send(history_control::PendingPage {
                request_id: "old-page".to_owned(),
                slot,
                generation: generation.clone(),
                expected: 11,
                cancel: CancelToken::default(),
                expires: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            })
            .await
            .is_ok()
    );
    let page = sent_rx.recv().await.unwrap().into_text().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&page).unwrap(),
        serde_json::json!({"action": "historyResult", "requestId": "old-page", "outcome": "superseded"})
    );
    task.abort();
}

#[tokio::test(start_paused = true)]
async fn a_slow_history_sink_is_closed_after_the_send_slice() {
    use crate::history::lifecycle::Generation;
    use crate::history::reader_registry::{CancelToken, ResponseSlots};

    let (_broadcast_tx, broadcast_rx) = broadcast::channel(8);
    let (_reply_tx, reply_rx) = mpsc::channel(8);
    let (page_tx, page_rx) = mpsc::channel(1);
    let entered = Arc::new(tokio::sync::Notify::new());
    let entered_sink = entered.clone();
    let sink = futures_util::sink::unfold((), move |(), _: Message| {
        entered_sink.notify_one();
        std::future::pending::<Result<(), ()>>()
    });
    let generation = Arc::new(Generation::new(4));
    let task = tokio::spawn(forward_outbound(
        Box::pin(sink),
        broadcast_rx,
        reply_rx,
        crate::analysis_export::ExportSession::new(),
        Some(page_rx),
        Some(generation.clone()),
    ));
    let slots = ResponseSlots::with_deadline(1, std::time::Duration::from_secs(5));
    let slot = slots.acquire().unwrap();
    slot.fill("private-page".to_owned()).unwrap();
    assert!(
        page_tx
            .send(history_control::PendingPage {
                request_id: "blocked".to_owned(),
                slot,
                generation,
                expected: 4,
                cancel: CancelToken::default(),
                expires: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            })
            .await
            .is_ok()
    );
    entered.notified().await;
    tokio::time::advance(std::time::Duration::from_millis(251)).await;
    task.await.unwrap();
    assert!(slots.acquire().is_some());
}

fn profile_transitions(uid: Option<u32>) -> [ClientMessage; 3] {
    [
        ClientMessage::ActivateProfile {
            id: "home".into(),
            sender_uid: uid,
        },
        ClientMessage::DeleteProfile {
            id: "home".into(),
            sender_uid: uid,
        },
        ClientMessage::DeactivateProfile { sender_uid: uid },
    ]
}

#[test]
fn stamp_sender_stamps_the_peer_uid_on_profile_transitions() {
    for (sent, expected) in profile_transitions(None)
        .into_iter()
        .zip(profile_transitions(Some(1234)))
    {
        assert_eq!(stamp_sender(sent, 7, Some(1234)), expected);
    }
}

#[test]
fn stamp_sender_leaves_profile_transitions_unstamped_when_the_peer_is_unknown() {
    for (sent, expected) in profile_transitions(Some(99))
        .into_iter()
        .zip(profile_transitions(None))
    {
        assert_eq!(stamp_sender(sent, 7, None), expected);
    }
}

#[test]
fn profile_transition_uid_is_never_taken_from_the_json() {
    let decoded = [
        r#"{"action":"activateProfile","id":"home","senderUid":0,"sender_uid":0}"#,
        r#"{"action":"deleteProfile","id":"home","senderUid":0,"sender_uid":0}"#,
        r#"{"action":"deactivateProfile","senderUid":0,"sender_uid":0}"#,
    ]
    .map(|json| serde_json::from_str::<ClientMessage>(json).unwrap());
    assert_eq!(decoded, profile_transitions(None));
    for (message, expected) in decoded.into_iter().zip(profile_transitions(Some(1000))) {
        assert_eq!(stamp_sender(message, 1, Some(1000)), expected);
    }
}
