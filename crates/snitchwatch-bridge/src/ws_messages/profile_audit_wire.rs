//! Strict, private profile audit protocol.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{curated_wire::request_id, ClientMessage, IntentDecodeError};
use crate::profiles::audit::{Record, MAX_PAGE_LIMIT};

pub const PROFILE_AUDIT_NETWORKS_CONSENT_TEXT_ID: &str = "profile-audit-networks-v1";
fn default_page_limit() -> usize {
    50
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileAuditConsent {
    pub text_id: String,
    pub accepted_ms: i64,
    pub accepted_by_uid: Option<u32>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileAuditNetworkSettings {
    pub enabled: bool,
    pub consent: Option<ProfileAuditConsent>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ProfileAuditOutcome {
    Page {
        records: Vec<Record>,
        next_before_seq: Option<u64>,
        persistent: bool,
        reason: Option<String>,
        dropped_since_load: u64,
        records_kept: usize,
        max_age_days: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        network_settings: Option<ProfileAuditNetworkSettings>,
    },
    Cleared {
        cleared: bool,
        reason: Option<String>,
    },
    Networks {
        enabled: bool,
        consent: Option<ProfileAuditConsent>,
        erased: Option<bool>,
        reason: Option<String>,
    },
    Busy,
    InvalidRequest,
    Unavailable,
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Request {
    #[serde(rename = "profileAudit")]
    Page {
        request_id: String,
        before_seq: Option<u64>,
        #[serde(default = "default_page_limit")]
        limit: usize,
    },
    #[serde(rename = "profileAuditClear")]
    Clear { request_id: String },
    #[serde(rename = "profileAuditNetworks")]
    Networks {
        request_id: String,
        enabled: bool,
        consent_text_id: Option<String>,
    },
}

pub(super) fn is_request(action: &str) -> bool {
    matches!(
        action,
        "profileAudit" | "profileAuditClear" | "profileAuditNetworks"
    )
}

pub(super) fn decode_fields(
    fields: Vec<(String, Value)>,
    nested_duplicate: bool,
) -> Result<ClientMessage, IntentDecodeError> {
    let error = IntentDecodeError {
        modern: true,
        export: None,
        history_control: false,
        history_api: false,
        threat_feeds: false,
        profile_audit: true,
        process_details: false,
        request_id: request_id(&fields),
    };
    if nested_duplicate || error.request_id.is_none() {
        return Err(error);
    }
    let mut map = serde_json::Map::new();
    for (key, value) in fields {
        if map.insert(key, value).is_some() {
            return Err(error);
        }
    }
    let request =
        serde_json::from_value::<Request>(Value::Object(map)).map_err(|_| error.clone())?;
    match request {
        Request::Page {
            request_id,
            before_seq,
            limit,
        } => {
            if !(1..=MAX_PAGE_LIMIT).contains(&limit) {
                return Err(error);
            }
            Ok(ClientMessage::ProfileAudit {
                request_id,
                before_seq,
                limit,
                reply: None,
            })
        }
        Request::Clear { request_id } => Ok(ClientMessage::ProfileAuditClear {
            request_id,
            sender_uid: None,
            reply: None,
        }),
        Request::Networks {
            request_id,
            enabled,
            consent_text_id,
        } if !enabled
            || consent_text_id.as_deref() == Some(PROFILE_AUDIT_NETWORKS_CONSENT_TEXT_ID) =>
        {
            Ok(ClientMessage::ProfileAuditNetworks {
                request_id,
                enabled,
                consent_text_id,
                sender_uid: None,
                reply: None,
            })
        }
        _ => Err(error),
    }
}
