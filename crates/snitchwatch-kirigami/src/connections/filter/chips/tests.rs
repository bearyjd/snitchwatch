use super::*;
use crate::connections::filter::{split_tokens, tokenize, ConnectionFilter};

fn kv(query: &str) -> Vec<(String, String)> {
    chips(query)
        .into_iter()
        .map(|c| (c.kind.as_str().to_string(), c.value))
        .collect()
}

fn pair(k: &str, v: &str) -> (String, String) {
    (k.to_string(), v.to_string())
}

#[test]
fn mixed_query_yields_one_chip_per_known_prefix_term_in_order() {
    let q =
        "firefox app:Fire verdict:deny host:github.com port:443 country:de \"app:x\" ip:1.2.3.4";
    assert_eq!(
        kv(q),
        vec![
            pair("app", "Fire"),
            pair("verdict", "deny"),
            pair("host", "github.com"),
            pair("port", "443"),
            pair("country", "de"),
        ],
        "free text, a quoted phrase and an unknown prefix are not chips"
    );
    assert!(chips(q).iter().all(|c| c.problem.is_none()));
}

#[test]
fn prefix_is_case_insensitive_and_chip_kind_is_lowercase() {
    assert_eq!(kv("HOST:Example.COM"), vec![pair("host", "Example.COM")]);
}

#[test]
fn value_with_spaces_round_trips_through_quotes() {
    let q = add_chip("", "app", "my app").unwrap();
    assert_eq!(q, "app:\"my app\"");
    assert_eq!(kv(&q), vec![pair("app", "my app")]);
    // And it still searches the way the text says.
    let f = ConnectionFilter::new(q, false);
    assert!(f.is_active());
}

#[test]
fn value_with_colons_needs_no_quotes_and_round_trips() {
    let q = add_chip("", "host", "fe80::1").unwrap();
    assert_eq!(q, "host:fe80::1");
    assert_eq!(kv(&q), vec![pair("host", "fe80::1")]);
    let q = add_chip("", "host", "[::1]:8080").unwrap();
    assert_eq!(kv(&q), vec![pair("host", "[::1]:8080")]);
}

#[test]
fn value_with_space_and_colon_round_trips() {
    let q = add_chip("", "app", "C:\\Program Files\\x").unwrap();
    assert_eq!(kv(&q), vec![pair("app", "C:\\Program Files\\x")]);
}

#[test]
fn a_double_quote_in_a_value_is_refused_not_mangled() {
    let err = add_chip("firefox", "app", "say \"hi\"").unwrap_err();
    assert!(err.contains("quote"), "{err}");
}

#[test]
fn empty_and_unknown_inputs_are_refused_with_a_reason() {
    assert!(add_chip("", "app", "   ").is_err());
    assert!(add_chip("", "colour", "red").is_err());
    assert!(add_chip("", "port", "abc").unwrap_err().contains("port"));
    assert!(add_chip("", "port", "99999").is_err());
    assert!(add_chip("", "verdict", "maybe")
        .unwrap_err()
        .contains("verdict"));
}

#[test]
fn add_appends_to_existing_text_and_keeps_it_verbatim() {
    let q = add_chip("  Fire  fox ", "port", "443").unwrap();
    assert_eq!(q, "  Fire  fox port:443");
    assert_eq!(kv(&q), vec![pair("port", "443")]);
}

#[test]
fn adding_the_same_chip_twice_changes_nothing() {
    let once = add_chip("host:a.com", "host", "A.com").unwrap();
    assert_eq!(once, "host:a.com");
}

#[test]
fn add_closes_an_unterminated_quote_so_the_new_term_is_not_swallowed() {
    let q = add_chip("app:\"my app", "port", "443").unwrap();
    assert_eq!(kv(&q), vec![pair("app", "my app"), pair("port", "443")]);
}

#[test]
fn remove_cuts_only_that_token_and_leaves_the_rest_byte_for_byte() {
    let q = "Fire  host:a.com \"two words\" port:443";
    assert_eq!(
        remove_chip(q, 0).as_deref(),
        Some("Fire \"two words\" port:443")
    );
    assert_eq!(
        remove_chip(q, 1).as_deref(),
        Some("Fire  host:a.com \"two words\"")
    );
    assert_eq!(remove_chip(q, 2), None, "no such chip");
}

#[test]
fn remove_of_a_quoted_value_removes_the_whole_quoted_token() {
    assert_eq!(remove_chip("x app:\"my app\" y", 0).as_deref(), Some("x y"));
}

#[test]
fn remove_the_only_chip_empties_the_query() {
    assert_eq!(remove_chip("host:a.com", 0).as_deref(), Some(""));
}

#[test]
fn chips_round_trip_add_then_remove_returns_the_original_query() {
    let base = "firefox \"two words\"";
    for (kind, value) in [
        ("app", "my app"),
        ("host", "fe80::1"),
        ("port", "443"),
        ("country", "DE"),
        ("verdict", "allow"),
    ] {
        let added = add_chip(base, kind, value).unwrap();
        let all = chips(&added);
        assert_eq!(all.len(), 1, "{kind}");
        assert_eq!(all[0].value, value);
        assert_eq!(remove_chip(&added, 0).as_deref(), Some(base), "{kind}");
    }
}

#[test]
fn malformed_terms_are_shown_with_a_reason_not_dropped() {
    let all = chips("port:abc verdict:maybe host: port:99999");
    assert_eq!(all.len(), 4);
    for c in &all {
        assert!(c.problem.is_some(), "{c:?} should carry a problem");
    }
    assert_eq!(all[0].value, "abc");
    assert!(all[0].problem.as_deref().unwrap().contains("not a port"));
    assert!(all[1].problem.as_deref().unwrap().contains("verdict"));
    assert_eq!(all[2].value, "");
    assert!(all[2].problem.as_deref().unwrap().contains("no value"));
    // The matching behaviour of those terms is unchanged.
    assert!(!ConnectionFilter::new("host:", false).is_active());
}

#[test]
fn an_unclosed_quote_on_a_chip_is_flagged() {
    let all = chips("app:\"my app");
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].value, "my app");
    assert!(all[0].problem.as_deref().unwrap().contains("quote"));
}

#[test]
fn a_malformed_chip_can_be_removed_like_any_other() {
    assert_eq!(remove_chip("a port:abc b", 0).as_deref(), Some("a b"));
}

#[test]
fn json_carries_kind_value_and_problem() {
    let json = chips_json("host:a.com port:abc", true);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v[0]["kind"], "host");
    assert_eq!(v[0]["value"], "a.com");
    assert!(v[0]["problem"].is_null());
    assert_eq!(v[1]["kind"], "port");
    assert!(v[1]["problem"].is_string());
    assert_eq!(chips_json("", true), "[]");
}

#[test]
fn spanned_tokenizer_agrees_with_split_tokens_and_spans_slice_the_input() {
    for q in [
        "",
        "   ",
        "a b",
        "  a   b  ",
        "app:\"my app\" x",
        "\"\" x",
        "\"a b\" c:d",
        "app:\"unterminated rest",
        "a\"b c\"d e",
        "héllo wörld port:443",
        "tab\tsep\nnl",
    ] {
        let toks = tokenize(q);
        let plain: Vec<(String, bool)> = toks.iter().map(|t| (t.text.clone(), t.phrase)).collect();
        assert_eq!(plain, split_tokens(q), "query {q:?}");
        for t in &toks {
            let slice = &q[t.start..t.end];
            assert!(!slice.is_empty());
            assert!(!slice.starts_with(char::is_whitespace), "{q:?} {slice:?}");
            assert!(
                !slice.ends_with(char::is_whitespace) || t.unterminated,
                "{q:?} {slice:?}"
            );
        }
    }
}

#[test]
fn a_country_chip_without_a_geoip_database_says_so_like_the_summary() {
    let all = chips_with("country:DE", false);
    let note = all[0]
        .problem
        .as_deref()
        .expect("flagged without a database");
    assert!(note.contains("no GeoIP database"), "{note}");
    // The same words the filter summary uses, from one place.
    let summary = ConnectionFilter::new("country:DE", false).summary();
    assert!(summary.contains(note), "{summary} / {note}");
    // With a database a valid code is a clean chip.
    assert_eq!(chips_with("country:DE", true)[0].problem, None);
    // The plain `chips` view assumes a database (it has no model to ask).
    assert_eq!(chips("country:DE")[0].problem, None);
}

#[test]
fn a_country_chip_that_is_not_a_two_letter_code_is_flagged_with_or_without_a_database() {
    for has_db in [true, false] {
        for bad in ["XYZ", "1", "d", "D3", "d-e"] {
            let all = chips_with(&format!("country:{bad}"), has_db);
            let note = all[0].problem.as_deref().unwrap_or_default();
            assert!(note.contains("two-letter"), "{bad} (db {has_db}): {note:?}");
        }
    }
    // Lower case is fine: matching upper-cases the code.
    assert_eq!(chips_with("country:de", true)[0].problem, None);
}

#[test]
fn the_json_view_flags_country_chips_by_database_state() {
    let flagged = |has_db| {
        let v: serde_json::Value = serde_json::from_str(&chips_json("country:DE", has_db)).unwrap();
        v[0]["problem"].is_string()
    };
    assert!(flagged(false));
    assert!(!flagged(true));
}

#[test]
fn a_filter_without_a_geo_resolver_reports_no_database() {
    assert!(!ConnectionFilter::new("country:DE", false).geo_database_installed());
}

#[test]
fn adding_an_equivalent_spelling_of_an_existing_chip_changes_nothing() {
    // Same port, same verdict: different text, same meaning.
    assert_eq!(add_chip("port:80", "port", "080").unwrap(), "port:80");
    assert_eq!(
        add_chip("verdict:allow", "verdict", "allowed").unwrap(),
        "verdict:allow"
    );
    assert_eq!(
        add_chip("verdict:Denied", "verdict", "deny").unwrap(),
        "verdict:Denied"
    );
    // A different value is still appended.
    assert_eq!(
        add_chip("port:80", "port", "8080").unwrap(),
        "port:80 port:8080"
    );
    assert_eq!(
        add_chip("verdict:allow", "verdict", "deny").unwrap(),
        "verdict:allow verdict:deny"
    );
}
