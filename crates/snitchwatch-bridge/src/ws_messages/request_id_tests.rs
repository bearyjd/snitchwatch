use super::super::decode_client_message;
use crate::ws_messages::ClientMessage;
use serde_json::json;

fn decode(frame: serde_json::Value) -> ClientMessage {
    decode_client_message(&frame.to_string()).expect("decodes")
}

/// The accessor's name is the wire's `action`, and the id is the sent one.
#[test]
fn request_id_and_action_follow_the_wire_for_each_group() {
    let with_id: [(&str, serde_json::Value); 7] = [
        ("historyStatus", json!({})),
        ("threatFeedsStatus", json!({})),
        ("exportRules", json!({})),
        ("addRule", json!({"rule": {}})),
        ("deleteRule", json!({"ruleId": "x"})),
        (
            "createProfile",
            json!({"id": "a", "name": "A", "networkMatchers": []}),
        ),
        ("setCuratedDefaults", json!({"ids": [], "on": true})),
    ];
    for (action, mut body) in with_id {
        body["action"] = action.into();
        body["requestId"] = "t-abc-1".into();
        let message = decode(body);
        assert_eq!(message.action(), action);
        assert_eq!(message.request_id(), Some("t-abc-1"), "{action}");
    }
}

#[test]
fn a_message_without_a_request_id_field_reports_none() {
    for frame in [
        json!({"action": "addRule", "rule": {}}),
        json!({"action": "activateProfile", "id": "home"}),
        json!({"action": "setFilteringPaused", "paused": true}),
        json!({"action": "undo"}),
        json!({"action": "requestSnapshot"}),
        json!({"action": "setVerdict", "rowId": "ask-1", "verdict": "allow", "scope": "this_host"}),
    ] {
        let action = frame["action"].as_str().unwrap().to_owned();
        let message = decode(frame);
        assert_eq!(message.action(), action);
        assert_eq!(message.request_id(), None, "{action}");
    }
}

/// An invalid id is reported as sent: `valid_request_id` is the caller's
/// check, so the accessor never hides what the client wrote.
#[test]
fn the_accessor_reports_the_id_as_sent_even_when_it_is_invalid() {
    let message = ClientMessage::AddRule {
        rule: json!({}),
        request_id: Some("has space".into()),
        reply: None,
    };
    assert_eq!(message.request_id(), Some("has space"));
}
