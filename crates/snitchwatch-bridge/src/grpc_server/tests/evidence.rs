use super::*;
use crate::daemon_alerts::{GenericTopic, Instance};
use snitchwatch_proto::protocol::alert;

const A: &str = "0123456789abcdef0123456789abcdef";
const B: &str = "abcdef0123456789abcdef0123456789";
const KEY: &str = "x-snitchwatch-instance";
const REVISION: &str = "x-snitchwatch-rule-revision";
const REFRESH: &str = "x-snitchwatch-refresh";

fn tagged<T>(body: T, id: &str) -> Request<T> {
    let mut req = Request::new(body);
    req.metadata_mut().insert(KEY, id.parse().unwrap());
    req
}

fn fallback(id: &str, text: &str) -> Request<Alert> {
    tagged(
        Alert {
            what: alert::What::Generic as i32,
            r#type: alert::Type::Warning as i32,
            data: Some(alert::Data::Text(format!(
                "[eBPF] Error loading opensnitch.o: {text}"
            ))),
            ..Default::default()
        },
        id,
    )
}

async fn connect(svc: &UiService, id: &str) -> crate::daemon_commands::StreamRegistration {
    let req = tagged(with_rules(vec![]), id);
    let instance = svc.instance(&req);
    svc.subscribe(req).await.unwrap();
    let commands = svc.daemon_commands();
    let (stream, _out) = commands.open_stream_with_instance(None, instance);
    assert!(commands.on_reply(stream.id(), &hello()));
    svc.sync_evidence(false);
    stream
}

#[tokio::test]
async fn fallback_follows_process_across_reconnect_restart_and_early_alert() {
    let (svc, _, _) = rules_service(DaemonTransport::Unix);
    let store = svc.alert_store_handle();
    let topic = GenericTopic::MonitorFallback;
    svc.post_alert(fallback(A, "first")).await.unwrap();
    let _stream0 = connect(&svc, A).await;
    assert!(store.clear_monitor_fallback_recorded_before(std::time::Instant::now()));
    assert!(store.generic(topic).is_none());
    let _stream1 = connect(&svc, A).await;
    let later = std::time::Instant::now() + Duration::from_secs(60);
    assert!(!store.subscribed(Some(Instance(*b"0123456789abcdef0123456789abcdef")), later));
    assert!(store.generic(topic).unwrap().text.ends_with("first"));
    let _stream2 = connect(&svc, B).await;
    assert!(store.generic(topic).is_none());
    svc.post_alert(fallback(B, "second")).await.unwrap();
    svc.post_alert(fallback(A, "early")).await.unwrap();
    assert!(store.generic(topic).unwrap().text.ends_with("second"));
    let _stream3 = connect(&svc, A).await;
    assert!(store.generic(topic).unwrap().text.ends_with("early"));
    svc.post_alert(fallback(B, "late")).await.unwrap();
    assert!(store.generic(topic).unwrap().text.ends_with("early"));
    store.clear();
    let _stream4 = connect(&svc, B).await;
    assert!(store.generic(topic).is_none());
}

fn sample(id: &str, value: &str) -> Request<PingRequest> {
    let mut ping = tagged(PingRequest::default(), id);
    ping.metadata_mut()
        .insert("x-snitchwatch-lists", value.parse().unwrap());
    ping
}

#[tokio::test]
async fn list_failures_need_current_peer_and_newer_complete_evidence() {
    let (svc, _, _) = rules_service(DaemonTransport::Unix);
    let store = svc.alert_store_handle();
    let _stream5 = connect(&svc, A).await;
    let reply = svc.ping(sample(A, "5:1:2")).await.unwrap();
    assert_eq!(reply.metadata().get(REFRESH).unwrap(), "1");
    svc.subscribe(tagged(with_rules(vec![]), B)).await.unwrap();
    let failures = store.list_failures().unwrap();
    assert_eq!((failures.budget, failures.other), (1, 2));
    for bad in [
        "5:0:0",
        "4:0:0",
        "6:0",
        "6:0:0:0",
        "06:0:0",
        "6:+0:0",
        "6:4294967296:0",
    ] {
        svc.ping(sample(A, bad)).await.unwrap();
        assert_eq!(store.list_failures(), Some(failures));
    }
    let mut duplicate = sample(A, "6:0:0");
    duplicate.metadata_mut().append(KEY, A.parse().unwrap());
    svc.ping(duplicate).await.unwrap();
    svc.ping(sample(B, "10:0:0")).await.unwrap();
    assert_eq!(store.list_failures(), Some(failures));
    svc.ping(sample(A, "6:0:0")).await.unwrap();
    assert_eq!(store.list_failures(), None);
    svc.ping(sample(A, "7:1:0")).await.unwrap();
    let _stream6 = connect(&svc, B).await;
    assert_eq!(store.list_failures(), None);
}

fn refresh(id: &str) -> Request<ClientConfig> {
    let mut req = tagged(with_rules(vec![daemon_rule("new")]), id);
    req.metadata_mut().insert(REFRESH, "1".parse().unwrap());
    req
}

#[tokio::test]
async fn refresh_updates_current_snapshot_without_a_second_hello() {
    let (svc, _, mut rx) = rules_service(DaemonTransport::Unix);
    let req = tagged(with_rules(vec![daemon_rule("old")]), A);
    let instance = svc.instance(&req);
    svc.subscribe(req).await.unwrap();
    let commands = svc.daemon_commands();
    let (stream, _out) = commands.open_stream_with_instance(None, instance);
    commands.on_reply(stream.id(), &hello());
    svc.sync_evidence(false);
    assert_eq!(set_rules_names(rx.try_recv().unwrap()), vec!["old"]);
    while rx.try_recv().is_ok() {}
    // A delayed normal Subscribe from a different process never says HELLO.
    svc.subscribe(tagged(with_rules(vec![daemon_rule("stale")]), B))
        .await
        .unwrap();
    let ping = svc.ping(sample(A, "1:0:0")).await.unwrap();
    let revision = ping.metadata().get(REVISION).unwrap().clone();
    let request = |id| {
        let mut req = refresh(id);
        req.metadata_mut().insert(REVISION, revision.clone());
        req
    };
    assert!(svc.subscribe(refresh(A)).await.is_err());
    assert!(svc.subscribe(request(B)).await.is_err());
    let response = svc.subscribe(request(A)).await.unwrap();
    assert!(
        svc.subscribe(request(A)).await.is_err(),
        "old ping cannot authorize another snapshot"
    );
    assert_eq!(response.metadata().get(REFRESH).unwrap(), "1");
    let mut snapshots = Vec::new();
    while let Ok(msg) = rx.try_recv() {
        if matches!(msg, ServerMessage::SetRules { .. }) {
            snapshots.push(set_rules_names(msg));
        }
    }
    assert_eq!(snapshots, vec![vec!["new"]]);
    assert!(cached(&svc).contains("new"));
}

#[tokio::test]
async fn same_count_rule_edit_broadcasts_between_list_failure_and_recovery() {
    use crate::diagnostics::{kernel_probe::testing::FakeKernelProbe, DiagnosticsCtx};

    let (svc, _, mut rx) = rules_service(DaemonTransport::Unix);
    svc.set_diagnostics_ctx(Arc::new(DiagnosticsCtx::new(
        svc.liveness_handle(),
        svc.firewall_status_handle(),
        Arc::new(FakeKernelProbe::all_ok()),
        svc.alert_store_handle(),
    )));
    let req = tagged(with_rules(vec![daemon_rule("same-name")]), A);
    let instance = svc.instance(&req);
    svc.subscribe(req).await.unwrap();
    let commands = svc.daemon_commands();
    let (stream, _requests) = commands.open_stream_with_instance(None, instance);
    assert!(commands.on_reply(stream.id(), &hello()));
    svc.sync_evidence(false);
    assert_eq!(set_rules_names(rx.try_recv().unwrap()), vec!["same-name"]);
    while rx.try_recv().is_ok() {}

    let reply = svc.ping(sample(A, "4:1:1")).await.unwrap();
    let mut edited = daemon_rule("same-name");
    edited.action = "deny".into();
    let mut req = tagged(with_rules(vec![edited]), A);
    req.metadata_mut().insert(REFRESH, "1".parse().unwrap());
    req.metadata_mut()
        .insert(REVISION, reply.metadata().get(REVISION).unwrap().clone());
    let ack = svc.subscribe(req).await.unwrap();
    assert_eq!(ack.metadata().get(REFRESH).unwrap(), "1");
    assert_eq!(cached(&svc).rules().unwrap()["same-name"].action, "deny");
    svc.ping(sample(A, "5:0:0")).await.unwrap();

    // Each handler publishes synchronously before returning. Collect only
    // the rule snapshots and diagnostics, and require the observed order.
    let mut broadcasts = Vec::new();
    while let Ok(message) = rx.try_recv() {
        if matches!(
            message,
            ServerMessage::SetRules { .. } | ServerMessage::DiagnosticsReport { .. }
        ) {
            broadcasts.push(message);
        }
    }
    assert!(
        matches!(
            broadcasts.as_slice(),
            [
                ServerMessage::DiagnosticsReport {
                    list_failures: Some(counts),
                    ..
                },
                ServerMessage::SetRules { rules },
                ServerMessage::DiagnosticsReport {
                    list_failures: None,
                    ..
                },
            ] if (counts.budget, counts.other) == (1, 1)
                && rules.len() == 1
                && rules[0]["name"] == "same-name"
                && rules[0]["action"] == "deny"
        ),
        "unexpected broadcasts: {}",
        serde_json::to_string(&broadcasts).unwrap()
    );
}

#[tokio::test]
async fn metadata_is_not_authority_on_dev_or_user_sockets() {
    for transport in [DaemonTransport::Tcp, DaemonTransport::UnixUser] {
        let (svc, _, _) = rules_service(transport);
        svc.subscribe(tagged(with_rules(vec![]), A)).await.unwrap();
        let reply = svc.ping(sample(A, "1:1:0")).await.unwrap();
        assert!(!reply.metadata().contains_key(REFRESH));
        assert!(svc.alert_store_handle().list_failures().is_none());
        assert!(svc.subscribe(refresh(A)).await.is_err());
    }
}

/// Exercise real HTTP/2 metadata and stream ordering with the test service
/// configured for the system transport. Production TCP never opts in.
#[tokio::test]
async fn refresh_handshake_round_trips_through_tonic() {
    use crate::diagnostics::{kernel_probe::testing::FakeKernelProbe, DiagnosticsCtx};
    let (svc, _, mut rx) = rules_service(DaemonTransport::Unix);
    svc.set_diagnostics_ctx(Arc::new(DiagnosticsCtx::new(
        svc.liveness_handle(),
        svc.firewall_status_handle(),
        Arc::new(FakeKernelProbe::all_ok()),
        svc.alert_store_handle(),
    )));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(
        Server::builder()
            .add_service(svc.into_server())
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener)),
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut client = UiClient::connect(format!("http://{addr}")).await.unwrap();
        client
            .subscribe(tagged(with_rules(vec![daemon_rule("old")]), A))
            .await
            .unwrap();
        let (tx, inbound) = tokio::sync::mpsc::channel(4);
        tx.send(hello()).await.unwrap();
        let _stream = client
            .notifications(tagged(
                tokio_stream::wrappers::ReceiverStream::new(inbound),
                A,
            ))
            .await
            .unwrap();
        while !matches!(rx.recv().await.unwrap(), ServerMessage::SetRules { .. }) {}
        let pong = client.ping(sample(A, "2:1:0")).await.unwrap();
        assert_eq!(pong.metadata().get(REFRESH).unwrap(), "1");
        loop {
            let msg = rx.recv().await.unwrap();
            if let ServerMessage::DiagnosticsReport {
                list_failures: Some(counts),
                ..
            } = &msg
            {
                assert_eq!(counts.budget, 1);
                let json = serde_json::to_string(&msg).unwrap();
                assert!(!json.contains(A));
                assert!(json.contains("listFailures"));
                break;
            }
        }
        let mut req = refresh(A);
        req.metadata_mut()
            .insert(REVISION, pong.metadata().get(REVISION).unwrap().clone());
        let ack = client.subscribe(req).await.unwrap();
        assert_eq!(ack.metadata().get(REFRESH).unwrap(), "1");
        loop {
            let msg = rx.recv().await.unwrap();
            if matches!(msg, ServerMessage::SetRules { .. }) {
                assert_eq!(set_rules_names(msg), vec!["new"]);
                break;
            }
        }
    })
    .await
    .expect("daemon handshake stalled");
    server.abort();
}
