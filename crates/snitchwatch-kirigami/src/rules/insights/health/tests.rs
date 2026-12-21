use super::*;
use crate::rules::insights::testkit::*;
use serde_json::Value;
use snitchwatch_bridge::ws_messages::{ServerMessage, StorageStatus};

const NOW: i64 = 1_800_000_000_000;
const DAY: i64 = 86_400_000;

fn completed(rules: &[Rule]) -> AnalysisState {
    let mut state = AnalysisState::default();
    let run = state.start().unwrap();
    let (generation, analysis) = run.execute(rules).unwrap();
    state.finish(generation, analysis);
    state
}

fn report(rules: &[Rule], hits: &RuleHitsView, analysis: &AnalysisState) -> Value {
    serde_json::from_str(&health_json(rules, hits, analysis, NOW)).unwrap()
}

fn rows(report: &Value) -> &[Value] {
    report["findings"].as_array().unwrap()
}

#[test]
fn conflicts_keep_proof_strength_and_actual_rule_names() {
    let mut earlier = rule("100-stop:exact", "reject", host("example.com"));
    earlier.display_name = Some("Stop with review label".to_owned());
    let mut allowed = allow("200-allow", host("example.com"));
    allowed.display_name = earlier.display_name.clone();
    let rules = [
        earlier,
        allowed,
        deny("300-pattern", regexp("dest.host", r"^.*\.elsewhere\.test$")),
        allow(
            "400-maybe",
            simple_sensitive("dest.host", "a.elsewhere.test"),
        ),
    ];
    let state = completed(&rules);
    let report = report(&rules, &RuleHitsView::default(), &state);
    let findings = rows(&report);
    let exact = findings.iter().find(|f| f["name"] == "200-allow").unwrap();
    assert_eq!(exact["kind"], "conflict");
    assert_eq!(exact["possible"], false);
    assert_eq!(exact["related"][0]["name"], "100-stop:exact");
    assert_eq!(exact["display"], "Stop with review label");
    assert_eq!(exact["related"][0]["display"], exact["display"]);
    assert_eq!(exact["related"][0]["action"], "reject");
    assert!(exact["reason"]
        .as_str()
        .unwrap()
        .contains("A final verdict depends"));
    let possible = findings.iter().find(|f| f["name"] == "400-maybe").unwrap();
    assert_eq!(possible["kind"], "conflict");
    assert_eq!(possible["possible"], true);
    assert_eq!(possible["related"][0]["name"], "300-pattern");
}

#[test]
fn duplicates_do_not_repeat_the_same_shadow_pair() {
    let rules = [
        allow("100-first", host("example.com")),
        allow("200-second", host("example.com")),
    ];
    let state = completed(&rules);
    let report = report(&rules, &RuleHitsView::default(), &state);
    assert_eq!(rows(&report).len(), 1);
    assert_eq!(report["total"], 1);
    assert_eq!(report["findings"][0]["kind"], "duplicate");
}

#[test]
fn broad_and_shadow_keep_the_existing_citations() {
    let rules = [
        allow("100-narrow", host("example.com")),
        allow("200-broad", truth()),
    ];
    let state = completed(&rules);
    let report = report(&rules, &RuleHitsView::default(), &state);
    assert!(rows(&report)
        .iter()
        .any(|f| f["kind"] == "shadow" && f["related"][0]["name"] == "200-broad"));
    assert!(rows(&report)
        .iter()
        .any(|f| f["kind"] == "broad" && f["related"][0]["name"] == "100-narrow"));
}

fn counts(persistent: bool, lossy: bool, last_gap_unix_ms: Option<i64>) -> RuleHitsView {
    let mut view = RuleHitsView::default();
    view.apply(&ServerMessage::RuleHits {
        since_unix_ms: Some(NOW - 30 * DAY),
        last_gap_unix_ms,
        lossy,
        storage: StorageStatus {
            persistent,
            reason: None,
            unreadable: false,
        },
        hits: Vec::new(),
    });
    view
}

#[test]
fn unused_requires_the_exact_badge_and_excludes_managed_subjects() {
    let mut user = allow("user", host("example.com"));
    user.created = (NOW - 30 * DAY) / 1000;
    let mut profile = user.clone();
    profile.name = "850-profile:home:rule".to_owned();
    let mut managed = user.clone();
    managed.name = "managed".to_owned();
    managed.read_only_reason = Some("Managed elsewhere".to_owned());
    let mut disabled = user.clone();
    disabled.name = "disabled".to_owned();
    disabled.enabled = false;
    let rules = [user, profile, managed, disabled];
    let state = completed(&rules);
    for hits in [
        RuleHitsView::default(),
        counts(false, false, None),
        counts(true, true, None),
        counts(true, true, Some(NOW - DAY)),
    ] {
        assert!(rows(&report(&rules, &hits, &state)).is_empty());
    }
    let report = report(&rules, &counts(true, false, None), &state);
    assert_eq!(rows(&report).len(), 1);
    assert_eq!(report["findings"][0]["name"], "user");
    assert_eq!(report["findings"][0]["kind"], "unused");
}

#[test]
fn results_are_bounded_and_stale_or_running_analysis_is_empty() {
    let rules: Vec<_> = (0..MAX_FINDINGS + 2)
        .map(|i| {
            let mut rule = allow(&format!("rule-{i:04}"), host(&format!("h{i}.example.com")));
            rule.created = (NOW - 30 * DAY) / 1000;
            rule
        })
        .collect();
    let hits = counts(true, false, None);
    let mut state = completed(&rules);
    let full = report(&rules, &hits, &state);
    assert_eq!(full["total"], MAX_FINDINGS as u64 + 2);
    assert_eq!(full["limited"], true);
    assert_eq!(rows(&full).len(), MAX_FINDINGS);
    state.rules_changed();
    assert!(rows(&report(&rules, &hits, &state)).is_empty());
    assert!(state.start().is_some());
    assert!(rows(&report(&rules, &hits, &state)).is_empty());
}

#[test]
fn extreme_text_cannot_expand_output_or_create_a_truncated_link() {
    let oversized = format!("100-{}", "x".repeat(128_000));
    let mut subject = allow("200-allow", host("example.com"));
    subject.display_name = Some("日".repeat(128_000));
    let rules = [deny(&oversized, host("example.com")), subject];
    let state = completed(&rules);
    let json = health_json(&rules, &RuleHitsView::default(), &state, NOW);
    assert!(json.len() < 1024);
    let report: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(report["total"], 1);
    assert_eq!(report["limited"], true);
    assert_eq!(rows(&report)[0]["name"], "200-allow");
    let display = rows(&report)[0]["display"].as_str().unwrap();
    assert!(display.ends_with('…') && display.len() <= MAX_DISPLAY_BYTES + '…'.len_utf8());
    assert!(rows(&report)[0]["related"].as_array().unwrap().is_empty());
}

#[test]
fn identity_preserves_navigation_while_visible_text_strips_controls() {
    let raw_subject = "200-allow\u{202e}\nsubject";
    let raw_cited = "100-deny\u{200b}\rcited";
    let mut subject = allow(raw_subject, host("example.com"));
    subject.display_name = Some("Display\u{202e}\nsubject".to_owned());
    let mut cited = deny(raw_cited, host("example.com"));
    cited.display_name = Some("Display\u{200b}\rcited".to_owned());
    let rules = [cited, subject];
    let state = completed(&rules);
    let report = report(&rules, &RuleHitsView::default(), &state);
    let row = &rows(&report)[0];
    assert_eq!(row["name"], raw_subject);
    assert_eq!(row["identity"], "200-allowsubject");
    assert_eq!(row["display"], "Displaysubject");
    let related = &row["related"][0];
    assert_eq!(related["name"], raw_cited);
    assert_eq!(related["identity"], "100-denycited");
    assert_eq!(related["display"], "Displaycited");
    let reason = row["reason"].as_str().unwrap();
    assert!(!reason.contains("cited") && !reason.contains(['\u{202e}', '\u{200b}', '\n', '\r']));
}
