//! The history filter: bounds, range and digest. The SQL is in
//! `reader_filter_sql_tests`.

use super::reader_filter::{Filter, FilterError, Range, Scope};

pub(super) const NOW: i64 = 1_766_000_000_000;
pub(super) const DAY: i64 = 86_400_000;

pub(super) fn strs(v: &[&str]) -> Option<Vec<String>> {
    Some(v.iter().map(|s| (*s).to_owned()).collect())
}

pub(super) fn scope(filter: Filter) -> Scope {
    Scope::new(filter, None, NOW).unwrap()
}

fn refused(filter: Filter) -> FilterError {
    Scope::new(filter, None, NOW).expect_err("refused")
}

pub(super) fn chars(c: char, n: usize) -> String {
    std::iter::repeat_n(c, n).collect()
}

// --- bounds ---------------------------------------------------------------

#[test]
fn substring_fields_take_one_to_128_characters_and_at_most_four_values() {
    for field in ["apps", "hosts"] {
        let make = |values: Vec<String>| match field {
            "apps" => Filter {
                apps: Some(values),
                ..Filter::default()
            },
            _ => Filter {
                hosts: Some(values),
                ..Filter::default()
            },
        };
        let long = chars('é', 128); // 128 characters, 256 bytes
        assert!(Scope::new(make(vec![long]), None, NOW).is_ok(), "{field}");
        assert!(Scope::new(make(vec!["a".into()]), None, NOW).is_ok());
        assert!(matches!(
            refused(make(vec![String::new()])),
            FilterError::Length(_)
        ));
        assert!(matches!(
            refused(make(vec![chars('a', 129)])),
            FilterError::Length(_)
        ));
        let four: Vec<String> = (0..4).map(|i| format!("v{i}")).collect();
        assert!(Scope::new(make(four.clone()), None, NOW).is_ok());
        let mut five = four;
        five.push("v4".into());
        assert!(matches!(refused(make(five)), FilterError::TooMany(_)));
        assert!(matches!(refused(make(vec![])), FilterError::Empty(_)));
        let dup = vec!["same".to_owned(), "same".to_owned()];
        assert!(matches!(refused(make(dup)), FilterError::Duplicate(_)));
    }
}

#[test]
fn ports_are_zero_to_65535_at_most_eight_with_no_duplicates() {
    let ports = |p: Vec<i64>| Filter {
        ports: Some(p),
        ..Filter::default()
    };
    assert!(Scope::new(ports(vec![0, 65_535]), None, NOW).is_ok());
    for bad in [-1, 65_536, i64::MAX, i64::MIN] {
        assert_eq!(refused(ports(vec![80, bad])), FilterError::Port);
    }
    assert!(Scope::new(ports((1..=8).collect()), None, NOW).is_ok());
    assert!(matches!(
        refused(ports((1..=9).collect())),
        FilterError::TooMany(_)
    ));
    assert!(matches!(refused(ports(vec![])), FilterError::Empty(_)));
    assert!(matches!(
        refused(ports(vec![443, 443])),
        FilterError::Duplicate(_)
    ));
}

#[test]
fn actions_and_answered_by_take_only_the_stored_values() {
    let actions = |v: &[&str]| Filter {
        actions: strs(v),
        ..Filter::default()
    };
    let answered = |v: &[&str]| Filter {
        answered_by: strs(v),
        ..Filter::default()
    };
    for ok in super::record::ACTIONS {
        assert!(Scope::new(actions(&[ok]), None, NOW).is_ok(), "{ok}");
    }
    for ok in super::record::ANSWERED_BY {
        assert!(Scope::new(answered(&[ok]), None, NOW).is_ok(), "{ok}");
    }
    for bad in ["Allow", "ALLOW", "allow ", "", "block", "gui"] {
        assert!(
            matches!(refused(actions(&[bad])), FilterError::Unknown(_)),
            "{bad:?}"
        );
    }
    for bad in ["Rule", "allow", "", "user"] {
        assert!(
            matches!(refused(answered(&[bad])), FilterError::Unknown(_)),
            "{bad:?}"
        );
    }
    assert!(matches!(
        refused(actions(&["deny", "deny"])),
        FilterError::Duplicate(_)
    ));
    assert!(matches!(refused(actions(&[])), FilterError::Empty(_)));
}

#[test]
fn protocols_are_1_to_16_and_rules_1_to_256_characters() {
    let protocols = |s: &str| Filter {
        protocols: strs(&[s]),
        ..Filter::default()
    };
    let rules = |s: &str| Filter {
        rules: strs(&[s]),
        ..Filter::default()
    };
    assert!(Scope::new(protocols(&chars('t', 16)), None, NOW).is_ok());
    assert!(matches!(
        refused(protocols(&chars('t', 17))),
        FilterError::Length(_)
    ));
    assert!(matches!(refused(protocols("")), FilterError::Length(_)));
    assert!(Scope::new(rules(&chars('r', 256)), None, NOW).is_ok());
    assert!(matches!(
        refused(rules(&chars('r', 257))),
        FilterError::Length(_)
    ));
    assert!(matches!(refused(rules("")), FilterError::Length(_)));
    let nine: Vec<String> = (0..9).map(|i| format!("p{i}")).collect();
    let many = Filter {
        protocols: Some(nine),
        ..Filter::default()
    };
    assert!(matches!(refused(many), FilterError::TooMany(_)));
}

#[test]
fn a_filter_carries_at_most_24_values_in_all() {
    let mut f = Filter {
        apps: strs(&["a", "b", "c", "d"]),
        hosts: strs(&["e", "f", "g", "h"]),
        ports: Some((1..=8).collect()),
        protocols: Some((0..8).map(|i| format!("p{i}")).collect()),
        ..Filter::default()
    };
    assert!(Scope::new(f.clone(), None, NOW).is_ok(), "exactly 24");
    f.rules = strs(&["one"]);
    assert_eq!(refused(f), FilterError::TooManyTotal);
}

#[test]
fn an_error_never_carries_a_value() {
    let secret = "zq9-secret-path";
    let f = Filter {
        actions: strs(&[secret]),
        ..Filter::default()
    };
    let e = refused(f);
    assert!(!format!("{e:?} {e}").contains(secret));
}

#[test]
fn the_json_shape_is_camel_case_and_refuses_unknown_fields() {
    let f: Filter = serde_json::from_str(
        r#"{"apps":["firefox"],"hosts":["example.org"],"ports":[443],"actions":["deny"],
            "answeredBy":["rule"],"protocols":["tcp"],"rules":["r"]}"#,
    )
    .unwrap();
    assert_eq!(f.answered_by, strs(&["rule"]));
    assert_eq!(f.ports, Some(vec![443]));
    assert_eq!(
        serde_json::from_str::<Filter>("{}").unwrap(),
        Filter::default()
    );
    for bad in [
        r#"{"country":["de"]}"#,
        r#"{"answered_by":["rule"]}"#,
        r#"{"possibleDuplicate":[true]}"#,
        r#"{"apps":"firefox"}"#,
        r#"{"ports":["80"]}"#,
    ] {
        assert!(serde_json::from_str::<Filter>(bad).is_err(), "{bad}");
    }
    let r: Range = serde_json::from_str(r#"{"fromMs":1,"toMs":2}"#).unwrap();
    assert_eq!((r.from_ms, r.to_ms), (1, 2));
    for bad in [
        r#"{"fromMs":1}"#,
        r#"{"fromMs":1,"toMs":2,"x":3}"#,
        r#"{"from_ms":1,"to_ms":2}"#,
    ] {
        assert!(serde_json::from_str::<Range>(bad).is_err(), "{bad}");
    }
}

// --- range ----------------------------------------------------------------

pub(super) fn range(from_ms: i64, to_ms: i64) -> Option<Range> {
    Some(Range { from_ms, to_ms })
}

#[test]
fn a_range_is_ordered_non_negative_and_at_most_a_day_ahead() {
    let ok = |r| Scope::new(Filter::default(), r, NOW);
    assert!(ok(range(0, 1)).is_ok());
    assert!(ok(range(NOW - 1000, NOW + DAY)).is_ok(), "to = now + 1 day");
    assert_eq!(
        ok(range(5, 5)).err(),
        Some(FilterError::RangeOrder),
        "from < to"
    );
    assert_eq!(ok(range(6, 5)).err(), Some(FilterError::RangeOrder));
    assert_eq!(ok(range(-1, 5)).err(), Some(FilterError::RangeBounds));
    assert_eq!(
        ok(range(0, NOW + DAY + 1)).err(),
        Some(FilterError::RangeBounds)
    );
    assert_eq!(
        ok(range(NOW + DAY + 1, NOW + DAY + 2)).err(),
        Some(FilterError::RangeBounds)
    );
    // The clock at the very end of time must not overflow.
    assert!(Scope::new(Filter::default(), range(0, i64::MAX), i64::MAX).is_ok());
}

#[test]
fn a_cursor_lies_inside_a_range_from_inclusive_to_exclusive() {
    let s = Scope::new(Filter::default(), range(100, 200), NOW).unwrap();
    assert!(!s.contains(99));
    assert!(s.contains(100), "from is inclusive");
    assert!(s.contains(199));
    assert!(!s.contains(200), "to is exclusive");
    let open = scope(Filter::default());
    assert!(
        open.contains(i64::MIN) && open.contains(i64::MAX),
        "no range"
    );
}

// --- digest ---------------------------------------------------------------

pub(super) fn sample() -> Filter {
    Filter {
        apps: strs(&["firefox", "/usr/bin/curl"]),
        hosts: strs(&["example.org"]),
        ports: Some(vec![443, 8443]),
        actions: strs(&["deny", "default-deny", "blocklist"]),
        answered_by: strs(&["rule", "default"]),
        protocols: strs(&["tcp"]),
        rules: strs(&["deny-telemetry"]),
    }
}

#[test]
fn the_digest_is_sixteen_lowercase_hex_digits_and_pinned() {
    let s = Scope::new(sample(), range(1_765_990_000_000, 1_765_993_600_000), NOW).unwrap();
    let d = s.digest();
    assert_eq!(d.len(), 16);
    assert!(d
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    // Computed independently (python hashlib over the documented encoding).
    assert_eq!(d, "21db00a20cc56394");
    let bare = scope(Filter {
        apps: strs(&["firefox"]),
        ..Filter::default()
    });
    assert_eq!(bare.digest(), "978e46a62df9411e");
}

#[test]
fn the_digest_ignores_the_order_of_values_within_a_field() {
    let mut shuffled = sample();
    shuffled.apps = strs(&["/usr/bin/curl", "firefox"]);
    shuffled.ports = Some(vec![8443, 443]);
    shuffled.actions = strs(&["blocklist", "deny", "default-deny"]);
    shuffled.answered_by = strs(&["default", "rule"]);
    let a = scope(sample());
    let b = scope(shuffled);
    assert_eq!(a.digest(), b.digest());
    assert_eq!(a, b, "the normalised scope is the same value");
}

#[test]
fn the_digest_differs_for_a_different_filter_or_range() {
    let base = Scope::new(sample(), range(10, 20), NOW).unwrap();
    let mut seen = vec![base.digest()];
    let mut other = |f: Filter, r: Option<Range>| {
        let d = Scope::new(f, r, NOW).unwrap().digest();
        assert!(!seen.contains(&d), "collision on {d}");
        seen.push(d);
    };
    other(sample(), range(10, 21));
    other(sample(), range(11, 20));
    other(sample(), None);
    let mut f = sample();
    f.ports = Some(vec![443]);
    other(f, range(10, 20));
    let mut f = sample();
    f.apps = strs(&["firefox"]);
    other(f, range(10, 20));
    // The same value under another field is another filter.
    let one = |apps: bool| Filter {
        apps: strs(&["x"]).filter(|_| apps),
        hosts: strs(&["x"]).filter(|_| !apps),
        ..Filter::default()
    };
    other(one(true), None);
    other(one(false), None);
    // Values are length-prefixed: ["ab","c"] is not ["a","bc"].
    let pair = |a: &str, b: &str| Filter {
        apps: strs(&[a, b]),
        ..Filter::default()
    };
    other(pair("ab", "c"), None);
    other(pair("a", "bc"), None);
}
