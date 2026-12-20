use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{valid_request_id, ClientMessage, IntentDecodeError};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum SupportBundleOutcome {
    Section { section: Value },
    Busy,
    Unavailable,
}

pub(super) fn decode_fields(
    fields: Vec<(String, Value)>,
    nested_duplicate: bool,
) -> Result<ClientMessage, IntentDecodeError> {
    let invalid = IntentDecodeError {
        modern: true,
        export: None,
        history_control: false,
        history_api: false,
        threat_feeds: false,
        profile_audit: false,
        process_details: false,
        request_id: None,
    };
    let mut request_id = None;
    let mut action = false;
    if nested_duplicate {
        return Err(invalid);
    }
    for (key, value) in fields {
        match (key.as_str(), value) {
            ("action", Value::String(name)) if !action && name == "supportBundle" => action = true,
            ("requestId", Value::String(id)) if request_id.is_none() && valid_request_id(&id) => {
                request_id = Some(id);
            }
            _ => return Err(invalid),
        }
    }
    let request_id = request_id.filter(|_| action).ok_or(invalid)?;
    Ok(ClientMessage::SupportBundle {
        request_id,
        sender_uid: None,
        reply: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn support_bundle_wire_shape_and_debug_are_private() {
        let request: ClientMessage =
            serde_json::from_str(r#"{"action":"supportBundle","requestId":"sb-12"}"#).unwrap();
        assert!(matches!(
            &request,
            ClientMessage::SupportBundle {
                sender_uid: None,
                reply: None,
                ..
            }
        ));
        assert_eq!(format!("{request:?}"), "ClientMessage(SupportBundle)");
        assert_eq!(request.request_id(), Some("sb-12"));
        let response = super::super::ServerMessage::SupportBundle {
            request_id: "sb-12".into(),
            outcome: SupportBundleOutcome::Section {
                section: serde_json::json!({"bridge": {}}),
            },
        };
        assert_eq!(format!("{response:?}"), "ServerMessage(SupportBundle)");
        assert_eq!(
            serde_json::to_value(&response).unwrap(),
            serde_json::json!({
                "action":"supportBundle", "requestId":"sb-12", "outcome":"section", "section":{"bridge":{}},
            })
        );
        for bad in [
            r#"{"action":"supportBundle","requestId":"invalid id"}"#,
            r#"{"action":"supportBundle","requestId":"sb-12","senderUid":42}"#,
            r#"{"action":"supportBundle","requestId":"sb-12","requestId":"other"}"#,
        ] {
            assert!(serde_json::from_str::<ClientMessage>(bad).is_err(), "{bad}");
        }
    }
}
