use std::sync::{Arc, Mutex};

use snitchwatch_proto::protocol::{Operator, Rule};

use super::caps::RuleName;
use super::reader::{read_evidence, Cursor, Outcome, RuleComparison};
use super::reader_fixture::{Fx, NOW_MS};
use super::record::{insert_event, insert_snapshot, Action, AnsweredBy, EventRecord};
use super::rule_identity::identify;
use super::snapshots::snapshot_for;
use crate::cache::rules::RulesCache;

#[test]
fn evidence_keeps_the_recorded_rule_after_edit_and_removal() {
    let fx = Fx::new();
    let mut rule = Rule {
        name: "block-example".into(),
        action: "deny".into(),
        duration: "always".into(),
        enabled: true,
        operator: Some(Operator {
            r#type: "simple".into(),
            operand: "process.env.TOKEN".into(),
            data: "private".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let identity = identify(&rule).unwrap();
    let snapshot = snapshot_for(&identity, NOW_MS).unwrap();
    insert_snapshot(fx.conn(), &snapshot).unwrap();
    let mut event = EventRecord::new(NOW_MS, Action::Deny, AnsweredBy::Rule);
    event.rule_name = Some(RuleName::new(&rule.name));
    event.rule_hash = Some(identity.hash);
    insert_event(fx.conn(), &event).unwrap();
    let key = Cursor {
        generation: fx.generation.current(),
        ts_ms: NOW_MS,
        id: fx.conn().last_insert_rowid(),
    };
    let rules = Arc::new(Mutex::new(RulesCache::default()));
    rules.lock().unwrap().replace_all(vec![rule.clone()]);
    let get = || {
        read_evidence(key, &fx.ctx(), Some(&rules))
            .ok()
            .flatten()
            .unwrap()
    };

    let original = get();
    assert_eq!(original.comparison, RuleComparison::SameRecordedFields);
    assert_eq!(original.recorded, original.current);
    assert_eq!(
        original.recorded.as_ref().unwrap()["withheld_conditions"],
        1
    );
    assert!(!original
        .recorded
        .as_ref()
        .unwrap()
        .to_string()
        .contains("private"));

    rule.action = "allow".into();
    rules.lock().unwrap().replace_all(vec![rule]);
    let changed = get();
    assert_eq!(changed.comparison, RuleComparison::Changed);
    assert_eq!(changed.recorded, original.recorded);
    assert_eq!(changed.current.unwrap()["action"], "allow");

    rules.lock().unwrap().replace_all(vec![]);
    let removed = get();
    assert_eq!(removed.comparison, RuleComparison::NotPresent);
    assert_eq!(removed.recorded, original.recorded);
    assert!(removed.current.is_none());
    rules
        .lock()
        .unwrap()
        .set_left_out([("block-example".to_owned(), 20_000)].into());
    let omitted = get();
    assert_eq!(omitted.comparison, RuleComparison::DefinitionUnavailable);
    assert_eq!(omitted.recorded, original.recorded);

    assert!(read_evidence(
        Cursor {
            ts_ms: NOW_MS - 1,
            ..key
        },
        &fx.ctx(),
        Some(&rules)
    )
    .ok()
    .flatten()
    .is_none());
    fx.generation.advance_for_test().unwrap();
    assert!(matches!(
        read_evidence(key, &fx.ctx(), Some(&rules)),
        Err(Outcome::StaleGeneration)
    ));
}
