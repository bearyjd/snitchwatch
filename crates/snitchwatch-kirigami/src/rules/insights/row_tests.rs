use super::row::{row_insights, RowInsights};
use super::shadow::analyze;
use super::state::AnalysisState;
use super::testkit::*;
use crate::rules::hits::RuleHitsView;
use snitchwatch_bridge::ws_messages::{ServerMessage, StorageStatus};

const DAY: i64 = 24 * 60 * 60 * 1000;
const NOW: i64 = 1_800_000_000_000;

fn counting(persistent: bool, lossy: bool) -> RuleHitsView {
    let mut view = RuleHitsView::default();
    view.apply(&ServerMessage::RuleHits {
        since_unix_ms: Some(NOW - 30 * DAY),
        lossy,
        last_gap_unix_ms: lossy.then_some(NOW - DAY),
        storage: StorageStatus {
            persistent,
            reason: None,
            unreadable: false,
        },
        hits: vec![],
    });
    view
}

fn analysed(rules: &[crate::rules::row_store::Rule]) -> AnalysisState {
    let mut state = AnalysisState::default();
    let generation = state.start().unwrap().generation;
    state.finish(generation, analyze(rules));
    state
}

#[test]
fn a_row_carries_both_its_badge_and_its_finding() {
    let mut old = deny("100-deny", host("example.com"));
    old.created = (NOW - 40 * DAY) / 1000;
    let mut shadowed = allow("200-allow", host("example.com"));
    shadowed.created = (NOW - 40 * DAY) / 1000;
    let rules = [old, shadowed];
    let state = analysed(&rules);
    let hits = counting(true, false);

    let row = row_insights(&rules[1], &hits, &state, NOW);
    assert_eq!(row.hit_badge_kind, "unused");
    assert_eq!(row.shadow_kind, "neverDecides");
    assert_eq!(
        row.shadow_text,
        "Never decides: 100-deny matches every connection this rule does and takes precedence."
    );
    assert_eq!(row.shadow_by, "100-deny");

    let row = row_insights(&rules[0], &hits, &state, NOW);
    assert_eq!(row.shadow_kind, "");
    assert_eq!(row.shadow_text, "");
    assert_eq!(row.shadow_by, "");
}

#[test]
fn the_badge_kinds_name_what_the_row_may_claim() {
    let mut rule = allow("a", host("example.com"));
    rule.created = (NOW - 40 * DAY) / 1000;
    let idle = AnalysisState::default();
    let kind = |view: &RuleHitsView| {
        let row = row_insights(&rule, view, &idle, NOW);
        (row.hit_badge_kind, row.hit_badge_ms)
    };
    assert_eq!(kind(&counting(true, false)), ("unused", 0.0));
    // A gap a day ago: the period that counts begins there.
    assert_eq!(kind(&counting(true, true)), ("since", (NOW - DAY) as f64));
    assert_eq!(
        kind(&counting(false, false)),
        ("since", (NOW - 30 * DAY) as f64)
    );
    assert_eq!(kind(&counting(false, true)), ("since", (NOW - DAY) as f64));
    // A gap of unknown time: counting since the start, and hits may be missing.
    let mut unknown_gap = RuleHitsView::default();
    unknown_gap.apply(&ServerMessage::RuleHits {
        since_unix_ms: Some(NOW - 30 * DAY),
        lossy: true,
        last_gap_unix_ms: None,
        storage: StorageStatus {
            persistent: true,
            reason: None,
            unreadable: false,
        },
        hits: vec![],
    });
    assert_eq!(kind(&unknown_gap), ("sinceMissed", (NOW - 30 * DAY) as f64));
}

#[test]
fn without_counts_or_an_analysis_a_row_shows_nothing() {
    let rule = allow("a", host("example.com"));
    let row = row_insights(
        &rule,
        &RuleHitsView::default(),
        &AnalysisState::default(),
        NOW,
    );
    assert_eq!(row, RowInsights::default());
}

#[test]
fn each_kind_of_finding_has_its_own_row_kind() {
    let x = || host("example.com");
    let kind_of = |rules: &[crate::rules::row_store::Rule], name: &str| {
        let state = analysed(rules);
        let rule = rules.iter().find(|r| r.name == name).unwrap();
        row_insights(rule, &RuleHitsView::default(), &state, NOW).shadow_kind
    };
    let exact = [deny("100-a", x()), allow("200-b", x())];
    assert_eq!(kind_of(&exact, "200-b"), "neverDecides");
    assert_eq!(kind_of(&exact, "100-a"), "");
    let engine = [
        deny("100-a", regexp("dest.host", r"^.*\.example\.com$")),
        allow("200-b", simple_sensitive("dest.host", "a.example.com")),
    ];
    assert_eq!(kind_of(&engine, "200-b"), "maybeShadowed");
}

#[test]
fn a_row_carries_its_overlap_findings_and_the_first_rule_to_open() {
    let rules = [
        allow(
            "100-one",
            all_of(vec![simple("process.path", "/bin/x"), host("a.example")]),
        ),
        allow("200-any", simple("process.path", "/bin/x")),
        allow("300-any", simple("process.path", "/bin/x")),
    ];
    let state = analysed(&rules);
    let row = |i: usize| row_insights(&rules[i], &RuleHitsView::default(), &state, NOW);

    let any = row(1);
    assert_eq!(any.overlap_kind, "duplicate");
    assert_eq!(any.overlap_by, "300-any");
    assert!(
        any.overlap_text.starts_with("Same as 300-any: "),
        "{}",
        any.overlap_text
    );

    // The broad rule opens the first narrower rule it names.
    let both = row(2);
    assert_eq!(both.overlap_kind, "overBroad");
    assert_eq!(both.overlap_by, "100-one");
    assert!(both.overlap_text.starts_with("Over-broad: "));

    let none = row(0);
    assert_eq!(
        (
            none.overlap_kind,
            none.overlap_text.as_str(),
            none.overlap_by.as_str()
        ),
        ("", "", "")
    );
}

#[test]
fn an_exact_and_an_engine_finding_share_a_row_one_per_line() {
    let pattern = || regexp("process.path", "^/opt/bin/.*");
    let rules = [
        allow("100-exact", all_of(vec![pattern(), host("a.example")])),
        allow(
            "110-engine",
            all_of(vec![
                simple("process.path", "/opt/bin/curl"),
                host("b.example"),
            ]),
        ),
        allow("200-any", pattern()),
    ];
    let state = analysed(&rules);
    let row = row_insights(&rules[2], &RuleHitsView::default(), &state, NOW);
    let lines: Vec<&str> = row.overlap_text.lines().collect();
    assert_eq!(lines.len(), 2, "{}", row.overlap_text);
    assert!(lines[0].starts_with("Over-broad: "));
    assert!(lines[1].starts_with("May be over-broad: "));
    assert_eq!(
        (row.overlap_kind, row.overlap_by.as_str()),
        ("overBroad", "100-exact")
    );
}
