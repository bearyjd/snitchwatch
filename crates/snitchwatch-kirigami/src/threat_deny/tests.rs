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

/// The addresses of `findings`, as the page parses them once per reply.
fn addresses(findings: &[&Value]) -> Vec<Option<IpAddr>> {
    findings.iter().map(|f| finding_ip(f)).collect()
}

#[test]
fn a_single_address_entry_offers_only_the_exact_deny() {
    let one = finding("203.0.113.9", "203.0.113.9");
    let choices = choices(&one, &addresses(&[&one]));
    assert_eq!(choices["address"], "203.0.113.9");
    assert_eq!(choices["network"], "");
}

#[test]
fn a_range_entry_counts_addresses_and_findings_inside_it() {
    let a = finding("198.51.100.5", "198.51.100.0/24");
    let b = finding("198.51.100.200", "198.51.100.0/24");
    let c = finding("203.0.113.9", "203.0.113.0/28");
    let out = choices(&a, &addresses(&[&a, &b, &c]));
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
    let out = choices(&big, &addresses(&[&big]));
    assert_eq!(out["networkAddresses"], "2^96");
    let v4 = finding("1.10.16.9", "1.10.16.0/20");
    assert_eq!(choices(&v4, &addresses(&[&v4]))["networkAddresses"], "4096");
    // Never overflows, even for the widest prefixes the bridge accepts.
    let wide = finding("2001::1", "2001::/16");
    assert_eq!(
        choices(&wide, &addresses(&[&wide]))["networkAddresses"],
        "2^112"
    );
    let wide4 = finding("11.1.2.3", "11.0.0.0/8");
    assert_eq!(
        choices(&wide4, &addresses(&[&wide4]))["networkAddresses"],
        "16777216"
    );
}

#[test]
fn a_hostile_entry_or_address_offers_nothing() {
    let hostile = finding("<img src=x>", "<b>10.0.0.0/8</b>");
    let out = choices(&hostile, &addresses(&[&hostile]));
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

#[test]
fn clean_removes_every_look_alike_the_bridge_does() {
    // U+2028/2029 break the line in a Qt label even as plain text; zero-width
    // and other format characters hide or reorder text.
    for c in [
        '\u{2028}',
        '\u{2029}',
        '\u{200B}',
        '\u{200C}',
        '\u{200D}',
        '\u{2060}',
        '\u{FEFF}',
        '\u{00AD}',
        '\u{061C}',
        '\u{202E}',
        '\u{2066}',
        '\u{E0041}',
        '\u{FE0F}',
        '\u{034F}',
    ] {
        assert_eq!(
            clean(&format!("ev{c}il"), 50),
            "evil",
            "U+{:04X} must go",
            c as u32
        );
    }
    assert_eq!(clean("名前 é-.", 50), "名前 é-.");
}

#[test]
fn a_range_must_be_one_the_bridge_would_have_listed() {
    // Floors of the bridge (/8 for IPv4, /16 for IPv6) and non-public space.
    for text in [
        "0.0.0.0/0",
        "1.0.0.0/1",
        "8.0.0.0/7",
        "10.0.0.0/8",
        "10.1.0.0/16",
        "127.0.0.0/8",
        "192.168.0.0/16",
        "172.16.0.0/12",
        "100.64.0.0/10",
        "169.254.0.0/16",
        "224.0.0.0/4",
        "192.0.0.0/24",
        "198.18.0.0/15",
        "2000::/15",
        "fc00::/7",
        "fe80::/10",
        "ff00::/8",
        "::/0",
    ] {
        assert!(draft_for(text, true).is_none(), "{text} must be refused");
        let f = finding("203.0.113.9", text);
        assert_eq!(
            choices(&f, &addresses(&[&f]))["network"],
            "",
            "{text} must not be offered"
        );
    }
    // What it keeps: the floors themselves and ordinary public ranges.
    for text in ["11.0.0.0/8", "1.10.16.0/20", "2001:db8::/32", "2a00::/16"] {
        assert!(draft_for(text, true).is_some(), "{text}");
    }
}

#[test]
fn choices_are_computed_once_per_reply_and_bounded_by_the_cap() {
    let mut findings: Vec<Value> = (0..5000)
        .map(|i| {
            finding(
                &format!("198.51.{}.{}", i / 250 % 200, i % 250 + 1),
                "198.51.0.0/16",
            )
        })
        .collect();
    findings.push(json!("not an object"));
    findings.insert(0, Value::Null);
    attach_choices(&mut findings);
    assert_eq!(findings.len(), 200, "the bridge's own cap, nothing more");
    assert!(findings.iter().all(Value::is_object));
    let first = &findings[0]["choices"];
    assert_eq!(first["network"], "198.51.0.0/16");
    // Counted among the findings kept, not among the 5000 that were sent.
    assert_eq!(first["networkFindings"], 200);
    assert_eq!(first["address"], findings[0]["connection"]["dstIp"]);
    // A finding that brings its own `choices` does not keep it.
    let mut hostile =
        vec![json!({"choices": {"address": "evil"}, "connection": {"dstIp": "1.2.3.4"}})];
    attach_choices(&mut hostile);
    assert_eq!(hostile[0]["choices"]["address"], "1.2.3.4");
}
