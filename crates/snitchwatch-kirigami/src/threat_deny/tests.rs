use serde_json::{json, Value};

use super::*;
use crate::rules::editor::{check, MatchKind};

#[test]
fn an_exact_address_is_one_dest_ip_condition_and_never_more() {
    let draft = draft_for("203.0.113.9", false).expect("a draft");
    assert_eq!(draft.action, "deny");
    assert_eq!(draft.duration, "always");
    assert!(draft.enabled);
    assert_eq!(draft.conditions.len(), 1, "no program, no port: {draft:?}");
    let condition = &draft.conditions[0];
    assert_eq!(condition.operand, "dest.ip");
    assert_eq!(condition.kind, MatchKind::Exact);
    assert_eq!(condition.value, "203.0.113.9");
    assert!(!draft.name.is_empty());
    let checked = check(&draft, None);
    assert!(checked.problems.is_empty(), "{:?}", checked.problems);
}

#[test]
fn a_range_is_one_dest_network_condition_and_passes_the_policy() {
    let draft = draft_for("198.51.100.0/24", true).expect("a draft");
    assert_eq!(draft.conditions.len(), 1);
    let condition = &draft.conditions[0];
    assert_eq!(condition.operand, "dest.network");
    assert_eq!(condition.kind, MatchKind::Network);
    assert_eq!(condition.value, "198.51.100.0/24");
    let checked = check(&draft, None);
    assert!(checked.problems.is_empty(), "{:?}", checked.problems);
    let v6 = draft_for("2001:db8::/32", true).expect("a v6 draft");
    assert_eq!(v6.conditions[0].value, "2001:db8::/32");
}

#[test]
fn anything_that_is_not_an_address_or_a_clean_range_gives_no_draft() {
    for text in [
        "",
        "example.com",
        "1.2.3.4 or x",
        "1.2.3.4\n5.6.7.8",
        "1.2.3.4/24x",
        " 1.2.3.4",
        "<b>1.2.3.4</b>",
        "999.1.1.1",
    ] {
        assert!(draft_for(text, false).is_none(), "exact {text:?}");
        assert!(draft_for(text, true).is_none(), "network {text:?}");
    }
    // Host bits set: the range would not be what the feed said.
    assert!(draft_for("198.51.100.7/24", true).is_none());
    // A range of one address is not a range; an address is not a range.
    assert!(draft_for("198.51.100.7/32", true).is_none());
    assert!(draft_for("2001:db8::1/128", true).is_none());
    assert!(draft_for("198.51.100.7", true).is_none());
    // A range is never an exact address.
    assert!(draft_for("198.51.100.0/24", false).is_none());
}

#[test]
fn a_mapped_ipv4_address_is_written_as_ipv4() {
    let draft = draft_for("::ffff:203.0.113.9", false).expect("a draft");
    assert_eq!(draft.conditions[0].value, "203.0.113.9");
    let v6 = draft_for("2001:DB8::1", false).expect("a v6 draft");
    assert_eq!(v6.conditions[0].value, "2001:db8::1");
}

fn finding(ip: &str, entry: &str) -> Value {
    json!({"feedId":"f","matchedEntry":entry,"connection":{"dstIp":ip}})
}

#[test]
fn a_single_address_entry_offers_only_the_exact_deny() {
    let one = finding("203.0.113.9", "203.0.113.9");
    let choices = choices(&one, std::slice::from_ref(&one));
    assert_eq!(choices["address"], "203.0.113.9");
    assert_eq!(choices["network"], "");
}

#[test]
fn a_range_entry_counts_addresses_and_findings_inside_it() {
    let a = finding("198.51.100.5", "198.51.100.0/24");
    let b = finding("198.51.100.200", "198.51.100.0/24");
    let c = finding("203.0.113.9", "203.0.113.0/28");
    let out = choices(&a, &[a.clone(), b, c]);
    assert_eq!(out["address"], "198.51.100.5");
    assert_eq!(out["network"], "198.51.100.0/24");
    assert_eq!(out["networkAddresses"], "256");
    assert_eq!(out["networkFindings"], 2);
    let text = out["networkText"].as_str().unwrap();
    assert!(
        text.contains("198.51.100.0/24") && text.contains("256 addresses"),
        "{text}"
    );
    assert!(text.contains("2 of the findings listed here"), "{text}");
    assert!(text.contains("Nothing is blocked until you save"), "{text}");
}

#[test]
fn address_counts_are_exact_for_v4_and_a_power_of_two_for_v6() {
    let big = finding("2001:db8::5", "2001:db8::/32");
    let out = choices(&big, std::slice::from_ref(&big));
    assert_eq!(out["networkAddresses"], "2^96");
    let v4 = finding("1.10.16.9", "1.10.16.0/20");
    assert_eq!(
        choices(&v4, std::slice::from_ref(&v4))["networkAddresses"],
        "4096"
    );
    // Never overflows, even for the widest prefix the parser could be given.
    let wide = finding("2001::1", "2000::/3");
    assert_eq!(
        choices(&wide, std::slice::from_ref(&wide))["networkAddresses"],
        "2^125"
    );
}

#[test]
fn a_hostile_entry_or_address_offers_nothing() {
    let hostile = finding("<img src=x>", "<b>10.0.0.0/8</b>");
    let out = choices(&hostile, std::slice::from_ref(&hostile));
    assert_eq!(out["address"], "");
    assert_eq!(out["network"], "");
    assert_eq!(choices(&json!({}), &[])["address"], "");
    assert_eq!(choices(&Value::Null, &[])["network"], "");
}

#[test]
fn clean_keeps_ordinary_text_and_caps_by_characters() {
    assert_eq!(clean("curl", 10), "curl");
    assert_eq!(clean("exactly-10", 10), "exactly-10");
    assert_eq!(clean("abcdefghijkl", 10), "abcdefghi…");
    let wide = "é".repeat(20);
    assert_eq!(clean(&wide, 5).chars().count(), 5);
    assert_eq!(clean("", 5), "");
}

#[test]
fn clean_removes_control_and_direction_override_characters() {
    assert_eq!(clean("a\u{0}b\nc\td\u{7f}e\u{1b}[31m", 50), "abcde[31m");
    assert_eq!(clean("evil\u{202E}gpj.exe", 50), "evilgpj.exe");
    assert_eq!(clean("x\u{2066}y\u{2069}z\u{200F}\u{061C}", 50), "xyz");
}

#[test]
fn clean_leaves_markup_as_literal_text() {
    let hostile = "<b>bold</b><img src=\"http://x/\"><a href=\"file:///etc\">go</a>";
    assert_eq!(clean(hostile, 200), hostile);
}

#[test]
fn clean_value_walks_every_string_and_applies_the_field_caps() {
    let mut value = json!({
        "findings": [{"feedName": "n".repeat(300), "matchedEntry": "1.2.3.0/24\u{202E}",
            "count": 4, "connection": {"process": "p".repeat(500), "dstPort": 443}}],
        "other": "o".repeat(1000)
    });
    clean_value(&mut value, 256);
    let f = &value["findings"][0];
    assert_eq!(f["feedName"].as_str().unwrap().chars().count(), 80);
    assert_eq!(f["matchedEntry"], "1.2.3.0/24");
    assert_eq!(f["count"], 4);
    assert_eq!(
        f["connection"]["process"].as_str().unwrap().chars().count(),
        128
    );
    assert_eq!(f["connection"]["dstPort"], 443);
    assert_eq!(value["other"].as_str().unwrap().chars().count(), 256);
}
