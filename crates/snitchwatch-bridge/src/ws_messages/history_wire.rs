//! Authenticated history settings and bounded timeline replies.

use serde::{Deserialize, Serialize};

use super::{ClientMessage, IntentDecodeError, valid_request_id};
use crate::history::reader;
use crate::history::reader_scope;
pub use crate::history::reader_scope::{Filter, Range};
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

/// The cursor of `historyQuery` and of a page's `next_cursor`: a
/// [`HistoryCursor`] and, on a filtered read, the digest of the filter and
/// range it was made under (H03). It is not `HistoryCursor` on purpose:
/// `historyEvidence` names one event with a plain cursor, so it keeps the
/// three-field type and refuses a `filterDigest` as an unknown field.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueryCursor {
    pub generation: super::HistoryControlToken,
    pub ts_ms: i64,
    pub id: i64,
    /// Absent, never `null`, so an unfiltered page's cursor is byte for byte
    /// what it always was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_digest: Option<String>,
}

impl QueryCursor {
    /// The reader's cursor and the digest it was bound to.
    pub fn into_parts(self) -> (reader::Cursor, Option<String>) {
        let cursor = reader::Cursor {
            generation: self.generation.0,
            ts_ms: self.ts_ms,
            id: self.id,
        };
        (cursor, self.filter_digest)
    }

    fn new(cursor: reader::Cursor, filter_digest: Option<String>) -> Self {
        Self {
            generation: super::HistoryControlToken(cursor.generation),
            ts_ms: cursor.ts_ms,
            id: cursor.id,
            filter_digest,
        }
    }

    /// 16 lowercase hex digits, the shape the reader's digest has.
    fn digest_is_well_formed(&self) -> bool {
        self.filter_digest.as_deref().is_none_or(|d| {
            d.len() == 16 && d.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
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

// A decode-time value that is moved straight into `ClientMessage`: boxing the
// filter would only add an allocation per query.
#[allow(clippy::large_enum_variant)]
#[derive(Deserialize)]
#[serde(tag = "action", rename_all_fields = "camelCase", deny_unknown_fields)]
enum RequestDto {
    #[serde(rename = "historyStatus")]
    Status { request_id: String },
    #[serde(rename = "historyQuery")]
    Query {
        request_id: String,
        cursor: Option<QueryCursor>,
        limit: Option<usize>,
        /// Sent only by a client that saw `historyFilterV1`.
        #[serde(default)]
        filter: Option<Filter>,
        #[serde(default)]
        range: Option<Range>,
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
    use ClientMessage as Msg;
    match serde_json::from_value::<RequestDto>(serde_json::Value::Object(map)) {
        Ok(RequestDto::Status { request_id }) if valid_request_id(&request_id) => {
            Ok(Msg::HistoryStatus { request_id })
        }
        Ok(RequestDto::Query {
            request_id,
            cursor,
            limit,
            filter,
            range,
        }) if valid_request_id(&request_id)
            && cursor
                .as_ref()
                .is_none_or(|cursor| cursor.id > 0 && cursor.digest_is_well_formed())
            && limit != Some(0)
            // Every bound but the clock's; the router checks that one.
            && reader_scope::check(filter.as_ref().unwrap_or(&Filter::default()), range)
                .is_ok() =>
        {
            Ok(Msg::HistoryQuery {
                request_id,
                cursor,
                limit,
                filter,
                range,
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
/// `filter_digest` is the request's scope digest (`None` when it had no filter
/// or range): the next cursor carries it, so it can only be replayed under
/// the same filter and range.
pub(crate) fn page_value(
    page: reader::Page,
    filter_digest: Option<String>,
) -> serde_json::Result<serde_json::Value> {
    let generation = super::HistoryControlToken(page.generation);
    let next = page
        .next_cursor
        .map(|cursor| QueryCursor::new(cursor, filter_digest));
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

#[cfg(test)]
#[path = "history_filter_wire_tests.rs"]
mod filter_wire_tests;
