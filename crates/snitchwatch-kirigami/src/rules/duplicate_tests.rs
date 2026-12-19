//! Tests for [`super::duplicate`]: the copy's name and what it carries over.

use super::duplicate::*;
use super::editor::RuleDraft;
use super::editor_view::NOT_EDITABLE;
use super::row_store::RulesStore;
use serde_json::{json, Value};
use snitchwatch_bridge::rule_name::{is_reserved_name, validate_rule_name, MAX_RULE_NAME_BYTES};
use snitchwatch_bridge::ws_messages::ServerMessage;

fn none(_: &str) -> bool {
    false
}

fn rich_rule(name: &str) -> Value {
    json!({
        "name": name,
        "enabled": false,
        "action": "allow",
        "duration": "1h",
        "description": "lets curl reach the lan",
        "precedence": true,
        "nolog": true,
        "operator": { "type": "list", "operand": "list", "operands": [
            { "type": "simple", "operand": "process.path",
              "data": "/usr/bin/curl", "sensitive": true },
            { "type": "regexp", "operand": "dest.host",
              "data": "^.*\\.example\\.com$", "sensitive": false },
            { "type": "network", "operand": "dest.network",
              "data": "192.168.1.0/24", "sensitive": false },
            { "type": "simple", "operand": "dest.port",
              "data": "443", "sensitive": false },
        ] },
    })
}

fn store_of(rules: Vec<Value>) -> RulesStore {
    let mut store = RulesStore::new();
    store.apply(&ServerMessage::SetRules { rules });
    store
}

#[test]
fn a_copy_takes_the_first_free_numbered_name() {
    assert_eq!(unique_copy_name("899-curl", &none), "899-curl-copy");
    let taken = |n: &str| n == "899-curl-copy";
    assert_eq!(unique_copy_name("899-curl", &taken), "899-curl-copy-2");
    let taken = |n: &str| ["899-curl-copy", "899-curl-copy-2", "899-curl-copy-4"].contains(&n);
    assert_eq!(unique_copy_name("899-curl", &taken), "899-curl-copy-3");
}

#[test]
fn names_differing_only_in_ascii_case_are_taken() {
    let store = store_of(vec![rich_rule("899-curl"), rich_rule("899-CURL-Copy")]);
    let found = cloneable_in(&store, "899-curl").expect("cached");
    assert_eq!(found.rule["name"], "899-curl-copy-2");
    // The source itself never counts as free, whatever the caller says.
    assert_eq!(unique_copy_name("x-copy-2", &none), "x-copy");
    assert_ne!(unique_copy_name("x-copy", &none), "x-copy");
}

#[test]
fn cloning_a_copy_does_not_stack_suffixes() {
    assert_eq!(unique_copy_name("x-copy", &|n| n == "x-copy"), "x-copy-2");
    let taken = |n: &str| n == "x-copy" || n == "x-copy-2";
    assert_eq!(unique_copy_name("x-copy-2", &taken), "x-copy-3");
    // A name that merely contains "copy" keeps it.
    assert_eq!(unique_copy_name("copy-tool", &none), "copy-tool-copy");
    // A bare "-copy" is not stripped to nothing.
    assert_eq!(unique_copy_name("-copy", &none), "-copy-copy");
}

#[test]
fn copy_names_are_always_valid_and_unreserved() {
    let long = "a".repeat(MAX_RULE_NAME_BYTES);
    let multibyte = "é".repeat(120);
    let mixed = format!("{}é", "a".repeat(MAX_RULE_NAME_BYTES - 1));
    for source in [
        "899-curl",
        long.as_str(),
        multibyte.as_str(),
        mixed.as_str(),
    ] {
        let first = unique_copy_name(source, &none);
        let first_taken = first.clone();
        let second = unique_copy_name(source, &|n| n == first_taken);
        for name in [&first, &second] {
            assert!(validate_rule_name(name).is_ok(), "{name}");
            assert!(!is_reserved_name(name), "{name}");
            assert!(name.len() <= MAX_RULE_NAME_BYTES, "{}", name.len());
        }
        assert_ne!(first, second);
        assert_ne!(first, source);
    }
}

#[test]
fn a_clone_carries_every_field_under_the_new_name() {
    let source = rich_rule("899-curl-lan");
    let original = RuleDraft::from_wire(&source).expect("editable");
    let store = store_of(vec![source]);

    let found = cloneable_in(&store, "899-curl-lan").expect("cached");
    assert_eq!(found.not_editable, "");
    assert_eq!(found.rule["name"], "899-curl-lan-copy");
    let copy = RuleDraft::from_wire(&found.rule).expect("the copy opens in the editor");
    assert_eq!(
        copy,
        RuleDraft {
            name: "899-curl-lan-copy".into(),
            ..original
        }
    );
    // Spelled out, so a change to the draft's shape can't hide a loss.
    assert_eq!(copy.conditions.len(), 4);
    assert_eq!(copy.action, "allow");
    assert_eq!(copy.duration, "1h");
    assert_eq!(copy.description, "lets curl reach the lan");
    assert!(!copy.enabled && copy.precedence && copy.nolog);
    assert!(copy.conditions[0].case_sensitive);
}

#[test]
fn the_name_is_unique_against_every_cached_rule() {
    let store = store_of(vec![
        rich_rule("899-curl-lan"),
        rich_rule("899-curl-lan-copy"),
        rich_rule("899-curl-lan-copy-2"),
    ]);
    let found = cloneable_in(&store, "899-curl-lan").expect("cached");
    assert_eq!(found.rule["name"], "899-curl-lan-copy-3");
}

#[test]
fn a_rule_the_editor_cant_change_is_not_cloneable() {
    let mut locked = rich_rule("z00-blocklist:ads:domains");
    locked["readOnlyReason"] = json!("This rule belongs to a blocklist.");
    let mut hashed = rich_rule("899-hashed");
    hashed["operator"] = json!({ "type": "list", "operand": "list", "operands": [
        { "type": "simple", "operand": "process.path", "data": "/usr/bin/curl" },
        { "type": "simple", "operand": "process.hash.md5",
          "data": "d41d8cd98f00b204e9800998ecf8427e" },
    ] });
    let store = store_of(vec![locked, hashed]);
    for name in ["z00-blocklist:ads:domains", "899-hashed"] {
        let found = cloneable_in(&store, name).expect("cached");
        assert!(
            found.not_editable.starts_with(NOT_CLONEABLE),
            "{}",
            found.not_editable
        );
        assert!(!found.not_editable.starts_with(NOT_EDITABLE));
    }
    assert!(cloneable_in(&store, "899-missing").is_none());
}

#[test]
fn looking_at_a_clone_changes_nothing() {
    let store = store_of(vec![rich_rule("899-curl-lan")]);
    let before = store.rules().len();
    let _ = cloneable_in(&store, "899-curl-lan");
    let _ = cloneable_in(&store, "899-curl-lan");
    assert_eq!(store.rules().len(), before);
    assert!(store.find_by_name("899-curl-lan-copy").is_none());
}
