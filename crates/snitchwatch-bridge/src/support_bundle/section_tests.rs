use super::*;

fn snapshot() -> Snapshot {
    Snapshot {
        mode: Mode::System,
        capabilities: vec!["supportBundleV1".into()],
        uptime_secs: 1,
        connected: true,
        daemon_version: Some(DaemonVersion::new(1, 8)),
        monitor: MonitorSummary::default(),
        checks: vec![DiagnosticCheck {
            kind: CheckKind::DaemonReachable,
            status: CheckStatus::Failed {
                detail: "/srv/DETAILCANARY/x".into(),
            },
        }],
        statistics: Some(Statistics {
            connections: 3,
            ..Statistics::default()
        }),
        last_ping_ago_ms: Some(7),
        gui_sessions: 2,
        grpc_peer_trusted: true,
        recording_overview: HistorySummary::snapshot(None, None),
        profiles: ProfileSummary {
            count: 1,
            active_id: Some("PROFILECANARY".into()),
            audit: None,
        },
        blocklists: BlocklistCounts {
            ok: 2,
            failed: 1,
            pending: 5,
        },
        commands: CommandCounts::default(),
        logs: Vec::new(),
    }
}

fn entry(index: i64, message: String) -> LogEntry {
    LogEntry {
        at_ms: u64::try_from(index).unwrap(),
        level: "INFO",
        target: "snitchwatch_bridge::daemon_commands",
        file: "crates/snitchwatch-bridge/src/daemon_commands.rs",
        line: 1,
        message,
        fields: [("notif", json!(index))].into(),
    }
}

fn keys(value: &Value) -> Vec<&str> {
    value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect()
}

#[test]
fn allowlisted_shape_omits_details_and_uses_fresh_profile_labels() {
    let one = build(snapshot(), None).unwrap();
    let mut input = snapshot();
    input.profiles.audit = Some(AuditSummary {
        persistent: true,
        transitions_24h: 4,
    });
    let two = build(input, None).unwrap();
    assert!(one["profiles"]["active"]
        .as_str()
        .unwrap()
        .starts_with("p:"));
    assert_ne!(one["profiles"]["active"], two["profiles"]["active"]);
    assert_eq!(
        keys(&one),
        [
            "blocklists",
            "bridge",
            "commands",
            "daemon",
            "history",
            "logRing",
            "profiles",
            "redaction",
            "transport",
            "truncated"
        ]
    );
    assert_eq!(
        keys(&one["bridge"]),
        ["capabilities", "mode", "uptimeSecs", "version"]
    );
    assert_eq!(
        keys(&one["daemon"]),
        [
            "checks",
            "connected",
            "lastPingAgoMs",
            "monitor",
            "policy",
            "statistics",
            "version"
        ]
    );
    assert_eq!(keys(&one["daemon"]["checks"][0]), ["kind", "status"]);
    assert_eq!(
        keys(&one["daemon"]["monitor"]),
        ["active", "configured", "fallback"]
    );
    assert_eq!(
        keys(&one["daemon"]["policy"]),
        ["daemonVersion", "refuseSourceNetwork"]
    );
    assert_eq!(
        keys(&one["daemon"]["statistics"]),
        [
            "accepted",
            "connections",
            "dnsResponses",
            "dropped",
            "ignored",
            "ruleHits",
            "ruleMisses",
            "rules",
            "uptime"
        ]
    );
    assert_eq!(keys(&one["transport"]), ["grpcPeerTrusted", "guiSessions"]);
    assert_eq!(
        keys(&one["history"]),
        [
            "budgetMib",
            "enabled",
            "gapRows24h",
            "health",
            "retentionDays"
        ]
    );
    assert_eq!(keys(&one["profiles"]), ["active", "count"]);
    assert_eq!(
        keys(&two["profiles"]),
        ["active", "auditPersistent", "count", "transitions24h"]
    );
    assert_eq!(keys(&one["blocklists"]), ["statuses", "subscriptions"]);
    assert_eq!(
        keys(&one["blocklists"]["statuses"]),
        ["failed", "ok", "pending"]
    );
    assert_eq!(
        keys(&one["commands"]),
        ["refused24h", "sent24h", "timedOut24h"]
    );
    assert_eq!(keys(&one["redaction"]), ["redactions", "rulesVersion"]);
    for section in [one, two] {
        let text = section.to_string();
        assert!(!text.contains("DETAILCANARY"));
        assert!(!text.contains("PROFILECANARY"));
    }
}

#[test]
fn logs_are_redacted_and_the_exact_token_is_refused() {
    let mut input = snapshot();
    input.logs = vec![entry(1, "Authorization: Basic HEADERCANARY".into())];
    let section = build(input, None).unwrap();
    assert!(!section.to_string().contains("HEADERCANARY"));
    assert_eq!(
        keys(&section["logRing"][0]),
        ["atMs", "fields", "file", "level", "line", "message", "target"]
    );
    let mut input = snapshot();
    let mut planted = entry(1, "Reviewed daemon reply".into());
    planted.fields.insert("corr", json!("TOKENCANARY"));
    input.logs = vec![planted];
    assert_eq!(build(input, Some("TOKENCANARY")), Err(Unavailable::Token));
}

#[test]
fn full_ring_is_trimmed_oldest_first_and_packed_under_the_cap() {
    let mut input = snapshot();
    input.logs = (0..500)
        .map(|index| {
            let mut entry = entry(index, "終了 ".repeat(66));
            entry.fields.insert("corr", json!("x".repeat(64)));
            entry.fields.insert("row", json!("y".repeat(64)));
            entry
        })
        .collect();
    let section = build(input, None).unwrap();
    let logs = section["logRing"].as_array().unwrap();
    assert_eq!(section["truncated"], true);
    assert!(logs[0]["atMs"].as_u64().unwrap() > 0);
    assert_eq!(logs.last().unwrap()["atMs"], 499);
    assert!(serde_json::to_vec(&section).unwrap().len() <= MAX_SECTION_BYTES);
    assert_eq!(section["transport"]["guiSessions"], 2);
}
