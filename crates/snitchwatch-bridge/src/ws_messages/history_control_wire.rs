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
    /// A range delete or retention reduction removed `events` (repeats
    /// counted, the preview's unit). Capability `historyScopedDeleteV1`.
    Removed {
        events: u64,
    },
    /// Some chunks were removed and then the work stopped (its time limit, the
    /// one-tenth pass cap of a retention reduction, or a failed chunk): what was removed stays removed, the rest of the scope
    /// is still stored. Preview again.
    PartiallyRemoved {
        events: u64,
    },
    /// The removal ran and recording could not be started again. The set is
    /// not necessarily complete (a run that also stopped early reads the same):
    /// preview again to see what is left.
    RemovedNotResumed {
        events: u64,
    },
}

pub(super) fn is_request(action: &str) -> bool {
    matches!(
        action,
        "historyPreview"
            | "historyClear"
            | "historyDelete"
            | "historyRangePreview"
            | "historyRangeDelete"
            | "historyRetentionPreview"
            | "historyRetentionReduce"
    )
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
    #[serde(rename = "historyRangePreview")]
    RangePreview {
        request_id: String,
        from_ms: i64,
        to_ms: i64,
    },
    #[serde(rename = "historyRangeDelete")]
    RangeDelete {
        request_id: String,
        token: HistoryControlToken,
    },
    #[serde(rename = "historyRetentionPreview")]
    RetentionPreview {
        request_id: String,
        retention_days: u16,
    },
    #[serde(rename = "historyRetentionReduce")]
    RetentionReduce {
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
        threat_feeds: false,
        profile_audit: false,
        process_details: false,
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
        Ok(RequestDto::RangePreview {
            request_id,
            from_ms,
            to_ms,
        }) if valid_request_id(&request_id) && from_ms < to_ms => {
            Ok(ClientMessage::HistoryRangePreview {
                request_id,
                from_ms,
                to_ms,
            })
        }
        Ok(RequestDto::RangeDelete { request_id, token }) if valid_request_id(&request_id) => {
            Ok(ClientMessage::HistoryRangeDelete { request_id, token })
        }
        Ok(RequestDto::RetentionPreview {
            request_id,
            retention_days,
        }) if valid_request_id(&request_id) => Ok(ClientMessage::HistoryRetentionPreview {
            request_id,
            retention_days,
        }),
        Ok(RequestDto::RetentionReduce { request_id, token }) if valid_request_id(&request_id) => {
            Ok(ClientMessage::HistoryRetentionReduce { request_id, token })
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

    #[test]
    fn scoped_requests_are_strict_and_their_outcomes_round_trip() {
        for valid in [
            r#"{"action":"historyRangePreview","requestId":"r-1","fromMs":-5,"toMs":9}"#,
            r#"{"action":"historyRangeDelete","requestId":"r-1","token":"0123456789abcdef"}"#,
            r#"{"action":"historyRetentionPreview","requestId":"r-1","retentionDays":7}"#,
            r#"{"action":"historyRetentionReduce","requestId":"r-1","token":"0123456789abcdef"}"#,
        ] {
            let message = decode_client_message(valid).unwrap();
            assert_eq!(format!("{message:?}"), "ClientMessage(HistoryControl)");
            assert!(
                serde_json::from_str::<ClientMessage>(valid).is_ok(),
                "{valid}"
            );
        }
        for invalid in [
            r#"{"action":"historyRangePreview","requestId":"r-1","fromMs":9,"toMs":9}"#,
            r#"{"action":"historyRangePreview","requestId":"r-1","fromMs":9,"toMs":3}"#,
            r#"{"action":"historyRangePreview","requestId":"r-1","fromMs":"1","toMs":3}"#,
            r#"{"action":"historyRangePreview","requestId":"r-1","fromMs":1.5,"toMs":3}"#,
            r#"{"action":"historyRangePreview","requestId":"r-1","fromMs":1,"toMs":3,"token":"0123456789abcdef"}"#,
            r#"{"action":"historyRangePreview","requestId":"r-1","fromMs":1,"fromMs":2,"toMs":3}"#,
            r#"{"action":"historyRangeDelete","requestId":"r-1"}"#,
            r#"{"action":"historyRangeDelete","requestId":"r-1","token":"0123456789ABCDEF"}"#,
            r#"{"action":"historyRetentionPreview","requestId":"r-1","retentionDays":-1}"#,
            r#"{"action":"historyRetentionPreview","requestId":"r-1","retentionDays":7,"budgetMib":16}"#,
            r#"{"action":"historyRetentionReduce","requestId":"r-1","token":"0123456789abcdef","retentionDays":7}"#,
            r#"{"action":"historyRetentionReduce","requestId":"."}"#,
        ] {
            let error = decode_client_message(invalid).unwrap_err();
            assert!(error.history_control, "{invalid}");
            assert!(
                serde_json::from_str::<ClientMessage>(invalid).is_err(),
                "{invalid}"
            );
        }
        for (outcome, wire) in [
            (HistoryControlOutcome::Removed { events: 7 }, "removed"),
            (
                HistoryControlOutcome::PartiallyRemoved { events: 7 },
                "partiallyRemoved",
            ),
            (
                HistoryControlOutcome::RemovedNotResumed { events: 7 },
                "removedNotResumed",
            ),
        ] {
            let message = ServerMessage::HistoryControlResult {
                request_id: "r".into(),
                outcome,
            };
            let value = serde_json::to_value(&message).unwrap();
            assert_eq!(value["outcome"], wire);
            assert_eq!(value["events"], 7);
            assert_eq!(
                serde_json::from_value::<ServerMessage>(value).unwrap(),
                message
            );
        }
    }
}
