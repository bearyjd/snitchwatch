//! Two more findings of the on-demand analysis (R06, plan
//! `docs/superpowers/plans/2026-12-19-rules-duplicate-overbroad-insights.md`),
//! beside [`super::shadow`]'s "never decides". Each cites the rules and the
//! reason and says nothing about acting on it.
//!
//! - **Duplicate**: the rule is identical to another one: same action,
//!   duration, precedence, logging and conditions (list order aside; data is
//!   compared byte for byte). Every rule of such a group but the one that can
//!   decide is flagged, and cites that one. The scan keeps the *first* of
//!   identical stop rules (deny, reject, `precedence`) and the *last* of
//!   identical non-stop rules, as [`super::shadow`] does. A rule differing in
//!   any operand, direction, case flag, condition type, action,
//!   precedence or logging is not a duplicate, and neither is a timed rule
//!   (each expires on its own clock) or anything with a condition the
//!   simulator can't read. Disabled rules, rules managed
//!   elsewhere and profile rules (`850-profile:`) are neither flagged nor
//!   cited.
//! - **Over-broad**: an allow rule that constrains no destination (no
//!   `dest.*` condition; `true` counts) and is the rule `shadow` names for
//!   narrower rules, those that do constrain one. It says so of the rules the
//!   shadow analysis already proved it shadows, no others, and is weaker
//!   ("May be over-broad") for those whose proof rests on the regular-expression
//!   engine.
//!
//! No finding does not mean there is none: this checks only what it can prove.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;
use snitchwatch_bridge::rule_name::is_reserved_profile_name;

use super::atoms::Conjunction;
use super::is_managed;
use super::shadow::{Finding, FindingKind};
use crate::rules::row_store::Rule;
use crate::rules::simulator::operator::{parse, Kind, Operator};
use crate::rules::simulator::stops_scan;

/// Most rules named in a finding; the rest are counted.
const MAX_CITED: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlapKind {
    Duplicate,
    OverBroad,
    /// The same, but the proof rests on the simulator's regular-expression
    /// engine.
    MayBeOverBroad,
}

impl OverlapKind {
    /// The role value QML reads.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Duplicate => "duplicate",
            Self::OverBroad => "overBroad",
            Self::MayBeOverBroad => "mayBeOverBroad",
        }
    }
}

/// A rule a finding names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cited {
    /// Its name (identity, to find its row).
    pub name: String,
    pub display: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlap {
    pub kind: OverlapKind,
    /// At most [`MAX_CITED`] rules, by name.
    pub cited: Vec<Cited>,
    /// How many more than `cited` the finding is about.
    pub more: usize,
}

impl Overlap {
    /// Plain text: what was found and why, nothing about acting on it.
    pub fn text(&self) -> String {
        let names: Vec<&str> = self.cited.iter().map(|c| c.display.as_str()).collect();
        let total = self.cited.len() + self.more;
        let list = match self.more {
            0 => names.join(", "),
            more => format!("{} and {more} more", names.join(", ")),
        };
        let rules = if total == 1 {
            "1 narrower rule".to_string()
        } else {
            format!("{total} narrower rules")
        };
        match self.kind {
            OverlapKind::Duplicate => {
                let by = names.first().copied().unwrap_or_default();
                format!(
                    "Same as {by}: identical conditions, action, duration, precedence and \
                     logging; among them, {by} is the one that can decide."
                )
            }
            OverlapKind::OverBroad => format!(
                "Over-broad: allows any destination and takes precedence over {rules}, so {}: {list}.",
                if total == 1 { "it never decides" } else { "none of them decides" },
            ),
            OverlapKind::MayBeOverBroad => format!(
                "May be over-broad: allows any destination and appears to take precedence \
                 over {rules}, so {}: {list}.",
                if total == 1 { "it may never decide" } else { "none of them may decide" },
            ),
        }
    }
}

/// Findings by the rule they are shown on.
pub type Overlaps = BTreeMap<String, Vec<Overlap>>;

/// `active` is the enabled rules in name order and `conditions` theirs.
/// `None` once `cancel` is set.
pub fn find(
    active: &[&Rule],
    conditions: &[Conjunction],
    shadowed: &BTreeMap<String, Finding>,
    cancel: &AtomicBool,
) -> Option<Overlaps> {
    let mut found = Overlaps::new();
    duplicates(active, cancel, &mut found)?;
    over_broad(active, conditions, shadowed, cancel, &mut found)?;
    Some(found)
}

fn cited(rule: &Rule) -> Cited {
    Cited {
        name: rule.name.clone(),
        display: rule.shown_name().to_string(),
    }
}

fn duplicates(active: &[&Rule], cancel: &AtomicBool, found: &mut Overlaps) -> Option<()> {
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (position, rule) in active.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if is_managed(rule) || is_reserved_profile_name(&rule.name) {
            continue;
        }
        // A timed rule expires on its own clock (from its creation), which
        // the identity does not hold: two alike can stop deciding at
        // different times, so neither is called a duplicate.
        if rule.duration != "always" {
            continue;
        }
        if let Some(key) = identity(rule) {
            groups.entry(key).or_default().push(position);
        }
    }
    for members in groups.values().filter(|m| m.len() > 1) {
        // `members` is in name order, as the scan is.
        let decider = if stops_scan(active[members[0]]) {
            members[0]
        } else {
            members[members.len() - 1]
        };
        for &position in members.iter().filter(|&&p| p != decider) {
            found
                .entry(active[position].name.clone())
                .or_default()
                .push(Overlap {
                    kind: OverlapKind::Duplicate,
                    cited: vec![cited(active[decider])],
                    more: 0,
                });
        }
    }
    Some(())
}

/// Everything that makes two rules interchangeable, or `None` if the rule
/// has a condition that can't be read exactly.
fn identity(rule: &Rule) -> Option<String> {
    let operator = canonical(&parse(&rule.operator))?;
    serde_json::to_string(&json!([
        rule.action,
        rule.duration,
        rule.precedence,
        rule.nolog,
        operator
    ]))
    .ok()
}

fn canonical(operator: &Operator) -> Option<String> {
    Some(match operator {
        Operator::True => "true".to_string(),
        Operator::Leaf(leaf) => {
            let kind = match leaf.kind() {
                Kind::Simple => "simple",
                Kind::Regexp => "regexp",
                Kind::Network => "network",
                Kind::Lists => "lists",
            };
            json!(["leaf", kind, leaf.operand(), leaf.data(), leaf.sensitive()]).to_string()
        }
        Operator::List(members) => {
            let mut members = members.iter().map(canonical).collect::<Option<Vec<_>>>()?;
            // Every member must match, so their order means nothing.
            members.sort();
            json!(["list", members]).to_string()
        }
        Operator::Unsupported { .. } => return None,
    })
}

fn over_broad(
    active: &[&Rule],
    conditions: &[Conjunction],
    shadowed: &BTreeMap<String, Finding>,
    cancel: &AtomicBool,
    found: &mut Overlaps,
) -> Option<()> {
    let position = |name: &str| active.binary_search_by(|r| r.name.as_str().cmp(name)).ok();
    // For each broad rule, the narrower rules it shadows, by proof strength.
    let mut broad: BTreeMap<usize, [Vec<usize>; 2]> = BTreeMap::new();
    for (name, finding) in shadowed {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let (Some(narrow), Some(wide)) = (position(name), position(&finding.by)) else {
            continue;
        };
        let rule = active[wide];
        if is_managed(rule)
            || rule.action != "allow"
            || !conditions[wide].is_modelled()
            || conditions[wide].has_destination_atom()
            || !conditions[narrow].has_destination_atom()
        {
            continue;
        }
        let tier = match finding.kind {
            FindingKind::NeverDecides => 0,
            FindingKind::MayBeShadowed => 1,
        };
        broad.entry(wide).or_default()[tier].push(narrow);
    }
    for (wide, tiers) in broad {
        for (tier, kind) in [OverlapKind::OverBroad, OverlapKind::MayBeOverBroad]
            .into_iter()
            .enumerate()
        {
            let narrower = &tiers[tier];
            if narrower.is_empty() {
                continue;
            }
            found
                .entry(active[wide].name.clone())
                .or_default()
                .push(Overlap {
                    kind,
                    cited: narrower
                        .iter()
                        .take(MAX_CITED)
                        .map(|&p| cited(active[p]))
                        .collect(),
                    more: narrower.len().saturating_sub(MAX_CITED),
                });
        }
    }
    Some(())
}
