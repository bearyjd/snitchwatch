//! Threat feed wire types (capability `threatFeedsV1`).
//!
//! Requests are decoded strictly, like history: known fields only, no
//! duplicate keys, a valid request id, and the one consent text id. No URL is
//! ever read from the wire: the bridge's own feed table is the only source.
//! Results go to the asking connection alone, never the broadcast.

use serde::{Deserialize, Serialize};

use super::{valid_request_id, ClientMessage, IntentDecodeError};
use crate::threat_feeds::findings::Finding;

/// What the user is shown and accepts when they enable the feature.
pub const THREAT_FEEDS_CONSENT_TEXT_ID: &str = "threat-feeds-v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreatFeedStatus {
    pub id: String,
    pub name: String,
    pub url: String,
    pub terms: String,
    pub last_updated_ms: Option<i64>,
    pub last_attempt_ms: Option<i64>,
    pub entries: u32,
    /// A fixed, user-facing reason; never a transport detail.
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreatFeedsStatus {
    pub enabled: bool,
    /// The choice survives a bridge restart.
    pub persistent: bool,
    pub consent_text_id: String,
    pub refresh_interval_secs: u64,
    pub feeds: Vec<ThreatFeedStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ThreatFeedsOutcome {
    Status {
        status: ThreatFeedsStatus,
    },
    Findings {
        status: ThreatFeedsStatus,
        findings: Vec<Finding>,
        cap: u32,
    },
    /// Turned off for this run, but the saved files could not all be
    /// removed. `choice_saved_off`: the saved choice is off too, so a restart
    /// does not turn it back on.
    DisableIncomplete {
        status: ThreatFeedsStatus,
        choice_saved_off: bool,
    },
    InvalidRequest,
    Unavailable,
    Failed,
}

pub(super) fn is_request(action: &str) -> bool {
    matches!(
        action,
        "threatFeedsStatus" | "threatFeedsEnable" | "threatFeedsDisable" | "threatFeedsFindings"
    )
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all_fields = "camelCase", deny_unknown_fields)]
enum RequestDto {
    #[serde(rename = "threatFeedsStatus")]
    Status { request_id: String },
    #[serde(rename = "threatFeedsEnable")]
    Enable {
        request_id: String,
        consent_text_id: String,
    },
    #[serde(rename = "threatFeedsDisable")]
    Disable { request_id: String },
    #[serde(rename = "threatFeedsFindings")]
    Findings { request_id: String },
}

pub(super) fn decode_fields(
    fields: Vec<(String, serde_json::Value)>,
    nested_duplicate: bool,
) -> Result<ClientMessage, IntentDecodeError> {
    let error = IntentDecodeError {
        modern: true,
        export: None,
        history_control: false,
        history_api: false,
        threat_feeds: true,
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
    use ClientMessage as Msg;
    match serde_json::from_value::<RequestDto>(serde_json::Value::Object(map)) {
        Ok(RequestDto::Status { request_id }) if valid_request_id(&request_id) => {
            Ok(Msg::ThreatFeedsStatus { request_id })
        }
        Ok(RequestDto::Enable {
            request_id,
            consent_text_id,
        }) if valid_request_id(&request_id) && consent_text_id == THREAT_FEEDS_CONSENT_TEXT_ID => {
            Ok(Msg::ThreatFeedsEnable {
                request_id,
                consent_text_id,
            })
        }
        Ok(RequestDto::Disable { request_id }) if valid_request_id(&request_id) => {
            Ok(Msg::ThreatFeedsDisable { request_id })
        }
        Ok(RequestDto::Findings { request_id }) if valid_request_id(&request_id) => {
            Ok(Msg::ThreatFeedsFindings { request_id })
        }
        _ => Err(error),
    }
}
