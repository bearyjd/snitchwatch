use super::*;

#[test]
fn process_details_wire_is_strict_and_debug_is_content_free() {
    let frame = r#"{"action":"processDetails","requestId":"pd-1","rowId":"ask-1"}"#;
    let message = decode_client_message(frame).unwrap();
    assert_eq!(message.request_id(), Some("pd-1"));
    assert_eq!(format!("{message:?}"), "ClientMessage(ProcessDetails)");
    for invalid in [
        r#"{"action":"processDetails","requestId":"pd-1","rowId":"ask-1","senderUid":0}"#,
        r#"{"action":"processDetails","requestId":"pd-1","rowId":"ask-1","rowId":"ask-2"}"#,
        r#"{"action":"processDetails","requestId":"pd-1","rowId":"ask/1"}"#,
        r#"{"action":"processDetailsEnable","requestId":"pd-1","consentTextId":"wrong"}"#,
    ] {
        let error = decode_client_message(invalid).unwrap_err();
        assert!(error.process_details);
        assert_eq!(error.request_id.as_deref(), Some("pd-1"));
    }
    let reply = ServerMessage::ProcessDetails {
        request_id: "pd-1".into(),
        outcome: ProcessDetailsOutcome::Off,
    };
    assert_eq!(format!("{reply:?}"), "ServerMessage(ProcessDetails)");
    assert_eq!(
        serde_json::to_value(reply).unwrap(),
        serde_json::json!({
            "action": "processDetails", "requestId": "pd-1", "outcome": "off"
        })
    );
}
