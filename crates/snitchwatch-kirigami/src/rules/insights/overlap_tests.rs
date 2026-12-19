use std::collections::BTreeMap;

use serde_json::json;

use super::overlap::{Overlap, OverlapKind};
use super::shadow::{analyze, Analysis};
use super::testkit::*;
use crate::rules::row_store::Rule;

fn overlaps(rules: &[Rule]) -> BTreeMap<String, Vec<Overlap>> {
    match analyze(rules) {
        Analysis::Done { overlaps, .. } => overlaps,
        other => panic!("expected Done, got {other:?}"),
    }
}

/// `(kind, cited rule names)` of every overlap finding on `name`.
fn on(rules: &[Rule], name: &str) -> Vec<(OverlapKind, Vec<String>)> {
    overlaps(rules)
        .get(name)
        .map(|list| {
            list.iter()
                .map(|o| {
                    (
                        o.kind,
                        o.cited.iter().map(|c| c.name.clone()).collect::<Vec<_>>(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn dup(by: &str) -> Vec<(OverlapKind, Vec<String>)> {
    vec![(OverlapKind::Duplicate, vec![by.to_string()])]
}

fn none() -> Vec<(OverlapKind, Vec<String>)> {
    Vec::new()
}

fn no_duplicate(rules: &[Rule]) {
    for rule in rules {
        let found = on(rules, &rule.name);
        assert!(
            found.iter().all(|(k, _)| *k != OverlapKind::Duplicate),
            "{} was called a duplicate: {found:?}",
            rule.name
        );
    }
}

fn x() -> serde_json::Value {
    host("example.com")
}

// ---- duplicates: positives ----------------------------------------------

#[test]
fn identical_allows_flag_the_one_that_does_not_decide() {
    let rules = [allow("100-a", x()), allow("200-b", x())];
    // The last non-stop match decides, so 100-a is the extra one.
    assert_eq!(on(&rules, "100-a"), dup("200-b"));
    assert_eq!(on(&rules, "200-b"), none());
}

#[test]
fn identical_denies_flag_the_later_one() {
    let rules = [deny("100-a", x()), deny("200-b", x())];
    assert_eq!(on(&rules, "200-b"), dup("100-a"));
    assert_eq!(on(&rules, "100-a"), none());
}

#[test]
fn identical_precedence_allows_flag_the_later_one() {
    let mut a = allow("100-a", x());
    let mut b = allow("200-b", x());
    a.precedence = true;
    b.precedence = true;
    let rules = [a, b];
    assert_eq!(on(&rules, "200-b"), dup("100-a"));
    assert_eq!(on(&rules, "100-a"), none());
}

#[test]
fn three_identical_rules_all_cite_the_one_that_decides() {
    let rules = [
        allow("100-a", x()),
        allow("200-b", x()),
        allow("300-c", x()),
    ];
    assert_eq!(on(&rules, "100-a"), dup("300-c"));
    assert_eq!(on(&rules, "200-b"), dup("300-c"));
    assert_eq!(on(&rules, "300-c"), none());
}

#[test]
fn the_order_of_list_members_and_the_description_do_not_matter() {
    let first = allow(
        "100-a",
        all_of(vec![host("example.com"), simple("dest.port", "443")]),
    );
    let mut second = allow(
        "200-b",
        all_of(vec![simple("dest.port", "443"), host("example.com")]),
    );
    second.description = "another note".into();
    assert_eq!(on(&[first, second], "100-a"), dup("200-b"));
}

// Two identical timed rules expire at different times (the duration counts
// from each rule's own creation), so the earlier one can outlive the cited
// decider and then decide alone: neither is a plain duplicate.
#[test]
fn identical_timed_rules_with_the_same_duration_are_not_duplicates() {
    let mut a = allow("100-a", x());
    let mut b = allow("200-b", x());
    a.duration = "5m".into();
    b.duration = "5m".into();
    no_duplicate(&[a, b]);
}

// ---- duplicates: negatives ----------------------------------------------

fn differs(a: Rule, b: Rule) {
    no_duplicate(&[a, b]);
}

#[test]
fn a_different_operand_is_not_a_duplicate() {
    differs(
        allow("100-a", simple("dest.host", "example.com")),
        allow("200-b", simple("process.path", "example.com")),
    );
}

#[test]
fn a_different_direction_is_not_a_duplicate() {
    differs(
        allow("100-a", simple("dest.port", "53")),
        allow("200-b", simple("source.port", "53")),
    );
    differs(
        allow("100-a", simple("dest.ip", "10.0.0.1")),
        allow("200-b", simple("source.ip", "10.0.0.1")),
    );
    differs(
        allow("100-a", network("dest.network", "10.0.0.0/8")),
        allow("200-b", network("source.network", "10.0.0.0/8")),
    );
}

#[test]
fn different_data_is_not_a_duplicate() {
    differs(
        allow("100-a", host("example.com")),
        allow("200-b", host("example.org")),
    );
    // Not compared case-insensitively: only byte-identical data counts.
    differs(
        allow("100-a", host("example.com")),
        allow("200-b", host("Example.com")),
    );
}

#[test]
fn a_different_case_flag_or_condition_type_is_not_a_duplicate() {
    differs(
        allow("100-a", simple("dest.host", "example.com")),
        allow("200-b", simple_sensitive("dest.host", "example.com")),
    );
    differs(
        allow("100-a", simple("dest.host", "example.com")),
        allow("200-b", regexp("dest.host", "example.com")),
    );
}

#[test]
fn a_different_action_duration_precedence_or_nolog_is_not_a_duplicate() {
    differs(allow("100-a", x()), deny("200-b", x()));
    let mut timed = allow("200-b", x());
    timed.duration = "5m".into();
    differs(allow("100-a", x()), timed);
    let mut restart = allow("200-b", x());
    restart.duration = "until restart".into();
    differs(allow("100-a", x()), restart);
    let mut precedence = allow("200-b", x());
    precedence.precedence = true;
    differs(allow("100-a", x()), precedence);
    let mut quiet = allow("200-b", x());
    quiet.nolog = true;
    differs(allow("100-a", x()), quiet);
}

#[test]
fn an_extra_or_missing_condition_is_not_a_duplicate() {
    differs(
        allow("100-a", x()),
        allow("200-b", all_of(vec![x(), simple("dest.port", "443")])),
    );
    differs(
        allow("100-a", x()),
        allow("200-b", all_of(vec![x(), truth()])),
    );
}

#[test]
fn a_one_member_list_is_not_equated_with_a_bare_condition() {
    differs(allow("100-a", x()), allow("200-b", all_of(vec![x()])));
}

#[test]
fn a_disabled_twin_is_not_a_duplicate() {
    let mut off = allow("100-a", x());
    off.enabled = false;
    no_duplicate(&[off, allow("200-b", x())]);
}

#[test]
fn managed_and_profile_rules_are_neither_flagged_nor_cited() {
    let mut read_only = allow("100-locked", x());
    read_only.read_only_reason = Some("managed".into());
    let packaged = allow("000-snitchwatch-base", x());
    let blocklist = allow("z00-blocklist:ads:domains", x());
    let profile = allow("850-profile:home", x());
    for managed in [read_only, packaged, blocklist, profile] {
        let user = allow("500-user", x());
        let rules = [managed, user];
        assert!(overlaps(&rules).is_empty(), "{:?}", overlaps(&rules));
    }
}

#[test]
fn an_unreadable_operator_is_never_a_duplicate() {
    let odd = json!({"type": "mystery", "operand": "dest.host", "data": "example.com"});
    differs(allow("100-a", odd.clone()), allow("200-b", odd));
    differs(
        allow("100-a", json!("not an operator")),
        allow("200-b", json!("not an operator")),
    );
}

#[test]
fn identical_rules_with_opaque_conditions_are_duplicates_only_when_readable() {
    // `user.name` is opaque to coverage but a plain leaf for identity.
    let rules = [
        allow("100-a", simple("user.name", "root")),
        allow("200-b", simple("user.name", "root")),
    ];
    assert_eq!(on(&rules, "100-a"), dup("200-b"));
}

// ---- over-broad ----------------------------------------------------------

fn broad(by: &[&str]) -> Vec<(OverlapKind, Vec<String>)> {
    vec![(
        OverlapKind::OverBroad,
        by.iter().map(|s| s.to_string()).collect(),
    )]
}

fn app() -> serde_json::Value {
    simple("process.path", "/opt/bin/curl")
}

#[test]
fn an_allow_with_no_destination_that_shadows_narrower_rules_is_over_broad() {
    // 300-any is the last non-stop match for everything 100/200 match.
    let rules = [
        allow("100-one", all_of(vec![app(), host("a.example")])),
        allow("200-two", all_of(vec![app(), simple("dest.port", "443")])),
        allow("300-any", app()),
    ];
    assert_eq!(on(&rules, "300-any"), broad(&["100-one", "200-two"]));
    assert_eq!(on(&rules, "100-one"), none());
}

#[test]
fn the_true_operand_is_any_destination() {
    let rules = [
        allow("100-one", host("a.example")),
        allow("200-all", truth()),
    ];
    assert_eq!(on(&rules, "200-all"), broad(&["100-one"]));
}

#[test]
fn an_earlier_allow_all_does_not_shadow_a_later_narrower_allow() {
    // The later one replaces it: nothing is shadowed, nothing is over-broad.
    let rules = [
        allow("100-all", truth()),
        allow("200-one", host("a.example")),
    ];
    assert_eq!(on(&rules, "100-all"), none());
}

#[test]
fn a_precedence_allow_all_shadows_later_narrower_rules() {
    let mut all = allow("100-all", truth());
    all.precedence = true;
    let rules = [all, deny("200-deny", host("a.example"))];
    assert_eq!(on(&rules, "100-all"), broad(&["200-deny"]));
}

#[test]
fn a_deny_exception_after_an_allow_all_is_not_shadowed_so_not_over_broad() {
    let rules = [
        allow("100-all", truth()),
        deny("200-deny", host("a.example")),
    ];
    assert_eq!(on(&rules, "100-all"), none());
}

#[test]
fn a_rule_with_a_destination_condition_is_not_over_broad() {
    let rules = [
        allow(
            "100-one",
            all_of(vec![host("a.example"), simple("dest.port", "443")]),
        ),
        allow("200-host", host("a.example")),
    ];
    assert_eq!(on(&rules, "200-host"), none());
    for operand in ["dest.ip", "dest.port"] {
        let rules = [
            allow("100-one", all_of(vec![simple(operand, "1"), app()])),
            allow("200-wider", simple(operand, "1")),
        ];
        assert_eq!(on(&rules, "200-wider"), none(), "{operand}");
    }
    let rules = [
        allow("100-one", network("dest.network", "10.1.0.0/16")),
        allow("200-wider", network("dest.network", "10.0.0.0/8")),
    ];
    assert_eq!(on(&rules, "200-wider"), none());
}

#[test]
fn a_source_condition_is_not_a_destination_condition() {
    let rules = [
        allow(
            "100-one",
            all_of(vec![simple("source.port", "1"), host("a.example")]),
        ),
        allow("200-src", simple("source.port", "1")),
    ];
    assert_eq!(on(&rules, "200-src"), broad(&["100-one"]));
}

#[test]
fn a_deny_is_never_called_over_broad() {
    let rules = [
        deny("100-one", all_of(vec![app(), host("a.example")])),
        deny("200-any", app()),
    ];
    // 100-one is shadowed only by an earlier stop rule; and 200-any is a deny.
    assert_eq!(on(&rules, "200-any"), none());
    let rules = [
        deny("100-any", app()),
        allow("200-one", all_of(vec![app(), host("a.example")])),
    ];
    assert_eq!(on(&rules, "100-any"), none());
}

#[test]
fn managed_disabled_and_timed_rules_are_not_over_broad() {
    let narrow = || allow("100-one", all_of(vec![app(), host("a.example")]));
    let mut locked = allow("200-any", app());
    locked.read_only_reason = Some("managed".into());
    assert_eq!(on(&[narrow(), locked], "200-any"), none());
    let mut off = allow("200-any", app());
    off.enabled = false;
    assert_eq!(on(&[narrow(), off], "200-any"), none());
    let mut timed = allow("200-any", app());
    timed.duration = "5m".into();
    assert_eq!(on(&[narrow(), timed], "200-any"), none());
}

#[test]
fn an_opaque_allow_all_is_not_over_broad() {
    let rules = [
        allow(
            "100-one",
            all_of(vec![simple("user.name", "root"), host("a.example")]),
        ),
        allow("200-any", simple("user.name", "root")),
    ];
    assert_eq!(on(&rules, "200-any"), none());
}

#[test]
fn a_narrower_rule_without_a_destination_condition_does_not_count() {
    let rules = [
        allow("100-one", all_of(vec![app(), simple("protocol", "tcp")])),
        allow("200-any", app()),
    ];
    assert_eq!(on(&rules, "200-any"), none());
}

#[test]
fn identical_rules_are_duplicates_not_over_broad() {
    let rules = [allow("100-a", app()), allow("200-b", app())];
    assert_eq!(on(&rules, "100-a"), dup("200-b"));
    assert_eq!(on(&rules, "200-b"), none());
}

#[test]
fn a_regular_expression_proof_gives_the_may_wording() {
    let rules = [
        allow("100-one", all_of(vec![app(), host("a.example")])),
        allow("200-any", regexp("process.path", "^/opt/bin/.*")),
    ];
    let found = on(&rules, "200-any");
    assert_eq!(
        found,
        vec![(OverlapKind::MayBeOverBroad, vec!["100-one".to_string()])]
    );
    let text = overlaps(&rules)["200-any"][0].text();
    assert!(text.starts_with("May be over-broad"), "{text}");
}

#[test]
fn exact_and_engine_proofs_are_reported_separately() {
    let pattern = || regexp("process.path", "^/opt/bin/.*");
    let rules = [
        // The same pattern: an identical condition, an exact proof.
        allow("100-exact", all_of(vec![pattern(), host("a.example")])),
        // A literal inside the pattern: rests on the regexp engine.
        allow("110-engine", all_of(vec![app(), host("b.example")])),
        allow("200-any", pattern()),
    ];
    assert_eq!(
        on(&rules, "200-any"),
        vec![
            (OverlapKind::OverBroad, vec!["100-exact".to_string()]),
            (OverlapKind::MayBeOverBroad, vec!["110-engine".to_string()]),
        ]
    );
}

#[test]
fn the_text_names_at_most_three_rules_and_counts_the_rest() {
    let mut rules: Vec<Rule> = (1..=5)
        .map(|i| {
            allow(
                &format!("{i}00-n"),
                all_of(vec![app(), host(&format!("h{i}.example"))]),
            )
        })
        .collect();
    rules.push(allow("900-any", app()));
    let list = &overlaps(&rules)["900-any"];
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].cited.len(), 3);
    assert_eq!(list[0].more, 2);
    assert_eq!(
        list[0].text(),
        "Over-broad: allows any destination and takes precedence over 5 narrower rules, \
         so none of them decides: 100-n, 200-n, 300-n and 2 more."
    );
}

#[test]
fn a_rule_can_be_both_a_duplicate_and_over_broad() {
    let rules = [
        allow("100-one", all_of(vec![app(), host("a.example")])),
        allow("200-any", app()),
        allow("300-any", app()),
    ];
    // 300-any decides; 200-any is its duplicate (and shadowed, by it).
    assert_eq!(on(&rules, "200-any"), dup("300-any"));
    assert_eq!(on(&rules, "300-any"), broad(&["100-one"]));
}

// ---- wording ---------------------------------------------------------------

#[test]
fn the_wording_describes_and_never_advises() {
    let rules = [
        allow("100-one", all_of(vec![app(), host("a.example")])),
        allow("200-any", app()),
        allow("300-any", app()),
    ];
    let found = overlaps(&rules);
    let texts: Vec<String> = found.values().flatten().map(Overlap::text).collect();
    assert_eq!(texts.len(), 2);
    assert_eq!(
        texts[0],
        "Same as 300-any: identical conditions, action, duration, precedence and logging; \
         among them, 300-any is the one that can decide."
    );
    for text in &texts {
        for word in [
            "removed",
            "deleted",
            "disabled",
            "changed by",
            "fixed",
            "same way",
            "redundant",
            "delete",
            "remove",
            "should",
            "safe",
        ] {
            assert!(!text.to_lowercase().contains(word), "'{text}' says {word}");
        }
    }
}

#[test]
fn a_single_narrower_rule_reads_in_the_singular() {
    let rules = [
        allow("100-one", host("a.example")),
        allow("200-all", truth()),
    ];
    assert_eq!(
        overlaps(&rules)["200-all"][0].text(),
        "Over-broad: allows any destination and takes precedence over 1 narrower rule, \
         so it never decides: 100-one."
    );
}

#[test]
fn cancelling_stops_the_analysis_with_no_result() {
    use std::sync::atomic::AtomicBool;
    let rules = [allow("100-a", x()), allow("200-b", x())];
    let cancelled = AtomicBool::new(true);
    assert!(super::shadow::analyze_until(&rules, &cancelled).is_none());
}
