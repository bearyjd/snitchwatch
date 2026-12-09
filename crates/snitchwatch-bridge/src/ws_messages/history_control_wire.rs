//! GUI WebSocket history control wire types. Tokens remain exact in JSON
//! clients that cannot represent every u64 as a number.

use serde::{Deserialize, Serialize};

use super::{ClientMessage, valid_request_id};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct HistoryControlToken(pub(crate) u64);

impl Serialize for HistoryControlToken {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format!("{:016x}", self.0))
    }
}

impl<'de> Deserialize<'de> for HistoryControlToken {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let token = String::deserialize(deserializer)?;
        if token.len() != 16
            || !token
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(serde::de::Error::custom("invalid history preview token"));
        }
        u64::from_str_radix(&token, 16)
            .map(Self)
            .map_err(|_| serde::de::Error::custom("invalid history preview token"))
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HistoryControlOutcome {
    Previewed {
        token: HistoryControlToken,
        count: u64,
        from_ms: Option<i64>,
        to_ms: Option<i64>,
        approx_bytes: u64,
        leftover: bool,
    },
    Cleared,
    Deleted,
    InvalidRequest,
    Busy,
    Unavailable,
    StaleToken,
    Changed,
    TooManyCarried,
    /// The requested operation failed. This does not describe any prior or
    /// ancillary cleanup.
    Failed,
    RollbackFailed,
    Incomplete,
    DataLeft,
    ClearedNotResumed {
        kept: usize,
    },
    ClearedNotDurable,
    ClearedWithWarnings,
    OutcomeUnknown,
}

pub(super) fn is_request(action: &str) -> bool {
    matches!(action, "historyPreview" | "historyClear" | "historyDelete")
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum RequestDto {
    #[serde(rename = "historyPreview")]
    Preview { request_id: String },
    #[serde(rename = "historyClear")]
    Clear {
        request_id: String,
        token: HistoryControlToken,
    },
    #[serde(rename = "historyDelete")]
    Delete {
        request_id: String,
        token: HistoryControlToken,
    },
}

pub(super) fn decode_fields(
    fields: Vec<(String, serde_json::Value)>,
    nested_duplicate: bool,
) -> Result<ClientMessage, super::IntentDecodeError> {
    let error = super::IntentDecodeError {
        modern: true,
        export: None,
        history_control: true,
        history_api: false,
        request_id: super::curated_wire::request_id(&fields),
    };
    if nested_duplicate {
        return Err(error);
    }
    let mut map = serde_json::Map::new();
    for (key, value) in fields {
        if map.insert(key, value).is_some() {
            return Err(error);
        }
    }
    match serde_json::from_value::<RequestDto>(serde_json::Value::Object(map)) {
        Ok(RequestDto::Preview { request_id }) if valid_request_id(&request_id) => {
            Ok(ClientMessage::HistoryPreview { request_id })
        }
        Ok(RequestDto::Clear { request_id, token }) if valid_request_id(&request_id) => {
            Ok(ClientMessage::HistoryClear { request_id, token })
        }
        Ok(RequestDto::Delete { request_id, token }) if valid_request_id(&request_id) => {
            Ok(ClientMessage::HistoryDelete { request_id, token })
        }
        _ => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ws_messages::{ServerMessage, decode_client_message};

    #[test]
    fn requests_are_strict_for_text_and_programmatic_deserialization() {
        let valid = r#"{"action":"historyClear","requestId":"r-1","token":"0123456789abcdef"}"#;
        assert!(matches!(
            decode_client_message(valid),
            Ok(ClientMessage::HistoryClear { .. })
        ));
        for invalid in [
            r#"{"action":"historyClear","requestId":"r-1","token":"0123456789ABCDEF"}"#,
            r#"{"action":"historyClear","requestId":"r-1","token":"0123456789abcde"}"#,
            r#"{"action":"historyClear","requestId":"r-1","token":"0123456789abcdeg"}"#,
            r#"{"action":"historyClear","requestId":"r-1","token":12345}"#,
            r#"{"action":"historyClear","requestId":"r-1","token":"0123456789abcdef","token":"0101010101010101"}"#,
            r#"{"action":"historyPreview","action":"undo","requestId":"r-1"}"#,
            r#"{"action":"historyPreview","requestId":"r-1","owner":"fake"}"#,
            r#"{"action":"historyPreview","requestId":"r-1","replyTo":"someone"}"#,
            r#"{"action":"historyPreview","requestId":"r-1","token":"0123456789abcdef"}"#,
            r#"{"action":"historyPreview","requestId":"."}"#,
            r#"{"action":"historyPreview","requestId":"r-1","requestId":"r-2"}"#,
            r#"{"action":"historyPreview"}"#,
        ] {
            let error = decode_client_message(invalid).unwrap_err();
            assert!(error.history_control, "{invalid}");
            assert!(
                serde_json::from_str::<ClientMessage>(invalid).is_err(),
                "{invalid}"
            );
        }
        let oversized = format!(
            "{valid}{}",
            " ".repeat(super::super::curated_wire::MAX_INTENT_MESSAGE_BYTES)
        );
        let error = decode_client_message(&oversized).unwrap_err();
        assert!(error.history_control);
        assert_eq!(error.request_id.as_deref(), Some("r-1"));
    }

    #[test]
    fn wire_tokens_round_trip_without_debug_exposure() {
        let message = ServerMessage::HistoryControlResult {
            request_id: "correlation".into(),
            outcome: HistoryControlOutcome::Previewed {
                token: HistoryControlToken(u64::MAX),
                count: 1,
                from_ms: Some(10),
                to_ms: Some(10),
                approx_bytes: 4096,
                leftover: false,
            },
        };
        let wire = serde_json::to_value(&message).unwrap();
        assert_eq!(wire["action"], "historyControlResult");
        assert_eq!(wire["outcome"], "previewed");
        assert_eq!(wire["token"], "ffffffffffffffff");
        assert_eq!(wire["requestId"], "correlation");
        assert_eq!(wire["fromMs"], 10);
        assert_eq!(wire["approxBytes"], 4096);
        assert_eq!(
            serde_json::from_value::<ServerMessage>(wire).unwrap(),
            message
        );
        assert!(!format!("{message:?}").contains("correlation"));
        let confirm = decode_client_message(
            r#"{"action":"historyDelete","requestId":"confirm","token":"ffffffffffffffff"}"#,
        )
        .unwrap();
        assert!(!format!("{confirm:?}").contains("ffffffffffffffff"));
    }
}
