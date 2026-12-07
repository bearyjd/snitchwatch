use super::*;

fn change(port: &str, protocol: &str) -> Change {
    Change {
        scope: Scope::Live,
        zone: "public".to_string(),
        operation: Operation::Add,
        entry: Entry::Port {
            port: port.to_string(),
            protocol: protocol.to_string(),
        },
    }
}

fn method_error(name: &str, detail: &str) -> FirewallError {
    let request = zbus::Message::method_call(ROOT, "addPort")
        .unwrap()
        .build(&())
        .unwrap();
    FirewallError::from(zbus::Error::MethodError(
        name.to_owned().try_into().unwrap(),
        Some(detail.to_string()),
        request,
    ))
}

#[test]
fn transport_and_unexpected_daemon_errors_leave_edits_unverified() {
    for name in [
        "org.freedesktop.DBus.Error.NoReply",
        "org.freedesktop.DBus.Error.Timeout",
        "org.freedesktop.DBus.Error.Disconnected",
        "org.fedoraproject.FirewallD1.Exception",
    ] {
        assert!(matches!(
            edit_error(method_error(name, "unexpected failure")),
            FirewallError::Unverified(_)
        ));
    }
    let daemon_rejection = method_error(
        "org.fedoraproject.FirewallD1.Exception",
        "ALREADY_ENABLED: 53",
    );
    assert!(matches!(
        edit_error(daemon_rejection),
        FirewallError::Dbus(_)
    ));
    let access_denied = method_error("org.freedesktop.DBus.Error.AccessDenied", "canceled");
    assert!(matches!(
        edit_error(access_denied),
        FirewallError::Denied(_)
    ));
}

#[test]
fn only_unknown_policy_methods_or_interfaces_are_treated_as_unsupported() {
    for name in [
        "org.freedesktop.DBus.Error.UnknownMethod",
        "org.freedesktop.DBus.Error.UnknownInterface",
    ] {
        assert!(unsupported_method(&method_error(name, "")));
    }
    for name in [
        "org.freedesktop.DBus.Error.AccessDenied",
        "org.freedesktop.DBus.Error.NoReply",
        "org.fedoraproject.FirewallD1.Exception",
    ] {
        assert!(!unsupported_method(&method_error(name, "")));
    }
}

#[test]
fn active_zones_and_policies_use_nested_binding_dictionaries() {
    use zbus::zvariant::Type;

    assert_eq!(ActiveBindings::SIGNATURE.to_string(), "a{sa{sas}}");
}

#[test]
fn accepts_and_normalizes_only_valid_ports() {
    let mut valid = change(" 0053-0053 ", " UDP ");
    normalize(&mut valid).unwrap();
    assert_eq!(valid, change("53", "udp"));
    for invalid in ["0", "65536", "80-79", "80-81-82", "https", ""] {
        assert!(normalize(&mut change(invalid, "tcp")).is_err(), "{invalid}");
    }
    assert!(normalize(&mut change("443", "icmp")).is_err());
}

fn test_zone() -> Zone {
    Zone {
        name: "public".to_string(),
        description: String::new(),
        target: String::new(),
        active: false,
        masquerade: false,
        forward: false,
        interfaces: vec![],
        sources: vec![],
        services: vec![],
        rich_rules: vec![],
        ports: vec![Port {
            port: "100-200".to_string(),
            protocol: "tcp".to_string(),
        }],
        forward_ports: vec![],
        protocols: vec![],
        source_ports: vec![],
        icmp_blocks: vec![],
        icmp_block_inversion: false,
        ingress_priority: 0,
        egress_priority: 0,
    }
}

#[test]
fn checks_entire_range_after_firewalld_coalesces_or_splits_it() {
    let mut zone = test_zone();
    let mut update = change("120-130", "tcp");
    assert!(matches_requested_state(&zone, &update));
    update.operation = Operation::Remove;
    zone.ports[0].port = "100-123".to_string();
    assert!(!matches_requested_state(&zone, &update));
    zone.ports[0].port = "100-119".to_string();
    assert!(matches_requested_state(&zone, &update));
}

struct FakeLiveZone(tokio::sync::mpsc::UnboundedSender<(String, String, String, i32)>);

#[zbus::interface(name = "org.fedoraproject.FirewallD1.zone")]
impl FakeLiveZone {
    #[zbus(name = "addPort")]
    fn add_port(&self, zone: String, port: String, protocol: String, timeout: i32) -> String {
        self.0
            .send((zone.clone(), port, protocol, timeout))
            .unwrap();
        zone
    }
}

struct FakeSavedZone(tokio::sync::mpsc::UnboundedSender<String>);

#[zbus::interface(name = "org.fedoraproject.FirewallD1.config.zone")]
impl FakeSavedZone {
    #[zbus(name = "removeService")]
    fn remove_service(&self, service: String) {
        self.0.send(service).unwrap();
    }
}

struct FakeConfig;

#[zbus::interface(name = "org.fedoraproject.FirewallD1.config")]
impl FakeConfig {
    #[zbus(name = "getZoneNames")]
    fn zone_names(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(name = "getServiceNames")]
    fn service_names(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(name = "getPolicyNames")]
    fn policy_names(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(property, name = "DefaultZone")]
    fn default_zone(&self) -> zbus::fdo::Result<String> {
        Err(zbus::fdo::Error::AccessDenied(
            "DefaultZone requires write authorization".into(),
        ))
    }
}

#[tokio::test]
async fn saved_snapshot_and_edits_use_the_pinned_daemon() {
    let Some(bus) = crate::notification_signals::bus_tests::PrivateBus::start() else {
        return;
    };
    const SAVED_PATH: &str = "/org/fedoraproject/FirewallD1/config/zone/7";
    let (live_tx, mut live_rx) = tokio::sync::mpsc::unbounded_channel();
    let (saved_tx, mut saved_rx) = tokio::sync::mpsc::unbounded_channel();
    // The mock owns only its unique name. A call addressed to the well-known
    // firewalld name or wrong scope therefore fails on this private bus.
    let server = zbus::connection::Builder::address(bus.address())
        .unwrap()
        .serve_at(ROOT, FakeLiveZone(live_tx))
        .unwrap()
        .serve_at(CONFIG_PATH, FakeConfig)
        .unwrap()
        .serve_at(SAVED_PATH, FakeSavedZone(saved_tx))
        .unwrap()
        .build()
        .await
        .unwrap();
    let owner = server.unique_name().unwrap().to_string();
    let firewalld = Firewalld {
        connection: zbus::connection::Builder::address(bus.address())
            .unwrap()
            .method_timeout(Duration::from_secs(5))
            .build()
            .await
            .unwrap(),
        owner: owner.clone(),
    };
    let snapshot = firewalld.snapshot(Scope::Saved).await.unwrap();
    assert!(snapshot.default_zone.is_empty());

    let mut preview = Preview {
        change: change("120-130", "tcp"),
        zone: test_zone(),
        default_zone: "home".to_string(),
        service: None,
        owner,
        saved_path: None,
        live_bindings: None,
    };
    firewalld.edit(&preview).await.unwrap();
    assert_eq!(
        live_rx.try_recv().unwrap(),
        ("public".into(), "120-130".into(), "tcp".into(), 0)
    );
    assert!(saved_rx.try_recv().is_err());

    preview.change.scope = Scope::Saved;
    preview.change.operation = Operation::Remove;
    preview.change.entry = Entry::Service("ssh".to_string());
    preview.saved_path = Some(OwnedObjectPath::try_from(SAVED_PATH).unwrap());
    firewalld.edit(&preview).await.unwrap();
    assert_eq!(saved_rx.try_recv().unwrap(), "ssh");
    assert!(live_rx.try_recv().is_err());
}
