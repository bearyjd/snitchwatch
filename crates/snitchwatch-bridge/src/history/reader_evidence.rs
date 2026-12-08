//! Read the bounded event-time rule snapshot for one event in the current store.
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use serde_json::Value;

use crate::cache::rules::SharedRulesCache;
use crate::history::{caps, rule_identity::identify, snapshots::snapshot_for};

use super::{before_statement, stopped, Context, Cursor, Outcome, Read, Request};

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RuleComparison {
    NoRecordedIdentity,
    RulesUnavailable,
    NotPresent,
    DefinitionUnavailable,
    SameRecordedFields,
    Changed,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleEvidence {
    pub recorded: Option<Value>,
    pub current: Option<Value>,
    pub comparison: RuleComparison,
}

struct EvidenceRow {
    rule_name: Option<String>,
    rule_hash: Option<Vec<u8>>,
    snapshot: Option<String>,
}

/// Lookup is specific to the exact event and its generation. The caller holds
/// a reader registration across lookup and delivery.
pub fn read_evidence(
    event: Cursor,
    ctx: &Context<'_>,
    rules: Option<&SharedRulesCache>,
) -> Result<Option<RuleEvidence>, Outcome> {
    let read = Read::open(
        &Request {
            cursor: Some(event),
            limit: 1,
        },
        ctx,
    )?;
    read.check()?;
    before_statement(&read.control).map_err(stopped)?;
    read.control.begin_statement();
    let row = read
        .conn
        .query_row(
            "SELECT
               CASE WHEN length(CAST(e.rule_name AS BLOB)) <= ?3 THEN e.rule_name END,
               CASE WHEN length(e.rule_hash) = ?4 THEN e.rule_hash END,
               CASE WHEN length(CAST(s.snapshot AS BLOB)) <= ?5 THEN s.snapshot END
             FROM events e LEFT JOIN rules_seen s ON s.rule_hash = e.rule_hash
             WHERE e.id = ?1 AND e.ts_ms = ?2",
            params![
                event.id,
                event.ts_ms,
                caps::RULE_NAME as i64,
                caps::RULE_HASH as i64,
                caps::SNAPSHOT as i64
            ],
            |row| {
                Ok(EvidenceRow {
                    rule_name: row.get(0)?,
                    rule_hash: row.get(1)?,
                    snapshot: row.get(2)?,
                })
            },
        )
        .optional()
        .map_err(|error| stopped(read.control.stop_for(&error)))?;
    let evidence = row.map(|row| {
        let recorded = row
            .snapshot
            .as_deref()
            .and_then(|json| serde_json::from_str::<Value>(json).ok())
            .filter(|snapshot| {
                snapshot["v"].as_u64() == Some(1)
                    && snapshot["name"].as_str() == row.rule_name.as_deref()
            });
        let (current, comparison) =
            compare_rule(rules, row.rule_name.as_deref(), row.rule_hash.as_deref());
        RuleEvidence {
            recorded,
            current,
            comparison,
        }
    });
    read.check()?;
    Ok(evidence)
}

fn compare_rule(
    rules: Option<&SharedRulesCache>,
    name: Option<&str>,
    hash: Option<&[u8]>,
) -> (Option<Value>, RuleComparison) {
    let (Some(name), Some(hash)) = (name, hash) else {
        return (None, RuleComparison::NoRecordedIdentity);
    };
    let Some(cache) = rules else {
        return (None, RuleComparison::RulesUnavailable);
    };
    let identity = {
        let cache = cache.lock().unwrap_or_else(|err| err.into_inner());
        let Some(rules) = cache.rules() else {
            return (None, RuleComparison::RulesUnavailable);
        };
        let Some(rule) = rules.get(name) else {
            let comparison = if cache.left_out().contains_key(name) {
                RuleComparison::DefinitionUnavailable
            } else {
                RuleComparison::NotPresent
            };
            return (None, comparison);
        };
        identify(rule)
    };
    let Ok(identity) = identity else {
        return (None, RuleComparison::DefinitionUnavailable);
    };
    let current = snapshot_for(&identity, 0)
        .ok()
        .and_then(|snapshot| serde_json::from_str(snapshot.snapshot().as_str()).ok());
    let Some(current) = current else {
        return (None, RuleComparison::DefinitionUnavailable);
    };
    let comparison = if identity.hash == hash {
        RuleComparison::SameRecordedFields
    } else {
        RuleComparison::Changed
    };
    (Some(current), comparison)
}
