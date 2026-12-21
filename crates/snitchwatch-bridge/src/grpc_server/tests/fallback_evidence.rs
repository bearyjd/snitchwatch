use super::*;
use crate::daemon_alerts::GenericTopic;
use snitchwatch_proto::protocol::alert;

const A: &str = "0123456789abcdef0123456789abcdef";
const B: &str = "abcdef0123456789abcdef0123456789";
const KEY: &str = "x-snitchwatch-instance";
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

async fn connect(svc: &UiService, id: Option<&str>) -> crate::daemon_commands::StreamRegistration {
    let mut req = Request::new(with_rules(vec![]));
    if let Some(id) = id {
        req.metadata_mut().insert(KEY, id.parse().unwrap());
    }
    let instance = svc.instance(&req);
    svc.subscribe(req).await.unwrap();
    let commands = svc.daemon_commands();
    let (stream, _out) = commands.open_stream_with_instance(None, instance);
    assert!(commands.on_reply(stream.id(), &hello()));
    svc.sync_evidence(false);
    stream
}

#[tokio::test]
async fn tagged_stream_rejects_late_legacy_monitor_alert() {
    use crate::diagnostics::{kernel_probe::testing::FakeKernelProbe, DiagnosticsCtx};
    let (svc, _, mut rx) = rules_service(DaemonTransport::Unix);
    let ctx = Arc::new(DiagnosticsCtx::new(
        svc.liveness_handle(),
        svc.firewall_status_handle(),
        Arc::new(FakeKernelProbe::all_ok()),
        svc.alert_store_handle(),
    ));
    svc.set_diagnostics_ctx(ctx.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(
        Server::builder()
            .add_service(svc.into_server())
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener)),
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut old = UiClient::connect(format!("http://{addr}")).await.unwrap();
        old.subscribe(with_rules(vec![daemon_rule("old")]))
            .await
            .unwrap();
        let (old_tx, old_rx) = tokio::sync::mpsc::channel(4);
        old_tx.send(hello()).await.unwrap();
        let _old_stream = old
            .notifications(tokio_stream::wrappers::ReceiverStream::new(old_rx))
            .await
            .unwrap();
        while !matches!(rx.recv().await.unwrap(), ServerMessage::SetRules { .. }) {}
        let mut new = UiClient::connect(format!("http://{addr}")).await.unwrap();
        new.subscribe(tagged(with_rules(vec![daemon_rule("new")]), A))
            .await
            .unwrap();
        let (tx, inbound) = tokio::sync::mpsc::channel(4);
        tx.send(hello()).await.unwrap();
        let _stream = new
            .notifications(tagged(
                tokio_stream::wrappers::ReceiverStream::new(inbound),
                A,
            ))
            .await
            .unwrap();
        while !matches!(rx.recv().await.unwrap(), ServerMessage::SetRules { .. }) {}
        new.post_alert(fallback(A, "current")).await.unwrap();
        while !ctx
            .process_monitor()
            .is_some_and(|monitor| monitor.daemon_text.ends_with("current"))
        {
            rx.recv().await.unwrap();
        }

        let legacy = fallback(B, "old-legacy").into_inner();
        old.post_alert(legacy.clone()).await.unwrap();
        let malformed = tagged(legacy.clone(), "not-an-instance");
        old.post_alert(malformed).await.unwrap();
        let observed = ctx.process_monitor().unwrap().daemon_text;
        assert!(
            observed.ends_with("current"),
            "visible monitor report was {observed}"
        );

        // Between the watchdog's sampled outage and the next stream selection,
        // the stream can still own transport even though its evidence is hidden.
        ctx.clear_monitor_fallback_recorded_before(std::time::Instant::now());
        old.post_alert(legacy).await.unwrap();
        assert!(ctx.process_monitor().is_none());
    })
    .await
    .unwrap();
    server.abort();
}

#[tokio::test]
async fn tagged_predecessor_recovers_fallback_after_stream_rollback() {
    let (svc, _, _) = rules_service(DaemonTransport::Unix);
    let store = svc.alert_store_handle();
    let _old = connect(&svc, Some(A)).await;
    svc.post_alert(fallback(A, "A-live")).await.unwrap();
    let newest = connect(&svc, Some(B)).await;
    assert!(store.generic(GenericTopic::MonitorFallback).is_none());
    drop(newest);
    svc.sync_evidence(false);
    let pong = svc.ping(tagged(PingRequest::default(), A)).await.unwrap();
    assert_eq!(pong.metadata().get(REFRESH).unwrap(), "1");
    let topic = GenericTopic::MonitorFallback;
    assert!(store.generic(topic).unwrap().text.ends_with("A-live"));

    let legacy = connect(&svc, None).await;
    assert!(store.generic(topic).is_none());
    svc.post_alert(Request::new(fallback(A, "legacy").into_inner()))
        .await
        .unwrap();
    assert!(store.generic(topic).unwrap().text.ends_with("legacy"));
    drop(legacy);
    svc.sync_evidence(false);
    assert!(store.generic(topic).unwrap().text.ends_with("A-live"));

    let replacement = connect(&svc, Some(B)).await;
    store.clear();
    drop(replacement);
    svc.sync_evidence(false);
    assert!(
        store.generic(topic).is_none(),
        "explicit clear drops parked evidence"
    );
}
