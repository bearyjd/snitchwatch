//! Strict raw-frame boundary for modern consent operations. The top-level
//! visitor preserves duplicate keys before any serde_json value map exists.
use super::{ClientMessage, valid_request_id};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

pub const MAX_INTENT_MESSAGE_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CuratedIntentPurpose {
    Enable,
    Reenable,
    Keep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CuratedRequestOutcome {
    ChoiceAccepted,
    RefusedConsent,
    UnknownId,
    Unavailable,
    InvalidIntent,
    StaleIntent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CuratedRequestResult {
    pub id: String,
    pub outcome: CuratedRequestOutcome,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice_accepted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persisted: Option<bool>,
}

/// Fixed, non-secret failure information; never holds the submitted frame.
#[derive(Clone, PartialEq, Eq)]
pub struct IntentDecodeError {
    pub modern: bool,
    pub export: Option<crate::analysis_export::ExportError>,
    pub history_control: bool,
    pub history_api: bool,
    /// The request was a `threatFeeds*` one (`threat_feed_wire`).
    pub threat_feeds: bool,
    pub profile_audit: bool,
    pub process_details: bool,
    pub request_id: Option<String>,
}

impl std::fmt::Debug for IntentDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IntentDecodeError")
            .field("modern", &self.modern)
            .field("export", &self.export)
            .finish_non_exhaustive()
    }
}

fn modern_action(action: &str) -> bool {
    matches!(
        action,
        "prepareCuratedBroadOptIn"
            | "enableCuratedBroadDefault"
            | "keepCuratedBroadDefault"
            | "cancelCuratedBroadOptIn"
    )
}

pub(super) struct RawFields(Vec<(String, Value)>, bool);

// Preserve nested duplicate evidence for export DTOs while keeping legacy
// JSON-map semantics for clients that predate the strict export protocol.
struct CheckedValue {
    value: Value,
    duplicate: bool,
}
impl<'de> Deserialize<'de> for CheckedValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ValueVisitor;
        impl<'de> Visitor<'de> for ValueVisitor {
            type Value = CheckedValue;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<CheckedValue, E> {
                Ok(CheckedValue {
                    value: Value::Bool(value),
                    duplicate: false,
                })
            }
            fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<CheckedValue, E> {
                Ok(CheckedValue {
                    value: value.into(),
                    duplicate: false,
                })
            }
            fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<CheckedValue, E> {
                Ok(CheckedValue {
                    value: value.into(),
                    duplicate: false,
                })
            }
            fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<CheckedValue, E> {
                Ok(CheckedValue {
                    value: serde_json::Number::from_f64(value)
                        .map(Value::Number)
                        .ok_or_else(|| E::custom("invalid number"))?,
                    duplicate: false,
                })
            }
            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<CheckedValue, E> {
                self.visit_string(value.to_owned())
            }
            fn visit_string<E: serde::de::Error>(self, value: String) -> Result<CheckedValue, E> {
                Ok(CheckedValue {
                    value: Value::String(value),
                    duplicate: false,
                })
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<CheckedValue, E> {
                Ok(CheckedValue {
                    value: Value::Null,
                    duplicate: false,
                })
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<CheckedValue, A::Error> {
                let mut values = Vec::new();
                let mut duplicate = false;
                while let Some(child) = seq.next_element::<CheckedValue>()? {
                    duplicate |= child.duplicate;
                    values.push(child.value);
                }
                Ok(CheckedValue {
                    value: Value::Array(values),
                    duplicate,
                })
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<CheckedValue, A::Error> {
                let mut values = serde_json::Map::new();
                let mut duplicate = false;
                while let Some((key, child)) = map.next_entry::<String, CheckedValue>()? {
                    duplicate |= child.duplicate;
                    duplicate |= values.insert(key, child.value).is_some();
                }
                Ok(CheckedValue {
                    value: Value::Object(values),
                    duplicate,
                })
            }
        }
        deserializer.deserialize_any(ValueVisitor)
    }
}
impl<'de> Deserialize<'de> for RawFields {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FieldsVisitor;
        impl<'de> Visitor<'de> for FieldsVisitor {
            type Value = RawFields;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a client message object")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<RawFields, M::Error> {
                let mut fields = Vec::new();
                let mut duplicate = false;
                while let Some((key, child)) = map.next_entry::<String, CheckedValue>()? {
                    duplicate |= child.duplicate;
                    fields.push((key, child.value));
                }
                Ok(RawFields(fields, duplicate))
            }
        }
        deserializer.deserialize_map(FieldsVisitor)
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum ModernIntentDto {
    PrepareCuratedBroadOptIn {
        request_id: String,
        id: String,
        purpose: CuratedIntentPurpose,
    },
    EnableCuratedBroadDefault {
        request_id: String,
        id: String,
        purpose: CuratedIntentPurpose,
        ticket: String,
        consent: String,
    },
    KeepCuratedBroadDefault {
        request_id: String,
        id: String,
        purpose: CuratedIntentPurpose,
        ticket: String,
        consent: String,
    },
    CancelCuratedBroadOptIn {
        request_id: String,
        id: String,
    },
}

impl ModernIntentDto {
    fn into_message(self) -> Option<ClientMessage> {
        let context = None;
        let reply = None;
        Some(match self {
            Self::PrepareCuratedBroadOptIn {
                request_id,
                id,
                purpose,
            } if valid_request_id(&request_id) && id == crate::curated::DNS_RESOLVED_ID => {
                ClientMessage::PrepareCuratedBroadOptIn {
                    request_id,
                    id,
                    purpose,
                    context,
                    reply,
                }
            }
            Self::EnableCuratedBroadDefault {
                request_id,
                id,
                purpose,
                ticket,
                consent,
            } if valid_submission(&request_id, &id, &ticket, &consent)
                && purpose != CuratedIntentPurpose::Keep =>
            {
                ClientMessage::EnableCuratedBroadDefault {
                    request_id,
                    id,
                    purpose,
                    ticket,
                    consent,
                    context,
                    reply,
                }
            }
            Self::KeepCuratedBroadDefault {
                request_id,
                id,
                purpose,
                ticket,
                consent,
            } if valid_submission(&request_id, &id, &ticket, &consent)
                && purpose == CuratedIntentPurpose::Keep =>
            {
                ClientMessage::KeepCuratedBroadDefault {
                    request_id,
                    id,
                    purpose,
                    ticket,
                    consent,
                    context,
                    reply,
                }
            }
            Self::CancelCuratedBroadOptIn { request_id, id }
                if valid_request_id(&request_id) && id == crate::curated::DNS_RESOLVED_ID =>
            {
                ClientMessage::CancelCuratedBroadOptIn {
                    request_id,
                    id,
                    context,
                    reply,
                }
            }
            _ => return None,
        })
    }
}

fn valid_submission(request_id: &str, id: &str, ticket: &str, consent: &str) -> bool {
    valid_request_id(request_id)
        && id == crate::curated::DNS_RESOLVED_ID
        && crate::curated::intent::valid_ticket(ticket)
        && consent == crate::curated::intent::CONSENT_VERSION
}

/// Production text boundary: export frames receive a streaming classification
/// pass and an 8 KiB raw byte cap before strict DTO materialization. Programmatic
/// `ClientMessage` serde cannot measure original whitespace/escaping bytes; it
/// preserves the same strict export semantics and duplicate-field rejection.
pub fn decode_client_message(text: &str) -> Result<ClientMessage, IntentDecodeError> {
    if let Some(result) = super::analysis_export_wire::decode_export_frame(text) {
        return result;
    }
    let fields = serde_json::from_str::<RawFields>(text).map_err(|_| IntentDecodeError {
        modern: false,
        export: None,
        history_control: false,
        history_api: false,
        threat_feeds: false,
        profile_audit: false,
        process_details: false,
        request_id: None,
    })?;
    let result = decode_fields(fields);
    if text.len() > MAX_INTENT_MESSAGE_BYTES {
        match result {
            Ok(
                ClientMessage::ProcessDetails { request_id, .. }
                | ClientMessage::ProcessDetailsSettings { request_id, .. }
                | ClientMessage::ProcessDetailsEnable { request_id, .. }
                | ClientMessage::ProcessDetailsDisable { request_id, .. },
            ) => {
                return Err(super::process_details_wire::invalid(Some(request_id)));
            }
            Ok(
                ClientMessage::ProfileAudit { request_id, .. }
                | ClientMessage::ProfileAuditClear { request_id, .. }
                | ClientMessage::ProfileAuditNetworks { request_id, .. },
            ) => {
                return Err(IntentDecodeError {
                    modern: true,
                    export: None,
                    history_control: false,
                    history_api: false,
                    threat_feeds: false,
                    profile_audit: true,
                    process_details: false,
                    request_id: Some(request_id),
                });
            }
            Ok(
                ClientMessage::HistoryStatus { request_id }
                | ClientMessage::HistoryQuery { request_id, .. }
                | ClientMessage::HistoryEvidence { request_id, .. }
                | ClientMessage::HistoryEnable { request_id, .. }
                | ClientMessage::HistoryDisable { request_id }
                | ClientMessage::HistoryRetention { request_id, .. },
            ) => {
                return Err(IntentDecodeError {
                    modern: true,
                    export: None,
                    history_control: false,
                    history_api: true,
                    threat_feeds: false,
                    profile_audit: false,
                    process_details: false,
                    request_id: Some(request_id),
                });
            }

            Ok(
                ClientMessage::HistoryPreview { request_id }
                | ClientMessage::HistoryClear { request_id, .. }
                | ClientMessage::HistoryDelete { request_id, .. }
                | ClientMessage::HistoryRangePreview { request_id, .. }
                | ClientMessage::HistoryRangeDelete { request_id, .. }
                | ClientMessage::HistoryRetentionPreview { request_id, .. }
                | ClientMessage::HistoryRetentionReduce { request_id, .. },
            ) => {
                return Err(IntentDecodeError {
                    modern: true,
                    export: None,
                    history_control: true,
                    history_api: false,
                    threat_feeds: false,
                    profile_audit: false,
                    process_details: false,
                    request_id: Some(request_id),
                });
            }
            Ok(
                ClientMessage::PrepareCuratedBroadOptIn { request_id, .. }
                | ClientMessage::EnableCuratedBroadDefault { request_id, .. }
                | ClientMessage::KeepCuratedBroadDefault { request_id, .. }
                | ClientMessage::CancelCuratedBroadOptIn { request_id, .. },
            ) => {
                return Err(IntentDecodeError {
                    modern: true,
                    export: None,
                    history_control: false,
                    history_api: false,
                    threat_feeds: false,
                    profile_audit: false,
                    process_details: false,
                    request_id: Some(request_id),
                });
            }
            other => return other,
        }
    }
    result
}

pub(super) fn decode_fields(fields: RawFields) -> Result<ClientMessage, IntentDecodeError> {
    let nested_duplicate = fields.1;
    let fields = fields.0;
    if fields.iter().any(|(key, value)| {
        key == "action"
            && value
                .as_str()
                .is_some_and(super::analysis_export_wire::export_action)
    }) {
        return super::analysis_export_wire::decode_export_fields(fields, nested_duplicate);
    }
    if fields.iter().any(|(key, value)| {
        key == "action"
            && value
                .as_str()
                .is_some_and(super::history_control_wire::is_request)
    }) {
        return super::history_control_wire::decode_fields(fields, nested_duplicate);
    }
    if fields.iter().any(|(key, value)| {
        key == "action" && value.as_str().is_some_and(super::history_wire::is_request)
    }) {
        return super::history_wire::decode_fields(fields, nested_duplicate);
    }
    if fields.iter().any(|(key, value)| {
        key == "action"
            && value
                .as_str()
                .is_some_and(super::threat_feed_wire::is_request)
    }) {
        return super::threat_feed_wire::decode_fields(fields, nested_duplicate);
    }
    if fields.iter().any(|(key, value)| {
        key == "action" && value.as_str().is_some_and(super::profile_audit_wire::is_request)
    }) {
        return super::profile_audit_wire::decode_fields(fields, nested_duplicate);
    }
    if fields.iter().any(|(key, value)| key == "action" && value.as_str() == Some("supportBundle")) {
        return super::support_bundle_wire::decode_fields(fields, nested_duplicate);
    }
    if fields.iter().any(|(key, value)| {
        key == "action" && value.as_str().is_some_and(super::process_details_wire::is_request)
    }) {
        return super::process_details_wire::decode_fields(fields, nested_duplicate);
    }
    let modern = fields
        .iter()
        .any(|(key, value)| key == "action" && value.as_str().is_some_and(modern_action));
    if !modern {
        return super::ClientMessageSerde::deserialize(serde::de::value::MapDeserializer::new(
            fields.into_iter(),
        ))
        .map_err(|_| IntentDecodeError {
            modern: false,
            export: None,
            history_control: false,
            history_api: false,
            threat_feeds: false,
            profile_audit: false,
            process_details: false,
            request_id: None,
        });
    }
    let request_id = request_id(&fields);
    let error = IntentDecodeError {
        modern: true,
        export: None,
        history_control: false,
        history_api: false,
        threat_feeds: false,
        profile_audit: false,
        process_details: false,
        request_id,
    };
    let mut map = serde_json::Map::new();
    for (key, value) in fields {
        if map.insert(key, value).is_some() {
            return Err(error);
        }
    }
    serde_json::from_value::<ModernIntentDto>(Value::Object(map))
        .ok()
        .and_then(ModernIntentDto::into_message)
        .ok_or(error)
}

pub(super) fn request_id(fields: &[(String, Value)]) -> Option<String> {
    let mut request_ids = fields.iter().filter(|(key, _)| key == "requestId");
    let request_id = request_ids
        .next()
        .and_then(|(_, value)| value.as_str())
        .filter(|id| valid_request_id(id))
        .map(str::to_owned);
    if request_ids.next().is_none() {
        request_id
    } else {
        None
    }
}
