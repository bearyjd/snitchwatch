use super::*;
use serde_json::Value;
use snitchwatch_bridge::ws_messages::{
    ProfileAuditOutcome, PROFILE_AUDIT_NETWORKS_CONSENT_TEXT_ID,
};
use snitchwatch_bridge_cli::{run_with_options, GrpcListen, RunOptions, Storage};
use std::os::unix::fs::MetadataExt;

type Client = WebSocketStream<UnixStream>;

async fn request(ws: &mut Client, body: Value) -> Value {
    let id = body["requestId"].clone();
    ws.send(Message::Text(body.to_string())).await.unwrap();
    wait_for_reply(ws, id).await
}

async fn wait_for_reply(ws: &mut Client, id: Value) -> Value {
    tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            if let Message::Text(text) = ws.next().await.unwrap().unwrap() {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["action"] == "profileAudit" {
                    assert_eq!(value["requestId"], id);
                    return value;
                }
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn profile_audit_replies_are_private_and_writer_backed() {
    let runtime = tempfile::tempdir().unwrap();
    let state = runtime.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let cfg = BridgeConfig {
        grpc_listen: GrpcListen::UserUnix(runtime.path().join("g").join("daemon.sock")),
        ws_socket_path: runtime.path().join("w").join("bridge.sock"),
        cache_capacity: 64,
    };
    let mut options = RunOptions::in_process();
    options.storage = Storage::Persistent(state.clone());
    let bridge = run_with_options(cfg, options).await.unwrap();
    let mut first = connect_stream(&bridge.ws_socket_path, bridge.ws_token.as_str()).await;
    let mut second = connect_stream(&bridge.ws_socket_path, bridge.ws_token.as_str()).await;
    let owner_uid = std::fs::metadata(&state).unwrap().uid();

    let bad = request(
        &mut first,
        json!({"action": "profileAudit", "requestId": "bad", "limit": 101}),
    )
    .await;
    assert_eq!(bad["outcome"], "invalidRequest");
    let clear = request(
        &mut first,
        json!({"action": "profileAuditClear", "requestId": "clear"}),
    )
    .await;
    assert_eq!(clear["outcome"], "cleared");
    assert_eq!(clear["cleared"], true);
    let page = request(
        &mut first,
        json!({"action": "profileAudit", "requestId": "first"}),
    )
    .await;
    assert_eq!(page["outcome"], "page");
    assert_eq!(page["persistent"], true);
    assert_eq!(page["recordsKept"], 200);
    assert_eq!(page["maxAgeDays"], 90);
    assert_eq!(page["networkSettings"]["enabled"], false);
    let records = page["records"].as_array().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["kind"], "cleared");
    assert_eq!(records[0]["actorUid"], owner_uid);
    let audit_path = state.join(snitchwatch_bridge::profiles::audit::AUDIT_FILE_NAME);
    assert!(audit_path.is_file());

    // If any preceding response was broadcast, this helper fails on its
    // request ID before it can accept the second connection's own reply.
    let page = request(
        &mut second,
        json!({"action": "profileAudit", "requestId": "second"}),
    )
    .await;
    assert!(matches!(
        serde_json::from_value::<ServerMessage>(page).unwrap(),
        ServerMessage::ProfileAudit {
            outcome: ProfileAuditOutcome::Page { .. },
            ..
        }
    ));

    let enabled = request(
        &mut first,
        json!({
            "action": "profileAuditNetworks", "requestId": "enabled", "enabled": true,
            "consentTextId": PROFILE_AUDIT_NETWORKS_CONSENT_TEXT_ID,
        }),
    )
    .await;
    assert_eq!(enabled["outcome"], "networks");
    assert_eq!(enabled["enabled"], true);
    assert_eq!(
        enabled["consent"]["textId"],
        PROFILE_AUDIT_NETWORKS_CONSENT_TEXT_ID
    );
    assert_eq!(enabled["consent"]["acceptedByUid"], owner_uid);
    assert!(enabled["erased"].is_null());
    let informed = request(
        &mut second,
        json!({"action": "profileAudit", "requestId": "consent"}),
    )
    .await;
    assert_eq!(informed["networkSettings"]["enabled"], true);
    assert_eq!(
        informed["networkSettings"]["consent"]["acceptedByUid"],
        owner_uid
    );

    let disabled = request(
        &mut first,
        json!({
            "action": "profileAuditNetworks", "requestId": "disabled", "enabled": false,
        }),
    )
    .await;
    assert_eq!(disabled["outcome"], "networks");
    assert_eq!(disabled["enabled"], false);
    assert_eq!(disabled["erased"], true);

    let last = request(
        &mut second,
        json!({"action": "profileAudit", "requestId": "last"}),
    )
    .await;
    assert_eq!(last["outcome"], "page");
    bridge.shutdown();
}

#[tokio::test]
async fn profile_audit_records_restored_startup_and_manual_switches() {
    use snitchwatch_bridge::profiles::store::{Profile, ProfileStore};

    let runtime = tempfile::tempdir().unwrap();
    let state = runtime.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let uid = std::fs::metadata(&state).unwrap().uid();
    {
        let store = ProfileStore::open(&state.join("profiles.sqlite3")).unwrap();
        for (id, name, active) in [("home", "Home", true), ("office", "Office", false)] {
            store
                .upsert_profile(&Profile {
                    id: id.into(),
                    name: name.into(),
                    active,
                    network_matchers: vec![],
                    rules: vec![],
                })
                .unwrap();
        }
    }
    let config = BridgeConfig {
        grpc_listen: GrpcListen::UserUnix(runtime.path().join("g").join("daemon.sock")),
        ws_socket_path: runtime.path().join("w").join("bridge.sock"),
        cache_capacity: 64,
    };
    let mut options = RunOptions::in_process();
    options.storage = Storage::Persistent(state);
    let bridge = run_with_options(config, options).await.unwrap();
    let mut ws = connect_stream(&bridge.ws_socket_path, bridge.ws_token.as_str()).await;
    let startup = request(
        &mut ws,
        json!({"action": "profileAudit", "requestId": "startup"}),
    )
    .await;
    let records = startup["records"].as_array().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["kind"], "startup");
    assert_eq!(records[0]["trigger"], "startup");
    assert_eq!(records[0]["to"], json!({"id": "home", "name": "Home"}));
    assert_eq!(records[0]["actorUid"], Value::Null);
    assert_eq!(records[0]["network"], Value::Null);
    let startup_record = &records[0];

    for id in ["office", "office"] {
        ws.send(Message::Text(
            json!({"action": "activateProfile", "id": id}).to_string(),
        ))
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let ServerMessage::ProfileChanged {
                    active_profile_id: active,
                } = next_server_message(&mut ws).await
                {
                    assert_eq!(active.as_deref(), Some(id));
                    break;
                }
            }
        })
        .await
        .unwrap();
    }
    let page = request(
        &mut ws,
        json!({"action": "profileAudit", "requestId": "changed"}),
    )
    .await;
    let records = page["records"].as_array().unwrap();
    let (summaries, transitions): (Vec<_>, Vec<_>) = records
        .iter()
        .partition(|record| record["kind"] == "enforced");
    assert_eq!(transitions.len(), 2);
    let activated = transitions[0];
    assert_eq!(activated["kind"], "activated");
    assert_eq!(activated["trigger"], "manual");
    assert_eq!(activated["actorUid"], uid);
    assert_eq!(activated["from"], json!({"id": "home", "name": "Home"}));
    assert_eq!(activated["to"], json!({"id": "office", "name": "Office"}));
    assert_eq!(transitions[1], startup_record);
    assert!(activated["seq"].as_u64().unwrap() > startup_record["seq"].as_u64().unwrap());

    // The profile's rule list is empty, so a pass can settle before this
    // read. Re-activation must not add another activation or summary.
    assert!(summaries.len() <= 1);
    if let Some(summary) = summaries.first() {
        assert!(summary["seq"].as_u64().unwrap() > activated["seq"].as_u64().unwrap());
        assert_eq!(summary["trigger"], "enforcement");
        assert_eq!(summary["to"], activated["to"]);
        assert_eq!(
            summary["enforcement"],
            json!({
                "installed": 0, "notEnforced": 0, "pending": 0
            })
        );
    }
    bridge.shutdown();
}
