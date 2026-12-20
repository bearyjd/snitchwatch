//! Strict private process-details requests. Authentication state, owner UID,
//! and the reply channel are supplied by the socket, never by JSON.
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{curated_wire::request_id, ClientMessage, IntentDecodeError};
use crate::process_details::{Details, Settings, CONSENT_TEXT_ID};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum ProcessDetailsOutcome {
    Details {
        details: Details,
    },
    Settings {
        #[serde(flatten)]
        settings: Settings,
    },
    Off,
    NotRetained,
    InvalidRequest,
    Busy,
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Request {
    #[serde(rename = "processDetails")]
    Details {
        request_id: String,
        row_id: String,
    },
    #[serde(rename = "processDetailsSettings")]
    Settings {
        request_id: String,
    },
    #[serde(rename = "processDetailsEnable")]
    Enable {
        request_id: String,
        consent_text_id: String,
    },
    #[serde(rename = "processDetailsDisable")]
    Disable {
        request_id: String,
    },
}

pub(super) fn is_request(action: &str) -> bool {
    matches!(
        action,
        "processDetails"
            | "processDetailsSettings"
            | "processDetailsEnable"
            | "processDetailsDisable"
    )
}

pub(super) fn invalid(request_id: Option<String>) -> IntentDecodeError {
    IntentDecodeError {
        modern: true,
        export: None,
        history_control: false,
        history_api: false,
        threat_feeds: false,
        profile_audit: false,
        process_details: true,
        request_id,
    }
}

pub(super) fn decode_fields(
    fields: Vec<(String, Value)>,
    nested_duplicate: bool,
) -> Result<ClientMessage, IntentDecodeError> {
    let error = invalid(request_id(&fields));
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
        Request::Details { request_id, row_id }
            if (1..=96).contains(&row_id.len())
                && row_id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') =>
        {
            Ok(ClientMessage::ProcessDetails {
                request_id,
                row_id,
                sender_uid: None,
                reply: None,
            })
        }
        Request::Settings { request_id } => {
            Ok(ClientMessage::ProcessDetailsSettings {
                request_id,
                reply: None,
            })
        }
        Request::Enable {
            request_id,
            consent_text_id,
        } if consent_text_id == CONSENT_TEXT_ID => Ok(ClientMessage::ProcessDetailsEnable {
            request_id,
            consent_text_id,
            sender_uid: None,
            reply: None,
        }),
        Request::Disable { request_id } => Ok(ClientMessage::ProcessDetailsDisable {
            request_id,
            reply: None,
        }),
        _ => Err(error),
    }
}
