//! Read-only projection of the current Rules analysis and hit evidence.

use std::collections::BTreeMap;

use serde::Serialize;
use snitchwatch_bridge::rule_name::MAX_RULE_NAME_BYTES;
use snitchwatch_bridge::translator::verdict::strip_display_hazards;

use super::hit_badge::{hit_badge, HitBadge, UNUSED_WINDOW_MS};
use super::is_managed;
use super::overlap::OverlapKind;
use super::shadow::FindingKind;
use super::state::{AnalysisState, Phase};
use crate::rules::hits::RuleHitsView;
use crate::rules::row_store::{Rule, RuleSource};

const MAX_FINDINGS: usize = 128;
const MAX_DISPLAY_BYTES: usize = 256;
const MAX_ACTION_BYTES: usize = 32;
const EMPTY_JSON: &str = r#"{"total":0,"limited":false,"findings":[]}"#;

#[derive(Default, Serialize)]
struct Report<'a> {
    total: usize,
    limited: bool,
    findings: Vec<HealthFinding<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum Kind {
    Conflict,
    Duplicate,
    Broad,
    Shadow,
    Unused,
}

#[derive(Serialize)]
struct HealthFinding<'a> {
    kind: Kind,
    possible: bool,
    #[serde(flatten)]
    subject: RuleLink<'a>,
    reason: String,
    related: Vec<RuleLink<'a>>,
}

#[derive(Serialize)]
struct RuleLink<'a> {
    name: &'a str,
    identity: String,
    display: String,
    action: String,
}

fn short_text(text: &str, max: usize) -> String {
    let short: String = text
        .char_indices()
        .take_while(|(start, ch)| start + ch.len_utf8() <= max)
        .map(|(_, ch)| ch)
        .collect();
    let mut plain = strip_display_hazards(&short);
    if short.len() < text.len() {
        plain.push('…');
    }
    plain
}

impl<'a> From<&'a Rule> for RuleLink<'a> {
    fn from(rule: &'a Rule) -> Self {
        Self {
            name: &rule.name,
            identity: short_text(&rule.name, MAX_RULE_NAME_BYTES),
            display: short_text(rule.shown_name(), MAX_DISPLAY_BYTES),
            action: short_text(&rule.action, MAX_ACTION_BYTES),
        }
    }
}

impl<'a> Report<'a> {
    fn add(
        &mut self,
        rule: &'a Rule,
        kind: Kind,
        possible: bool,
        details: impl FnOnce() -> (String, Vec<&'a Rule>),
    ) {
        self.total += 1;
        if self.findings.len() == MAX_FINDINGS || rule.name.len() > MAX_RULE_NAME_BYTES {
            self.limited = true;
            return;
        }
        let (reason, related) = details();
        let related = related
            .into_iter()
            .filter_map(|rule| {
                if rule.name.len() > MAX_RULE_NAME_BYTES {
                    self.limited = true;
                    None
                } else {
                    Some(rule.into())
                }
            })
            .collect();
        self.findings.push(HealthFinding {
            kind,
            possible,
            subject: rule.into(),
            reason,
            related,
        });
    }
}

fn opposing(a: &str, b: &str) -> bool {
    matches!(
        (a, b),
        ("allow", "deny" | "reject") | ("deny" | "reject", "allow")
    )
}

pub(crate) fn health_json(
    rules: &[Rule],
    hits: &RuleHitsView,
    analysis: &AnalysisState,
    now_ms: i64,
) -> String {
    if analysis.phase() != Phase::Done {
        return EMPTY_JSON.to_owned();
    }
    let by_name: BTreeMap<&str, &Rule> = rules
        .iter()
        .filter(|rule| rule.enabled)
        .map(|rule| (rule.name.as_str(), rule))
        .collect();
    let mut report = Report::default();
    for rule in by_name.values().copied() {
        if is_managed(rule) || rule.source() != RuleSource::User {
            continue;
        }
        let overlaps = analysis.overlaps(&rule.name);
        for overlap in overlaps {
            let (kind, possible) = match overlap.kind {
                OverlapKind::Duplicate => (Kind::Duplicate, false),
                OverlapKind::OverBroad => (Kind::Broad, false),
                OverlapKind::MayBeOverBroad => (Kind::Broad, true),
            };
            report.add(rule, kind, possible, || {
                let related = overlap
                    .cited
                    .iter()
                    .filter_map(|cited| by_name.get(cited.name.as_str()).copied())
                    .collect();
                let count = overlap.cited.len() + overlap.more;
                let reason = match overlap.kind {
                    OverlapKind::Duplicate => "Identical conditions, action, duration, precedence and logging.".to_owned(),
                    OverlapKind::OverBroad => format!(
                        "Allows any destination and takes precedence over {count} narrower rule(s) in this analysis."
                    ),
                    OverlapKind::MayBeOverBroad => format!(
                        "Allows any destination and may take precedence over {count} narrower rule(s)."
                    ),
                };
                (reason, related)
            });
        }
        if let Some(shadow) = analysis.finding(&rule.name) {
            let duplicate = overlaps.iter().any(|overlap| {
                overlap.kind == OverlapKind::Duplicate
                    && overlap.cited.iter().any(|cited| cited.name == shadow.by)
            });
            if !duplicate {
                let possible = shadow.kind == FindingKind::MayBeShadowed;
                let by = by_name.get(shadow.by.as_str()).copied();
                let conflict = by.is_some_and(|other| opposing(&rule.action, &other.action));
                let kind = if conflict {
                    Kind::Conflict
                } else {
                    Kind::Shadow
                };
                report.add(rule, kind, possible, || {
                    let mut reason = if possible {
                        "Another rule appears to match these connections and take precedence."
                    } else {
                        "The analysis found another rule that covers these connections and takes precedence."
                    }.to_owned();
                    if conflict {
                        reason.push_str(" These rules specify opposing actions. A final verdict depends on the connection and daemon.");
                    }
                    (reason, by.into_iter().collect())
                });
            }
        }
        if hit_badge(rule, hits, now_ms, UNUSED_WINDOW_MS) == Some(HitBadge::Unused) {
            report.add(rule, Kind::Unused, false, || {
                (
                    "No hits counted in the last 14 days.".to_owned(),
                    Vec::new(),
                )
            });
        }
    }
    serde_json::to_string(&report).unwrap_or_else(|_| EMPTY_JSON.to_owned())
}

#[cfg(test)]
mod tests;
