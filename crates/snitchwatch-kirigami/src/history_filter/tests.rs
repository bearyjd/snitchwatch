use super::*;
use serde_json::json;
use snitchwatch_bridge::history::reader_scope::ReadScope;

const NOW: i64 = 1_766_080_800_000;

fn parse(q: &str) -> HistoryTerms {
    parse_history_terms(q)
}

fn wire(q: &str) -> serde_json::Value {
    match parse(q).wire() {
        Wire::Filter(v) => v,
        other => panic!("{q}: {other:?}"),
    }
}

/// The problem on the `i`th chip, if any.
fn problem(t: &HistoryTerms, i: usize) -> Option<&str> {
    t.chips[i].problem.as_deref()
}

/// The bridge's own bounds: what a sendable filter must always pass.
fn bridge_accepts(t: &HistoryTerms) -> bool {
    ReadScope::new(t.filter.clone(), None, None, NOW).is_ok()
}

// ---- Connections regression: the shared grammar changed nothing there ----

#[test]
fn connections_chips_do_not_grow_the_history_only_prefixes() {
    use crate::connections::filter::chips::chips;
    assert!(chips("answered:rule proto:tcp rule:x").is_empty());
    let c = chips("app:fox answered:rule host:a");
    assert_eq!(c.len(), 2);
}

#[test]
fn connections_search_still_reads_history_prefixes_as_free_text() {
    use crate::connections::filter::ConnectionFilter;
    // Unchanged behaviour: not a typed term, so no summary note and active.
    let f = ConnectionFilter::new("proto:tcp", false);
    assert!(f.is_active());
    assert_eq!(f.summary(), "search \"proto:tcp\"");
}

// ---- terms -> wire filter ----

#[test]
fn empty_and_blank_queries_send_no_filter() {
    for q in ["", "   ", "\t \n"] {
        let t = parse(q);
        assert!(t.chips.is_empty(), "{q:?}");
        assert!(t.sendable());
        assert_eq!(t.wire(), Wire::Unfiltered);
    }
}

#[test]
fn every_field_lands_in_its_wire_name() {
    let v = wire("app:firefox host:example.org port:443 verdict:deny answered:rule proto:tcp rule:deny-telemetry");
    assert_eq!(
        v,
        json!({
            "apps": ["firefox"],
            "hosts": ["example.org"],
            "ports": [443],
            "actions": ["deny", "default-deny", "blocklist"],
            "answeredBy": ["rule"],
            "protocols": ["tcp"],
            "rules": ["deny-telemetry"],
        })
    );
}

#[test]
fn several_values_of_one_field_are_or_ed_in_query_order() {
    let v = wire("app:firefox app:/usr/bin/curl port:443 port:8443");
    assert_eq!(v["apps"], json!(["firefox", "/usr/bin/curl"]));
    assert_eq!(v["ports"], json!([443, 8443]));
}

#[test]
fn verdict_allow_and_deny_map_to_stored_actions() {
    assert_eq!(
        wire("verdict:allow")["actions"],
        json!(["allow", "default-allow"])
    );
    assert_eq!(
        wire("verdict:deny")["actions"],
        json!(["deny", "default-deny", "blocklist"])
    );
    // The aliases the Connections search accepts, in any case.
    assert_eq!(
        wire("verdict:ALLOWED")["actions"],
        json!(["allow", "default-allow"])
    );
    assert_eq!(
        wire("verdict:Denied")["actions"],
        json!(["deny", "default-deny", "blocklist"])
    );
}

#[test]
fn both_verdicts_are_the_union_without_repeats() {
    let t = parse("verdict:allow verdict:deny");
    assert_eq!(
        t.filter.actions,
        Some(
            [
                "allow",
                "default-allow",
                "deny",
                "default-deny",
                "blocklist"
            ]
            .map(String::from)
            .to_vec()
        )
    );
    assert!(t.sendable() && bridge_accepts(&t));
}

#[test]
fn verdicts_history_cannot_express_are_blocking_problems() {
    for v in ["pending", "blocklist", "nonsense"] {
        let t = parse(&format!("verdict:{v}"));
        assert!(problem(&t, 0).is_some(), "{v}");
        assert!(!t.sendable(), "{v}");
        assert_eq!(t.filter, Filter::default(), "{v}");
    }
}

#[test]
fn proto_is_lowercased_and_rule_keeps_its_case() {
    let t = parse("proto:TCP rule:Deny-Telemetry");
    assert_eq!(t.filter.protocols, Some(vec!["tcp".to_string()]));
    assert_eq!(t.filter.rules, Some(vec!["Deny-Telemetry".to_string()]));
}

#[test]
fn answered_takes_the_stored_values_in_any_case() {
    for v in [
        "rule",
        "default",
        "filter-paused",
        "no-answer",
        "gui",
        "unknown",
    ] {
        let t = parse(&format!("answered:{}", v.to_uppercase()));
        assert_eq!(t.filter.answered_by, Some(vec![v.to_string()]), "{v}");
        assert!(t.sendable() && bridge_accepts(&t));
    }
    let t = parse("answered:robot");
    assert!(problem(&t, 0).is_some() && !t.sendable());
    assert_eq!(t.filter.answered_by, None);
}

#[test]
fn prefixes_are_case_insensitive_and_quoted_values_keep_spaces() {
    let v = wire("APP:\"my app\" Host:Example.ORG");
    assert_eq!(v["apps"], json!(["my app"]));
    assert_eq!(v["hosts"], json!(["Example.ORG"]));
}

#[test]
fn a_value_may_hold_colons() {
    assert_eq!(wire("host:[::1]")["hosts"], json!(["[::1]"]));
    assert_eq!(wire("host:fe80::1")["hosts"], json!(["fe80::1"]));
}

#[test]
fn country_is_a_problem_chip_that_is_not_sent_but_does_not_block() {
    let t = parse("country:DE app:firefox");
    assert_eq!(t.chips.len(), 2);
    assert_eq!(t.chips[0].kind, HistoryChipKind::Country);
    assert_eq!(problem(&t, 0), Some(COUNTRY_NOT_AVAILABLE));
    assert_eq!(
        COUNTRY_NOT_AVAILABLE,
        "country: is not available in history."
    );
    assert!(!t.chips[0].blocks);
    assert!(t.sendable());
    assert_eq!(t.wire(), Wire::Filter(json!({"apps": ["firefox"]})));
    // Alone, it filters nothing, and says so: not blocked, not a filter.
    assert_eq!(parse("country:DE").wire(), Wire::Unfiltered);
}

#[test]
fn an_empty_value_is_a_blocking_problem() {
    for q in [
        "app:",
        "host:",
        "port:",
        "verdict:",
        "answered:",
        "proto:",
        "rule:",
    ] {
        let t = parse(q);
        assert_eq!(t.chips.len(), 1, "{q}");
        assert!(problem(&t, 0).is_some() && t.chips[0].blocks, "{q}");
        assert!(!t.sendable(), "{q}");
        assert_eq!(t.wire(), Wire::Blocked, "{q}");
    }
    // An empty quoted value is empty too.
    assert!(!parse("app:\"\"").sendable());
}

#[test]
fn free_text_and_unknown_prefixes_are_blocking_text_chips() {
    for q in ["firefox", "\"two words\"", "ip:1.2.3.4", "\"app:fox\""] {
        let t = parse(q);
        assert_eq!(t.chips.len(), 1, "{q}");
        assert_eq!(t.chips[0].kind, HistoryChipKind::Text, "{q}");
        assert!(t.chips[0].blocks && !t.sendable(), "{q}");
    }
}

#[test]
fn an_unclosed_quote_is_flagged_rather_than_swallowed() {
    let t = parse("app:\"my app host:x");
    assert_eq!(t.filter, Filter::default());
    assert!(problem(&t, 0).is_some_and(|p| p.contains("quote")));
    assert!(!t.sendable());
}

#[test]
fn an_unclosed_quote_blocks_for_every_kind_including_country() {
    for q in [
        "country:\"DE app:firefox",
        "country:\"DE verdict:deny",
        "app:x country:\"y host:z",
        "app:firefox country:\"x host:evil",
        "port:\"443 app:x",
        "verdict:\"deny app:x",
        "answered:\"gui app:x",
        "proto:\"tcp app:x",
        "rule:\"a app:x",
        // A lone quote has no text but still swallowed the rest.
        "\"",
        "app:fox \" host:x",
        "foo\"bar app:x",
    ] {
        let t = parse(q);
        assert!(!t.sendable(), "{q}");
        assert_eq!(t.wire(), Wire::Blocked, "{q}");
        assert!(
            t.chips
                .iter()
                .any(|c| c.blocks && c.problem.as_deref().is_some_and(|p| p.contains("quote"))),
            "{q}"
        );
    }
}

#[test]
fn a_nul_in_a_value_blocks_the_search_but_other_characters_are_searchable() {
    // LIKE reads a pattern only up to a NUL, so `%\0fox%` would match all.
    for kind in ["app", "host", "proto", "rule"] {
        for bad in ["x\u{0}y", "\u{0}"] {
            let t = parse(&format!("{kind}:\"{bad}\""));
            assert!(!t.sendable(), "{kind} {bad:?}");
            assert_eq!(t.filter, Filter::default(), "{kind} {bad:?}");
            assert!(t.chips[0].blocks, "{kind} {bad:?}");
        }
    }
    assert!(parse("app:\"a b\"").sendable());
    // A tab is matched literally by the bridge, and a Linux path can hold one.
    let t = parse("app:\"/opt/my\ttool\"");
    assert!(t.sendable());
    assert_eq!(t.filter.apps, Some(vec!["/opt/my\ttool".to_string()]));
    assert!(bridge_accepts(&t));
}

#[test]
fn a_sendable_query_holds_every_value_that_was_typed() {
    // Property over every ordered triple of fragments, quote breakers included:
    // if it may be sent, nothing but `country:` and repeats is missing.
    let frags = [
        "app:fox",
        "host:ex.org",
        "port:443",
        "port:abc",
        "country:\"DE",
        "country:DE",
        "\"",
        "rule:\"a b\"",
        "proto:TCP",
        "answered:GUI",
        "verdict:deny",
        "app:\"x",
        "app:FOX",
        "foo",
    ];
    let mut sendable = 0;
    for a in frags {
        for b in frags {
            for c in frags {
                let q = format!("{a} {b} {c}");
                let t = parse(&q);
                if !t.sendable() {
                    assert_eq!(t.wire(), Wire::Blocked, "{q}");
                    continue;
                }
                sendable += 1;
                for chip in t
                    .chips
                    .iter()
                    .filter(|c| c.kind != HistoryChipKind::Country)
                {
                    let f = &t.filter;
                    let v = chip.value.as_str();
                    let held = match chip.kind {
                        HistoryChipKind::App => {
                            f.apps.iter().flatten().any(|x| x.eq_ignore_ascii_case(v))
                        }
                        HistoryChipKind::Host => {
                            f.hosts.iter().flatten().any(|x| x.eq_ignore_ascii_case(v))
                        }
                        HistoryChipKind::Port => f
                            .ports
                            .iter()
                            .flatten()
                            .any(|x| Some(*x) == v.parse::<i64>().ok()),
                        HistoryChipKind::Rule => f.rules.iter().flatten().any(|x| x == v),
                        HistoryChipKind::Proto => f
                            .protocols
                            .iter()
                            .flatten()
                            .any(|x| x.eq_ignore_ascii_case(v)),
                        HistoryChipKind::Answered => f
                            .answered_by
                            .iter()
                            .flatten()
                            .any(|x| x.eq_ignore_ascii_case(v)),
                        HistoryChipKind::Verdict => f.actions.as_ref().is_some_and(|a| {
                            verdict_actions(v).is_some_and(|w| w.iter().all(|x| a.contains(x)))
                        }),
                        HistoryChipKind::Text | HistoryChipKind::Country => false,
                    };
                    assert!(held, "{q}: {:?} is missing", chip.kind);
                }
            }
        }
    }
    assert!(sendable > 100, "the corpus must exercise the sendable path");
}

#[test]
fn only_ascii_case_folding_is_applied_to_enumerated_values() {
    // Kelvin sign is not `k`: no known source of the answer is spelled so.
    assert!(!parse("answered:un\u{212A}nown").sendable());
    assert!(!parse("verdict:\u{212A}").sendable());
    // 9 dotted capitals would lowercase to 18 characters; ASCII folding keeps
    // them 9, so the length message is not shown for a short value.
    let t = parse(&format!("proto:{}", "\u{130}".repeat(9)));
    assert!(t.sendable() && bridge_accepts(&t));
    assert_eq!(
        t.filter.protocols.as_ref().map(|p| p[0].chars().count()),
        Some(9)
    );
}

#[test]
fn a_port_is_digits_only() {
    for v in ["+443", "+0", "٤٤٣"] {
        let t = parse(&format!("port:\"{v}\""));
        assert!(!t.sendable(), "{v}");
        assert_eq!(t.filter.ports, None, "{v}");
    }
}

#[test]
fn bad_ports_are_blocking_problems() {
    for v in ["abc", "65536", "99999", "-1", "+", "8 0", "0x50"] {
        let t = parse(&format!("port:\"{v}\""));
        assert!(problem(&t, 0).is_some() && !t.sendable(), "{v}");
        assert_eq!(t.filter.ports, None, "{v}");
    }
    assert_eq!(wire("port:0")["ports"], json!([0]));
    assert_eq!(wire("port:65535")["ports"], json!([65535]));
}

// ---- bounds mirror the server ----

#[test]
fn substring_values_are_one_to_128_characters_counted_as_characters() {
    let ok = "a".repeat(128);
    assert!(parse(&format!("app:{ok}")).sendable());
    let long = "a".repeat(129);
    let t = parse(&format!("app:{long} host:{long}"));
    assert!(problem(&t, 0).is_some() && problem(&t, 1).is_some() && !t.sendable());
    assert_eq!(t.filter, Filter::default());
    // 128 two-byte characters are 256 bytes but still allowed.
    let wide = "é".repeat(128);
    let t = parse(&format!("app:{wide}"));
    assert!(t.sendable() && bridge_accepts(&t));
    assert!(!parse(&format!("app:{wide}é")).sendable());
}

#[test]
fn proto_and_rule_length_bounds() {
    let t = parse(&format!("proto:{}", "p".repeat(16)));
    assert!(t.sendable() && bridge_accepts(&t));
    assert!(!parse(&format!("proto:{}", "p".repeat(17))).sendable());
    let t = parse(&format!("rule:{}", "r".repeat(256)));
    assert!(t.sendable() && bridge_accepts(&t));
    assert!(!parse(&format!("rule:{}", "r".repeat(257))).sendable());
    // Multi-byte characters count as characters, as on the bridge.
    let t = parse(&format!(
        "proto:{} rule:{}",
        "é".repeat(16),
        "é".repeat(256)
    ));
    assert!(t.sendable() && bridge_accepts(&t));
}

#[test]
fn at_most_four_substring_values_and_eight_of_the_rest() {
    let t = parse("app:a app:b app:c app:d app:e");
    assert_eq!(t.filter.apps.as_ref().map(Vec::len), Some(4));
    assert!(problem(&t, 4).is_some() && t.chips[4].blocks && !t.sendable());
    let t = parse("host:a host:b host:c host:d host:e");
    assert!(problem(&t, 4).is_some() && !t.sendable());
    let t = parse("port:1 port:2 port:3 port:4 port:5 port:6 port:7 port:8 port:9");
    assert_eq!(t.filter.ports.as_ref().map(Vec::len), Some(8));
    assert!(problem(&t, 8).is_some() && !t.sendable());
    let t = parse("rule:a rule:b rule:c rule:d rule:e rule:f rule:g rule:h rule:i");
    assert!(problem(&t, 8).is_some() && !t.sendable());
    let t = parse("proto:a proto:b proto:c proto:d proto:e proto:f proto:g proto:h proto:i");
    assert_eq!(t.filter.protocols.as_ref().map(Vec::len), Some(8));
    assert!(problem(&t, 8).is_some() && t.chips[8].blocks && !t.sendable());
    assert!(bridge_accepts(&t));
    let t = parse("proto:a proto:b proto:c proto:d proto:e proto:f proto:g proto:h");
    assert!(t.sendable() && bridge_accepts(&t));
    let t = parse("rule:a rule:b rule:c rule:d rule:e rule:f rule:g rule:h");
    assert!(t.sendable() && bridge_accepts(&t));
    // Exactly at each cap is fine.
    let t = parse("app:a app:b app:c app:d");
    assert!(t.sendable() && bridge_accepts(&t));
}

#[test]
fn at_most_24_values_in_total() {
    // 4 + 4 + 8 + 8 = 24 values exactly.
    let full = "app:a app:b app:c app:d host:a host:b host:c host:d \
                port:1 port:2 port:3 port:4 port:5 port:6 port:7 port:8 \
                rule:a rule:b rule:c rule:d rule:e rule:f rule:g rule:h";
    let t = parse(full);
    assert!(t.sendable() && bridge_accepts(&t));
    let t = parse(&format!("{full} proto:tcp"));
    assert_eq!(t.chips.len(), 25);
    assert!(problem(&t, 24).is_some() && t.chips[24].blocks && !t.sendable());
    assert_eq!(t.filter.protocols, None);
    assert!(
        bridge_accepts(&t),
        "what is left is still inside the bounds"
    );
}

#[test]
fn a_verdict_counts_every_action_it_expands_to_against_the_total() {
    // 22 values, then `verdict:deny` would add 3 -> 25.
    let t = parse(
        "app:a app:b app:c app:d host:a host:b host:c host:d \
         port:1 port:2 port:3 port:4 port:5 port:6 port:7 port:8 \
         rule:a rule:b rule:c rule:d rule:e rule:f verdict:deny",
    );
    assert!(problem(&t, 22).is_some() && !t.sendable());
    assert_eq!(t.filter.actions, None);
    assert!(bridge_accepts(&t));
}

#[test]
fn repeated_terms_are_sent_once_and_flagged_without_blocking() {
    for q in [
        "app:fox app:FOX",
        "host:Ex.org host:ex.ORG",
        "port:80 port:080",
        "verdict:allow verdict:allowed",
        "proto:tcp proto:TCP",
        "rule:a rule:a",
        "answered:rule answered:RULE",
    ] {
        let t = parse(q);
        assert_eq!(t.chips.len(), 2, "{q}");
        assert!(problem(&t, 0).is_none(), "{q}");
        assert!(problem(&t, 1).is_some() && !t.chips[1].blocks, "{q}");
        assert!(t.sendable() && bridge_accepts(&t), "{q}");
    }
    let v = wire("app:fox app:FOX");
    assert_eq!(v["apps"], json!(["fox"]));
}

#[test]
fn case_folding_is_ascii_only_and_rules_are_case_sensitive() {
    // LIKE folds A-Z only, so these are different values for the bridge.
    assert_eq!(parse("app:É app:é").filter.apps.map(|a| a.len()), Some(2));
    assert_eq!(
        parse("rule:A rule:a").filter.rules.map(|a| a.len()),
        Some(2)
    );
}

#[test]
fn a_dropped_term_leaves_no_wire_filter_but_the_rest_stays_for_display() {
    let t = parse("app:fox port:abc host:ex.org");
    assert!(!t.sendable());
    // Nothing partial can be sent: that would search wider than typed.
    assert_eq!(t.wire(), Wire::Blocked);
    assert_eq!(t.filter.apps, Some(vec!["fox".to_string()]));
    assert_eq!(t.filter.hosts, Some(vec!["ex.org".to_string()]));
}

#[test]
fn every_sendable_result_is_accepted_by_the_bridge() {
    let queries = [
        "app:fox",
        "app:fox host:a port:1 verdict:allow verdict:deny answered:gui proto:udp rule:r",
        "country:FR port:443",
        "app:a app:b app:c app:d app:e port:x",
        "app:\"a b\" app:\"A B\"",
        "port:0 port:65535 port:65536",
    ];
    for q in queries {
        let t = parse(q);
        assert!(bridge_accepts(&t), "{q}");
        if let Wire::Filter(v) = t.wire() {
            // And the JSON itself decodes as the bridge's wire type.
            let back: Filter = serde_json::from_value(v).unwrap();
            assert_eq!(back, t.filter, "{q}");
        }
    }
}

#[test]
fn the_bridge_refuses_what_the_parser_drops() {
    // The agreement is not vacuous: hand-build the over-cap filter the parser
    // refused to send and the bridge says no.
    let over = Filter {
        apps: Some((0..5).map(|i| format!("a{i}")).collect()),
        ..Filter::default()
    };
    assert!(ReadScope::new(over, None, None, NOW).is_err());
    let refused = |f: Filter| ReadScope::new(f, None, None, NOW).is_err();
    let many = |n: usize| (0..n).map(|i| format!("v{i}")).collect::<Vec<_>>();
    // One past each edge the parser mirrors.
    assert!(refused(Filter {
        protocols: Some(vec!["p".repeat(17)]),
        ..Filter::default()
    }));
    assert!(refused(Filter {
        rules: Some(vec!["r".repeat(257)]),
        ..Filter::default()
    }));
    assert!(refused(Filter {
        protocols: Some(many(9)),
        ..Filter::default()
    }));
    assert!(refused(Filter {
        rules: Some(many(9)),
        ..Filter::default()
    }));
    assert!(refused(Filter {
        apps: Some(vec!["a".repeat(129)]),
        ..Filter::default()
    }));
    // 4 + 4 + 8 + 8 = 24 is the last total the bridge takes; 25 is refused.
    let full = Filter {
        apps: Some(many(4)),
        hosts: Some(many(4)),
        ports: Some((1..=8).collect()),
        rules: Some(many(8)),
        ..Filter::default()
    };
    assert!(!refused(full.clone()));
    assert!(refused(Filter {
        protocols: Some(many(1)),
        ..full
    }));
}

// ---- chips for QML ----

#[test]
fn chips_json_carries_kind_value_problem_and_blocks() {
    let t = parse("app:fox country:DE");
    let v: serde_json::Value = serde_json::from_str(&t.chips_json()).unwrap();
    assert_eq!(
        v,
        json!([
            {"kind":"app","value":"fox","problem":null,"blocks":false},
            {"kind":"country","value":"DE","problem":COUNTRY_NOT_AVAILABLE,"blocks":false},
        ])
    );
    assert_eq!(parse("").chips_json(), "[]");
}

// ---- no value reaches a log line ----

#[test]
fn debug_output_never_holds_a_filter_value() {
    let canary = "canary-zq81";
    let t = parse(&format!(
        "app:{canary} host:{canary} port:443 rule:{canary} proto:{canary} country:{canary} {canary}"
    ));
    let text = format!(
        "{t:?} {:?} {:#?} {:?}",
        t.chips,
        t.chips[0],
        crate::chip_grammar::tokenize(&format!("app:{canary} \"{canary}"))
    );
    assert!(!text.contains(canary), "{text}");
    assert!(!text.contains("443"), "{text}");
    for c in &t.chips {
        if let Some(p) = &c.problem {
            assert!(!p.contains(canary), "{p}");
        }
    }
}

#[test]
fn the_new_modules_have_no_logging_calls() {
    for (name, src) in [
        ("history_filter.rs", include_str!("../history_filter.rs")),
        ("history_range.rs", include_str!("../history_range.rs")),
        ("chip_grammar.rs", include_str!("../chip_grammar.rs")),
    ] {
        for needle in [
            "tracing::",
            "log::",
            "println!",
            "eprintln!",
            "dbg!",
            "warn!(",
            "info!(",
            "debug!(",
            "error!(",
            "trace!(",
        ] {
            assert!(!src.contains(needle), "{name} uses {needle}");
        }
    }
}

// ---- review fixes: the wire is three-state, quotes are not guessed ----

#[test]
fn a_blocked_query_is_blocked_never_an_unfiltered_or_partial_search() {
    // The fail-open the review found: `app:fox port:abc` must not be
    // expressible as "no filter" or as `{apps: [fox]}`.
    for q in [
        "app:fox port:abc",
        "port:abc",
        "app:fox foo",
        "app:fox rule:",
    ] {
        assert_eq!(parse(q).wire(), Wire::Blocked, "{q}");
    }
    assert_eq!(parse("").wire(), Wire::Unfiltered);
    assert_eq!(parse("country:DE").wire(), Wire::Unfiltered);
    assert_eq!(
        parse("app:fox app:fox").wire(),
        Wire::Filter(json!({"apps": ["fox"]}))
    );
}

#[test]
fn a_quote_inside_a_value_is_a_blocking_problem_not_a_stripped_value() {
    for q in [
        "rule:a\"b\"c",
        "app:\"a\"b",
        "rule:\"a\"\"b\"",
        "ap\"p\":x",
        "app:\"a b\"c",
        "country:a\"b\"c",
    ] {
        let t = parse(q);
        assert!(!t.sendable(), "{q}");
        assert_eq!(t.wire(), Wire::Blocked, "{q}");
        assert_eq!(t.filter, Filter::default(), "{q}");
        assert!(
            t.chips
                .iter()
                .any(|c| c.blocks && c.problem.as_deref() == Some(STRAY_QUOTE)),
            "{q}"
        );
    }
    // A quote that wraps the whole value stays fine, spaces and colons too.
    assert_eq!(wire("rule:\"a b\""), json!({"rules": ["a b"]}));
    assert_eq!(
        wire("app:\"/x/a:b\" host:ex.org"),
        json!({"apps": ["/x/a:b"], "hosts": ["ex.org"]})
    );
}

#[test]
fn an_empty_phrase_is_skipped() {
    assert!(parse("\"\"").chips.is_empty());
    let t = parse("app:fox \"\"");
    assert_eq!(t.chips.len(), 1);
    assert_eq!(t.wire(), Wire::Filter(json!({"apps": ["fox"]})));
}

#[test]
fn every_shared_and_history_prefix_maps_to_its_own_kind() {
    for prefix in SHARED_PREFIXES.iter().chain(HISTORY_PREFIXES.iter()) {
        let t = parse(&format!("{prefix}:x"));
        assert_eq!(t.chips.len(), 1, "{prefix}");
        assert_eq!(t.chips[0].kind.name(), *prefix, "{prefix}");
    }
}

#[test]
fn a_filter_too_big_for_one_request_is_refused_not_sent() {
    // Eight rules of 255 backslashes: each is valid alone, but JSON escaping
    // doubles them and the frame would pass the bridge's 4096-byte limit.
    let q: String = (0..8)
        .map(|i| format!("rule:\"{}{i}\" ", "\\".repeat(255)))
        .collect();
    let t = parse(&q);
    assert!(
        bridge_accepts(&t),
        "what is held is within the bridge's bounds"
    );
    assert!(!t.sendable(), "a term had to be refused");
    assert_eq!(t.wire(), Wire::Blocked);
    assert!(t
        .chips
        .iter()
        .any(|c| c.problem.as_deref() == Some(FILTER_TOO_BIG)));
    // What was kept serialises under the cap, so the largest sendable frame
    // is decodable.
    let kept = serde_json::to_string(&t.filter).unwrap();
    assert!(kept.len() <= FILTER_JSON_MAX);
    let frame = json!({
        "action": "historyQuery",
        "requestId": "r".repeat(64),
        "cursor": {"generation": u64::MAX, "tsMs": i64::MAX, "id": i64::MAX,
                   "filterDigest": "f".repeat(64)},
        "limit": 500,
        "filter": serde_json::from_str::<serde_json::Value>(&kept).unwrap(),
        "range": {"fromMs": i64::MAX, "toMs": i64::MAX},
    })
    .to_string();
    assert!(frame.len() <= 4096, "{}", frame.len());
}
