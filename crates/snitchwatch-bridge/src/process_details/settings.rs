//! The separate settings file contains consent, never process details.
use std::{io, path::Path};

use serde::{Deserialize, Serialize};

pub const CONSENT_TEXT_ID: &str = "process-details-v1";
pub const FILE_NAME: &str = "process_details.json";

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Consent {
    pub text_id: String,
    pub accepted_ms: i64,
    pub accepted_by_uid: Option<u32>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Saved {
    v: u8,
    enabled: bool,
    #[serde(rename = "consentTextId", skip_serializing_if = "Option::is_none")]
    text_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    accepted_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    accepted_by_uid: Option<u32>,
}

pub(super) fn load(path: &Path) -> io::Result<Option<Consent>> {
    let Some(bytes) = crate::state_file::read(path, 1024)? else {
        return Ok(None);
    };
    let saved: Saved = serde_json::from_slice(&bytes)?;
    match (saved.v, saved.enabled, saved.text_id, saved.accepted_ms) {
        (1, false, None, None) if saved.accepted_by_uid.is_none() => Ok(None),
        (1, true, Some(text_id), Some(accepted_ms))
            if text_id == CONSENT_TEXT_ID && accepted_ms >= 0 =>
        {
            Ok(Some(Consent {
                text_id,
                accepted_ms,
                accepted_by_uid: trusted_uid(saved.accepted_by_uid),
            }))
        }
        _ => Err(crate::state_file::invalid(
            "invalid process-details settings",
        )),
    }
}

pub(super) fn save(path: &Path, consent: Option<&Consent>) -> io::Result<()> {
    let saved = Saved {
        v: 1,
        enabled: consent.is_some(),
        text_id: consent.map(|value| value.text_id.clone()),
        accepted_ms: consent.map(|value| value.accepted_ms),
        accepted_by_uid: consent.and_then(|value| value.accepted_by_uid),
    };
    crate::state_file::write(path, &serde_json::to_vec(&saved)?)
}

pub(super) fn trusted_uid(uid: Option<u32>) -> Option<u32> {
    uid.filter(|&uid| uid != 65534 && uid != u32::MAX)
}
