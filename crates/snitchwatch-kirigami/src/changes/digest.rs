//! Evidence from the recent window of the existing comparison scan.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use snitchwatch_bridge::translator::display::strip_display_hazards;

const MAX_INTERVALS: usize = 4096;
const MAX_RULES: usize = 512;
const MAX_SHOWN_RULES: usize = 12;

type Interval = (i64, i64);

struct Versions {
    hash: String,
    differs: bool,
    first: i64,
    last: i64,
}

pub(super) struct Digest {
    window: Interval,
    recorded: Vec<Interval>,
    gaps: Vec<Interval>,
    allowed: usize,
    denied: usize,
    blocklisted: usize,
    unanswered: usize,
    omitted: usize,
    evidence_rows: usize,
    rules: BTreeMap<String, Versions>,
    limited: bool,
    untracked_rule_rows: usize,
}

impl Digest {
    pub(super) fn new(start: i64, end: i64) -> Self {
        Self {
            window: (start, end),
            recorded: Vec::new(),
            gaps: Vec::new(),
            allowed: 0,
            denied: 0,
            blocklisted: 0,
            unanswered: 0,
            omitted: 0,
            evidence_rows: 0,
            rules: BTreeMap::new(),
            limited: false,
            untracked_rule_rows: 0,
        }
    }

    pub(super) fn note_page(&mut self, page: &Value, lo: i64, hi: i64) {
        let bounds = (lo.max(self.window.0), hi.min(self.window.1));
        if bounds.0 > bounds.1 {
            return;
        }
        self.limited |= !page["partial"].is_null();
        for segment in page["coverage"].as_array().into_iter().flatten() {
            let target = match segment["kind"].as_str() {
                Some("Recorded") => &mut self.recorded,
                Some("Gap") => &mut self.gaps,
                _ => continue,
            };
            self.limited |= !add_interval(target, segment, bounds);
        }
        for gap in page["gaps"].as_array().into_iter().flatten() {
            self.limited |= !add_interval(&mut self.gaps, gap, bounds);
        }
    }

    pub(super) fn omit(&mut self) {
        self.omitted += 1;
    }

    pub(super) fn mark_limited(&mut self) {
        self.limited = true;
    }

    pub(super) fn note_event(&mut self, event: &Value, ts: i64) {
        match event["action"].as_str() {
            Some("allow" | "default-allow") => self.allowed += 1,
            Some("deny" | "default-deny") => self.denied += 1,
            Some("blocklist") => self.blocklisted += 1,
            Some("pending-unanswered") => self.unanswered += 1,
            _ => return,
        }

        // Only daemon-reported rule decisions have suitable policy evidence.
        // A GUI's one-shot prompt answer also can carry a rule hash.
        if event["answered_by"] != "rule" {
            return;
        }
        let (Some(name), Some(hash)) = (event["rule_name"].as_str(), event["rule_hash"].as_str())
        else {
            return;
        };
        if name.trim().is_empty()
            || name.len() > 512
            || name.contains('…')
            || hash.len() != 32
            || !hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return;
        }
        let display = strip_display_hazards(name);
        if display.trim().is_empty() {
            return;
        }
        self.evidence_rows += 1;
        if let Some(versions) = self.rules.get_mut(name) {
            versions.differs |= versions.hash != hash;
            versions.first = versions.first.min(ts);
            versions.last = versions.last.max(ts);
        } else if self.rules.len() < MAX_RULES {
            self.rules.insert(
                name.to_owned(),
                Versions {
                    hash: hash.to_owned(),
                    differs: false,
                    first: ts,
                    last: ts,
                },
            );
        } else {
            self.untracked_rule_rows += 1;
        }
    }

    pub(super) fn report(&self) -> Value {
        let gap_intervals = merged(self.gaps.clone());
        let gap_ms = duration(&gap_intervals);
        let covered = duration(&merged(
            self.recorded
                .iter()
                .chain(gap_intervals.iter())
                .copied()
                .collect(),
        ));
        let rules = self.rules.iter().filter(|(_, versions)| versions.differs);
        let more_observations = rules.clone().count() > MAX_SHOWN_RULES;
        let observed: Vec<_> = rules
            .take(MAX_SHOWN_RULES)
            .map(|(name, v)| {
                json!({"name": strip_display_hazards(name), "firstMs": v.first, "lastMs": v.last})
            })
            .collect();
        json!({
            "fromMs": self.window.0, "toMs": self.window.1,
            "recordedMs": covered - gap_ms, "gapMs": gap_ms, "gapRegions": gap_intervals.len(),
            "uncoveredMs": (self.window.1 - self.window.0).saturating_sub(covered),
            "allowed": self.allowed, "denied": self.denied, "blocklisted": self.blocklisted,
            "unanswered": self.unanswered, "omitted": self.omitted, "limited": self.limited,
            "ruleEvidenceRows": self.evidence_rows, "differentVersions": observed,
            "untrackedRuleRows": self.untracked_rule_rows, "moreObservations": more_observations
        })
    }
}

fn add_interval(target: &mut Vec<Interval>, value: &Value, bounds: Interval) -> bool {
    let (Some(start), Some(end)) = (value["start_ms"].as_i64(), value["end_ms"].as_i64()) else {
        return false;
    };
    if start > end {
        return false;
    }
    let clipped = (start.max(bounds.0), end.min(bounds.1));
    if clipped.0 > clipped.1 {
        return true;
    }
    if target.len() >= MAX_INTERVALS {
        return false;
    }
    target.push(clipped);
    true
}

fn merged(mut intervals: Vec<Interval>) -> Vec<Interval> {
    intervals.sort_unstable();
    let mut result: Vec<Interval> = Vec::new();
    for (start, end) in intervals {
        if let Some(last) = result.last_mut().filter(|last| start <= last.1) {
            last.1 = last.1.max(end);
        } else {
            result.push((start, end));
        }
    }
    result
}

fn duration(intervals: &[Interval]) -> i64 {
    intervals.iter().map(|(start, end)| end - start).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_rows_excluded_by_the_policy_tracking_limit() {
        let mut digest = Digest::new(0, 100);
        let event = |name: String, hash: &str| json!({"action": "allow", "answered_by": "rule", "rule_name": name, "rule_hash": hash});
        let a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        for i in 0..MAX_RULES {
            digest.note_event(&event(format!("rule-{i}"), a), 10);
        }
        digest.note_event(&event("extra".into(), a), 15);
        digest.note_event(&event("extra".into(), b), 20);
        digest.note_event(&event("rule-0".into(), b), 20);
        let report = digest.report();
        assert_eq!(report["ruleEvidenceRows"], MAX_RULES + 3);
        assert_eq!(report["untrackedRuleRows"], 2);
        assert_eq!(
            report["differentVersions"],
            json!([{"name":"rule-0","firstMs":10,"lastMs":20}])
        );
        assert_eq!(report["moreObservations"], false);
    }
}
