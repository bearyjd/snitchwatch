//! The hook in `ping` and `ask_rule`: each NEW connection destination is
//! checked once the service is on, never changes what either call does, and
//! costs nothing when the service is absent or off.

use super::*;
use crate::threat_feeds::service::ThreatFeeds;
use crate::threat_feeds::test_support::FakeFetcher;
use snitchwatch_proto::protocol::{Event, Operator, Statistics};

fn service_with(
    threat: Option<Arc<ThreatFeeds>>,
) -> (UiService, broadcast::Receiver<ServerMessage>) {
    let (tx, rx) = broadcast::channel(64);
    let svc = UiService::new(
        Arc::new(Mutex::new(ConnectionCache::new(64))),
        tx,
        Arc::new(TrayStatePublisher::new()),
        Arc::new(NoticeBus::new()),
        Arc::new(FilterPause::new()),
    );
    let svc = match threat {
        Some(threat) => svc.with_threat_feeds(threat),
        None => svc,
    };
    (svc, rx)
}

async fn loaded() -> Arc<ThreatFeeds> {
    let threat = ThreatFeeds::new(FakeFetcher::healthy(), None);
    threat.enable().await.unwrap();
    threat.tick().await;
    threat
}

fn connection(ip: &str) -> Connection {
    Connection {
        protocol: "tcp".into(),
        dst_host: "c2.example".into(),
        dst_ip: ip.into(),
        dst_port: 443,
        process_path: "/usr/bin/curl".into(),
        ..Default::default()
    }
}

fn event(ip: &str) -> Event {
    Event {
        connection: Some(connection(ip)),
        rule: Some(Rule {
            name: "allow-curl".into(),
            action: "allow".into(),
            duration: "always".into(),
            enabled: true,
            operator: Some(Operator {
                r#type: "simple".into(),
                operand: "process.path".into(),
                data: "/usr/bin/curl".into(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        unixnano: 1_700_000_000_000_000_000,
        ..Default::default()
    }
}

async fn ping(svc: &UiService, events: Vec<Event>) {
    svc.ping(Request::new(PingRequest {
        id: 1,
        stats: Some(Statistics {
            events,
            uptime: 5,
            ..Default::default()
        }),
    }))
    .await
    .unwrap();
}

#[tokio::test]
async fn a_ping_event_to_a_listed_address_becomes_a_finding_and_the_row_still_goes_out() {
    let threat = loaded().await;
    let (svc, mut rx) = service_with(Some(threat.clone()));
    ping(&svc, vec![event("50.16.16.211"), event("93.184.216.34")]).await;
    let found = threat.findings();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].connection.dst_ip, "50.16.16.211");
    assert_eq!(found[0].connection.action.as_deref(), Some("allow"));
    assert_eq!(found[0].connection.process, "curl");
    let rows = loop {
        if let ServerMessage::InsertConnectionRows { rows } = rx.try_recv().unwrap() {
            break rows;
        }
    };
    assert_eq!(rows.len(), 2, "both connections are still shown");
}

#[tokio::test]
async fn a_prompted_connection_is_checked_too_even_with_no_gui_to_ask() {
    let threat = loaded().await;
    let (svc, _rx) = service_with(Some(threat.clone()));
    let refused = svc.ask_rule(Request::new(connection("203.0.113.9"))).await;
    assert!(refused.is_err(), "no authenticated GUI: the daemon decides");
    assert!(
        threat.findings().is_empty(),
        "an unlisted address is not a finding"
    );
    let _ = svc.ask_rule(Request::new(connection("1.10.20.5"))).await;
    let found = threat.findings();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].matched_entry, "1.10.16.0/20");
    assert_eq!(
        found[0].connection.action, None,
        "still undecided when seen"
    );
}

#[tokio::test]
async fn off_or_absent_the_hook_changes_nothing() {
    let off = ThreatFeeds::new(FakeFetcher::healthy(), None);
    let (svc, mut rx) = service_with(Some(off.clone()));
    ping(&svc, vec![event("50.16.16.211")]).await;
    assert!(off.findings().is_empty());
    assert!(matches!(
        rx.try_recv().unwrap(),
        ServerMessage::InsertConnectionRows { .. }
    ));

    let (svc, mut rx) = service_with(None);
    ping(&svc, vec![event("50.16.16.211")]).await;
    assert!(matches!(
        rx.try_recv().unwrap(),
        ServerMessage::InsertConnectionRows { .. }
    ));
}
