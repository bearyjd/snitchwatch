//! Authenticated history settings and bounded timeline replies.

use serde::{Deserialize, Serialize};

use super::{ClientMessage, IntentDecodeError, valid_request_id};
use crate::history::reader;
use crate::history::settings;

pub const HISTORY_CONSENT_TEXT_ID: &str = "connection-history-v1";

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryCursor {
    pub generation: super::HistoryControlToken,
    pub ts_ms: i64,
    pub id: i64,
}

impl From<HistoryCursor> for reader::Cursor {
    fn from(cursor: HistoryCursor) -> Self {
        Self {
            generation: cursor.generation.0,
            ts_ms: cursor.ts_ms,
            id: cursor.id,
        }
    }
}

impl From<reader::Cursor> for HistoryCursor {
    fn from(cursor: reader::Cursor) -> Self {
        Self {
            generation: super::HistoryControlToken(cursor.generation),
            ts_ms: cursor.ts_ms,
            id: cursor.id,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryStatus {
    pub generation: super::HistoryControlToken,
    pub enabled: bool,
    pub recording: bool,
    pub retention_days: u16,
    pub budget_mib: u16,
    pub consent: Option<HistoryConsent>,
    pub database_path: Option<String>,
    pub health: HistoryHealth,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryConsent {
    pub text_id: String,
    pub accepted_ms: i64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryHealth {
    Ready,
    Off,
    Unavailable,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HistoryOutcome {
    Status {
        status: HistoryStatus,
    },
    Updated {
        status: HistoryStatus,
    },
    Page {
        page: serde_json::Value,
    },
    Evidence {
        generation: super::HistoryControlToken,
        evidence: serde_json::Value,
    },
    InvalidRequest,
    Busy,
    Unavailable,
    Off,
    StaleGeneration,
    Superseded,
    Cancelled,
    TooExpensive,
    OversizedEvent,
    RetentionNeedsEviction,
    Failed,
    OutcomeUnknown,
}

pub(super) fn is_request(action: &str) -> bool {
    matches!(
        action,
        "historyStatus"
            | "historyQuery"
            | "historyEvidence"
            | "historyEnable"
            | "historyDisable"
            | "historyRetention"
    )
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all_fields = "camelCase", deny_unknown_fields)]
enum RequestDto {
    #[serde(rename = "historyStatus")]
    Status { request_id: String },
    #[serde(rename = "historyQuery")]
    Query {
        request_id: String,
        cursor: Option<HistoryCursor>,
        limit: Option<usize>,
    },
    #[serde(rename = "historyEvidence")]
    Evidence {
        request_id: String,
        event: HistoryCursor,
    },
    #[serde(rename = "historyEnable")]
    Enable {
        request_id: String,
        consent_text_id: String,
    },
    #[serde(rename = "historyDisable")]
    Disable { request_id: String },
    #[serde(rename = "historyRetention")]
    Retention {
        request_id: String,
        retention_days: u16,
        budget_mib: u16,
    },
}

pub(super) fn decode_fields(
    fields: Vec<(String, serde_json::Value)>,
    nested_duplicate: bool,
) -> Result<ClientMessage, IntentDecodeError> {
    let error = IntentDecodeError {
        modern: true,
        export: None,
        history_control: false,
        history_api: true,
        threat_feeds: false,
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
            Ok(Msg::HistoryStatus { request_id })
        }
        Ok(RequestDto::Query {
            request_id,
            cursor,
            limit,
        }) if valid_request_id(&request_id)
            && cursor.is_none_or(|cursor| cursor.id > 0)
            && limit != Some(0) =>
        {
            Ok(Msg::HistoryQuery {
                request_id,
                cursor,
                limit,
            })
        }
        Ok(RequestDto::Evidence { request_id, event })
            if valid_request_id(&request_id) && event.id > 0 =>
        {
            Ok(Msg::HistoryEvidence { request_id, event })
        }
        Ok(RequestDto::Enable {
            request_id,
            consent_text_id,
        }) if valid_request_id(&request_id) && consent_text_id == HISTORY_CONSENT_TEXT_ID => {
            Ok(Msg::HistoryEnable {
                request_id,
                consent_text_id,
            })
        }
        Ok(RequestDto::Disable { request_id }) if valid_request_id(&request_id) => {
            Ok(Msg::HistoryDisable { request_id })
        }
        Ok(RequestDto::Retention {
            request_id,
            retention_days,
            budget_mib,
        }) if valid_request_id(&request_id)
            && settings::RETENTION_DAYS.contains(&retention_days)
            && settings::BUDGET_MIB.contains(&budget_mib) =>
        {
            Ok(Msg::HistoryRetention {
                request_id,
                retention_days,
                budget_mib,
            })
        }
        _ => Err(error),
    }
}

/// Keep the established reader page shape, but use loss wording suitable for
/// the wire and exact generation tokens for clients using JSON numbers.
pub(crate) fn page_value(page: reader::Page) -> serde_json::Result<serde_json::Value> {
    let generation = super::HistoryControlToken(page.generation);
    let next = page.next_cursor.map(HistoryCursor::from);
    let mut value = serde_json::to_value(page)?;
    value["generation"] = serde_json::to_value(generation)?;
    value["next_cursor"] = serde_json::to_value(next)?;
    if let Some(summary) = value["summary"].as_object_mut() {
        if let Some(estimated) = summary.remove("lost_at_least") {
            summary.insert("estimated_lost".to_owned(), estimated);
        }
    }
    Ok(value)
}
