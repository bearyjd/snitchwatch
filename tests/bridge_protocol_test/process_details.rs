use super::*;
use serde_json::Value;
use snitchwatch_bridge::process_details::{CONSENT_TEXT_ID, FILE_NAME};
use snitchwatch_bridge_cli::{run_with_options, RunOptions, Storage};
use std::os::unix::fs::MetadataExt;

type Client = WebSocketStream<UnixStream>;

async fn wait_action(ws: &mut Client, action: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            let message = ws.next().await.unwrap().unwrap();
            if let Message::Text(text) = message {
                assert!(!text.contains("ARGSECRETCANARY"));
                assert!(!text.contains("ENVCANARY"));
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["action"] == action {
                    return value;
                }
                assert_ne!(
                    value["action"], "processDetails",
                    "unexpected private reply"
                );
            }
        }
    })
    .await
    .unwrap()
}

async fn request(ws: &mut Client, body: Value) -> Value {
    let id = body["requestId"].clone();
    ws.send(Message::Text(body.to_string())).await.unwrap();
    let response = wait_action(ws, "processDetails").await;
    assert_eq!(response["requestId"], id);
    // The client's real decoder also needs to accept the reply.
    let _: ServerMessage = serde_json::from_value(response.clone()).unwrap();
    response
}

async fn ask(ws: &mut Client, grpc: &std::path::Path, uid: u32) -> Value {
    let grpc = grpc.to_owned();
    let pending = tokio::spawn(async move {
        let mut daemon = MockOpensnitchd::connect_unix(&grpc).await.unwrap();
        daemon
            .ask_rule(Connection {
                user_id: uid,
                process_id: 42,
                process_path: "/usr/bin/curl".into(),
                process_args: vec!["curl".into(), "--token=ARGSECRETCANARY".into()],
                process_cwd: "/home/fixture/work".into(),
                process_env: [("SECRET".into(), "ENVCANARY".into())].into(),
                dst_host: "example.test".into(),
                dst_ip: "192.0.2.1".into(),
                dst_port: 443,
                protocol: "tcp".into(),
                ..Default::default()
            })
            .await
            .unwrap()
    });
    let row = wait_action(ws, "insertConnectionRows").await["rows"][0].clone();
    ws.send(Message::Text(
        json!({
            "action": "setVerdict", "rowId": row["id"], "verdict": "allow",
            "scope": "this_host", "remember": false,
        })
        .to_string(),
    ))
    .await
    .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(4), pending)
            .await
            .unwrap()
            .unwrap()
            .action,
        "allow"
    );
    row
}

#[tokio::test]
async fn process_details_are_opt_in_owner_scoped_and_private() {
    let runtime = tempfile::tempdir().unwrap();
    let state_dir = runtime.path().join("state");
    std::fs::create_dir(&state_dir).unwrap();
    let uid = std::fs::metadata(&state_dir).unwrap().uid();
    let mut options = RunOptions::in_process();
    options.storage = Storage::Persistent(state_dir.clone());
    let bridge = run_with_options(BridgeConfig::user_unix_for_tests(runtime.path()), options)
        .await
        .unwrap();
    let grpc = bridge.grpc_endpoint.unix_path().unwrap();
    let mut first = connect_stream(&bridge.ws_socket_path, bridge.ws_token.as_str()).await;
    let mut second = connect_stream(&bridge.ws_socket_path, bridge.ws_token.as_str()).await;

    let mut off_row = ask(&mut first, grpc, uid).await;
    let off = request(
        &mut first,
        json!({
            "action": "processDetails", "requestId": "off", "rowId": off_row["id"],
        }),
    )
    .await;
    assert_eq!(off["outcome"], "off");

    let enabled = request(&mut first, json!({
        "action": "processDetailsEnable", "requestId": "enable", "consentTextId": CONSENT_TEXT_ID,
    })).await;
    assert_eq!(enabled["outcome"], "settings");
    assert_eq!(enabled["enabled"], true);
    assert_eq!(enabled["consent"]["acceptedByUid"], uid);
    assert_eq!(enabled["persistent"], true);
    let before = request(
        &mut first,
        json!({
            "action": "processDetails", "requestId": "before", "rowId": off_row["id"],
        }),
    )
    .await;
    assert_eq!(before["outcome"], "notRetained");

    let mut on_row = ask(&mut first, grpc, uid).await;
    let own_id = on_row["id"].clone();
    for row in [&mut off_row, &mut on_row] {
        let row = row.as_object_mut().unwrap();
        for generated in ["id", "startedAtMs", "answerDeadlineMs"] {
            row.remove(generated);
        }
    }
    assert_eq!(off_row, on_row, "capture does not change the live row");
    let owner = request(
        &mut first,
        json!({
            "action": "processDetails", "requestId": "owner", "rowId": own_id,
        }),
    )
    .await;
    assert_eq!(owner["outcome"], "details");
    assert_eq!(
        owner["details"]["args"],
        json!(["curl", "--token=[redacted]"])
    );

    let other_row = ask(&mut first, grpc, uid + 1).await;
    let other = request(
        &mut first,
        json!({
            "action": "processDetails", "requestId": "other", "rowId": other_row["id"],
        }),
    )
    .await;
    assert_eq!(other["outcome"], "details");
    assert_eq!(
        other["details"]["withheld"],
        json!(["args:otherUser", "cwd:otherUser", "tree:otherUser"])
    );
    assert!(other["details"].get("args").is_none());

    // Pending broadcasts can precede this reply. A leaked reply from the
    // first connection would fail the request ID check.
    let second_reply = request(
        &mut second,
        json!({
            "action": "processDetailsSettings", "requestId": "second",
        }),
    )
    .await;
    assert_eq!(second_reply["enabled"], true);

    let disabled = request(
        &mut first,
        json!({
            "action": "processDetailsDisable", "requestId": "disable",
        }),
    )
    .await;
    assert_eq!(disabled["enabled"], false);
    assert_eq!(
        std::fs::read_to_string(state_dir.join(FILE_NAME)).unwrap(),
        r#"{"v":1,"enabled":false}"#
    );
    bridge.shutdown();
}
