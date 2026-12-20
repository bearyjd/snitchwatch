//! The history filter: bounds, digest, SQL text and what the SQL matches.

use rusqlite::StatementStatus;

use super::caps::{DstHost, ProcessPath, Protocol, RuleName};
use super::reader_filter::{Filter, FilterError, Param, Range, Scope, Statement};
use super::reader_fixture::Fx;
use super::reader_sql::{
    events_sql, events_sql_ranged, fetch_statement, window_statement, Seek, DUPLICATE_PROBE_CAP,
};
use super::record::{insert_event, Action, AnsweredBy, EventRecord};

const NOW: i64 = 1_766_000_000_000;
const DAY: i64 = 86_400_000;

fn strs(v: &[&str]) -> Option<Vec<String>> {
    Some(v.iter().map(|s| (*s).to_owned()).collect())
}

fn scope(filter: Filter) -> Scope {
    Scope::new(filter, None, NOW).unwrap()
}

fn refused(filter: Filter) -> FilterError {
    Scope::new(filter, None, NOW).err().expect("refused")
}

fn chars(c: char, n: usize) -> String {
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
    assert_eq!(serde_json::from_str::<Filter>("{}").unwrap(), Filter::default());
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

fn range(from_ms: i64, to_ms: i64) -> Option<Range> {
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
    assert!(open.contains(i64::MIN) && open.contains(i64::MAX), "no range");
}

// --- digest ---------------------------------------------------------------

fn sample() -> Filter {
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
    let s = Scope::new(sample(), range(1_766_080_800_000, 1_766_088_000_000), NOW).unwrap();
    let d = s.digest();
    assert_eq!(d.len(), 16);
    assert!(d.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    // Computed independently (python hashlib over the documented encoding).
    assert_eq!(d, "PINNED_DIGEST_A");
    let bare = scope(Filter {
        apps: strs(&["firefox"]),
        ..Filter::default()
    });
    assert_eq!(bare.digest(), "PINNED_DIGEST_B");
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

// --- SQL text -------------------------------------------------------------

fn text(p: &Param) -> &str {
    match p {
        Param::Text(t) => t,
        Param::Int(_) => panic!("not text"),
    }
}

/// Every `?n` from 1 to the parameter count is in the text, and none above.
fn assert_params_match(st: &Statement) {
    let n = st.params.len();
    for i in 1..=n {
        assert!(st.sql.contains(&format!("?{i}")), "?{i} missing: {}", st.sql);
    }
    let digits = |i: usize| st.sql.matches(&format!("?{i}")).count();
    assert_eq!(digits(n + 1), 0, "?{} but {n} params: {}", n + 1, st.sql);
}

#[test]
fn canary_values_never_appear_in_sql_text() {
    let canaries = [
        "zq9'zq9",
        "zq9\"zq9",
        "zq9%zq9",
        "zq9_zq9",
        "zq9\\zq9",
        "zq9;zq9",
        "zq9\0zq9",
        "zq9'; DROP TABLE events; --",
    ];
    let long_app = format!("zq9{}", chars('x', 125));
    let long_rule = format!("zq9{}", chars('y', 253));
    let mut all: Vec<String> = canaries.iter().map(|c| (*c).to_owned()).collect();
    all.push(long_app);
    all.push(long_rule);
    for c in &all {
        let filter = Filter {
            apps: Some(vec![c.chars().take(128).collect()]),
            hosts: Some(vec![c.chars().take(128).collect()]),
            rules: Some(vec![c.clone()]),
            protocols: Some(vec![c.chars().take(16).collect()]),
            ..Filter::default()
        };
        let s = Scope::new(filter, range(5, NOW), NOW).unwrap();
        for seek in [Seek::Head, Seek::Ties, Seek::Older] {
            let st = window_statement(seek, (10, 10), 200, &s);
            assert!(!st.sql.contains("zq9"), "{seek:?}: {}", st.sql);
            assert!(!st.sql.contains('\0'));
            assert!(!st.sql.contains("DROP"));
            assert_params_match(&st);
        }
    }
}

#[test]
fn substring_values_are_escaped_and_wrapped_in_rust_and_bound() {
    let s = scope(Filter {
        apps: strs(&["a%b_c\\d", "plain"]),
        ..Filter::default()
    });
    let st = window_statement(Seek::Head, (0, 0), 200, &s);
    let patterns: Vec<&str> = st.params[1..].iter().map(text).collect();
    assert_eq!(patterns, vec!["%a\\%b\\_c\\\\d%", "%plain%"]);
    // An exact field binds the value as it is.
    let s = scope(Filter {
        rules: strs(&["50%_\\"]),
        ..Filter::default()
    });
    let st = window_statement(Seek::Head, (0, 0), 200, &s);
    assert_eq!(text(&st.params[1]), "50%_\\");
}

#[test]
fn the_statement_shapes_are_pinned() {
    let st = window_statement(Seek::Head, (0, 0), 200, &scope(sample()));
    assert_eq!(
        st.sql,
        "SELECT ts_ms, id, ((process_path LIKE ?2 ESCAPE '\\' OR process_path LIKE ?3 ESCAPE '\\') \
         AND (dst_host LIKE ?4 ESCAPE '\\' OR dst_ip LIKE ?4 ESCAPE '\\') \
         AND (dst_port = ?5 OR dst_port = ?6) \
         AND (action = ?7 OR action = ?8 OR action = ?9) \
         AND (answered_by = ?10 OR answered_by = ?11) \
         AND (protocol = ?12) AND (rule_name = ?13)) AS m \
         FROM events ORDER BY ts_ms DESC, id DESC LIMIT ?1"
    );
    assert_eq!(st.params.len(), 13);
    assert_params_match(&st);
    // Sorted values: the two apps in byte order.
    assert_eq!(text(&st.params[1]), "%/usr/bin/curl%");
    assert_eq!(text(&st.params[2]), "%firefox%");

    let s = Scope::new(
        Filter {
            ports: Some(vec![443]),
            ..Filter::default()
        },
        range(100, 200),
        NOW,
    )
    .unwrap();
    let head = window_statement(Seek::Head, (0, 0), 50, &s).sql;
    assert_eq!(
        head,
        "SELECT ts_ms, id, ((dst_port = ?4)) AS m FROM events \
         WHERE ts_ms < ?2 AND ts_ms >= ?3 ORDER BY ts_ms DESC, id DESC LIMIT ?1"
    );
    let ties = window_statement(Seek::Ties, (150, 7), 50, &s);
    assert_eq!(
        ties.sql,
        "SELECT ts_ms, id, ((dst_port = ?4)) AS m FROM events \
         WHERE ts_ms = ?1 AND id < ?2 ORDER BY ts_ms DESC, id DESC LIMIT ?3"
    );
    assert_eq!(
        ties.params,
        vec![Param::Int(150), Param::Int(7), Param::Int(50), Param::Int(443)]
    );
    let older = window_statement(Seek::Older, (150, 7), 50, &s);
    assert_eq!(
        older.sql,
        "SELECT ts_ms, id, ((dst_port = ?4)) AS m FROM events \
         WHERE ts_ms < ?1 AND ts_ms >= ?3 ORDER BY ts_ms DESC, id DESC LIMIT ?2"
    );
    assert_eq!(
        older.params,
        vec![Param::Int(150), Param::Int(50), Param::Int(100), Param::Int(443)]
    );
    assert_eq!(
        head_params(&s),
        vec![Param::Int(50), Param::Int(200), Param::Int(100), Param::Int(443)]
    );
}

fn head_params(s: &Scope) -> Vec<Param> {
    window_statement(Seek::Head, (0, 0), 50, s).params
}

#[test]
fn a_full_filter_binds_at_most_28_parameters() {
    let f = Filter {
        apps: strs(&["a", "b", "c", "d"]),
        hosts: strs(&["e", "f", "g", "h"]),
        ports: Some((1..=8).collect()),
        protocols: Some((0..8).map(|i| format!("p{i}")).collect()),
        ..Filter::default()
    };
    let s = Scope::new(f, range(1, 2), NOW).unwrap();
    let st = window_statement(Seek::Head, (0, 0), 200, &s);
    // 3 seek parameters + 24 values.
    assert_eq!(st.params.len(), 27);
    assert!(st.params.len() <= 24 + 4);
    assert_params_match(&st);
}

const COLUMNS_AND_FLAG: &str = "SELECT id, ts_ms, decided_ts_ms, substr(process_path, 1, 4097), \
substr(dst_host, 1, 4097), substr(dst_ip, 1, 4097), dst_port, substr(protocol, 1, 4097), \
substr(action, 1, 4097), substr(answered_by, 1, 4097), substr(rule_name, 1, 4097), \
lower(hex(substr(rule_hash, 1, 4097))), substr(rule_class, 1, 4097), repeat_count, src_port, \
substr(src_ip, 1, 4097), substr(prompt_outcome, 1, 4097), CASE WHEN CASE WHEN h.prompt_outcome IS \
NOT NULL THEN (SELECT count(*) FROM (SELECT 1 FROM events x WHERE x.ts_ms BETWEEN h.decided_ts_ms - \
2000 AND h.decided_ts_ms + 2000 LIMIT 257)) WHEN h.decided_ts_ms IS NULL THEN (SELECT count(*) FROM \
(SELECT 1 FROM events x WHERE x.prompt_outcome IS NOT NULL AND x.decided_ts_ms BETWEEN h.ts_ms - \
2000 AND h.ts_ms + 2000 LIMIT 257)) ELSE 0 END > 256 THEN 1 ELSE h.possible_duplicate END FROM \
history_events h ";

#[test]
fn unfiltered_range_less_sql_is_byte_identical_to_main() {
    // Pinned from main 441db3df before this change.
    let pinned = [
        (Seek::Head, " ORDER BY ts_ms DESC, id DESC LIMIT ?1"),
        (
            Seek::Ties,
            "WHERE ts_ms = ?1 AND id < ?2 ORDER BY ts_ms DESC, id DESC LIMIT ?3",
        ),
        (
            Seek::Older,
            "WHERE ts_ms < ?1 ORDER BY ts_ms DESC, id DESC LIMIT ?2",
        ),
    ];
    for (seek, tail) in pinned {
        let want = format!("{COLUMNS_AND_FLAG}{tail}");
        assert_eq!(events_sql(seek, DUPLICATE_PROBE_CAP), want, "{seek:?}");
        assert_eq!(
            events_sql_ranged(seek, DUPLICATE_PROBE_CAP, false),
            want,
            "{seek:?}"
        );
    }
}

#[test]
fn the_ranged_statements_only_narrow_the_time_index_ranges() {
    let cap = DUPLICATE_PROBE_CAP;
    let tail = |seek| {
        let sql = events_sql_ranged(seek, cap, true);
        sql[COLUMNS_AND_FLAG.len()..].to_owned()
    };
    assert_eq!(
        tail(Seek::Head),
        "WHERE ts_ms < ?2 AND ts_ms >= ?3 ORDER BY ts_ms DESC, id DESC LIMIT ?1"
    );
    assert_eq!(
        tail(Seek::Ties),
        "WHERE ts_ms = ?1 AND id < ?2 ORDER BY ts_ms DESC, id DESC LIMIT ?3"
    );
    assert_eq!(
        tail(Seek::Older),
        "WHERE ts_ms < ?1 AND ts_ms >= ?3 ORDER BY ts_ms DESC, id DESC LIMIT ?2"
    );
}

// --- the fetch statement --------------------------------------------------

#[test]
fn the_fetch_statement_reads_the_view_for_the_given_ids_in_order() {
    let st = fetch_statement(DUPLICATE_PROBE_CAP, &[5, 3, 9]);
    assert_eq!(
        st.sql,
        format!(
            "{COLUMNS_AND_FLAG}WHERE id IN (?1, ?2, ?3) ORDER BY ts_ms DESC, id DESC"
        )
    );
    assert_eq!(st.params, vec![Param::Int(5), Param::Int(3), Param::Int(9)]);
}

// --- against a real SQLite ------------------------------------------------

#[derive(Default)]
struct Row<'a> {
    path: Option<&'a str>,
    host: Option<&'a str>,
    ip: Option<&'a str>,
    port: Option<u16>,
    proto: Option<&'a str>,
    rule: Option<&'a str>,
}

fn put(fx: &Fx, ts: i64, action: Action, by: AnsweredBy, r: Row<'_>) -> i64 {
    let mut e = EventRecord::new(ts, action, by);
    e.process_path = r.path.map(ProcessPath::new);
    e.dst_host = r.host.map(DstHost::new);
    e.dst_ip = r.ip.map(|s| s.parse().unwrap());
    e.dst_port = r.port;
    e.protocol = r.proto.map(Protocol::new);
    e.rule_name = r.rule.map(RuleName::new);
    insert_event(fx.conn(), &e).unwrap()
}

fn host_row(fx: &Fx, ts: i64, host: &str) -> i64 {
    put(
        fx,
        ts,
        Action::Allow,
        AnsweredBy::Rule,
        Row {
            host: Some(host),
            ..Row::default()
        },
    )
}

/// The ids the window statement marks as matching, newest first, over the
/// whole table.
fn matching(fx: &Fx, s: &Scope) -> Vec<i64> {
    let st = window_statement(Seek::Head, (0, 0), 10_000, s);
    let mut stmt = fx.conn().prepare(&st.sql).unwrap();
    let rows = stmt
        .query_map(rusqlite::params_from_iter(&st.params), |r| {
            Ok((r.get::<_, i64>(1)?, r.get::<_, Option<i64>>(2)?))
        })
        .unwrap();
    rows.map(Result::unwrap)
        .filter(|(_, m)| *m == Some(1))
        .map(|(id, _)| id)
        .collect()
}

fn hosts(values: &[&str]) -> Scope {
    scope(Filter {
        hosts: strs(values),
        ..Filter::default()
    })
}

#[test]
fn percent_and_underscore_in_a_value_match_literally() {
    let fx = Fx::new();
    let pct = host_row(&fx, 1, "a%b.com");
    let any = host_row(&fx, 2, "axb.com");
    let under = host_row(&fx, 3, "a_b.com");
    let slash = host_row(&fx, 4, "a\\b.com");
    let off = host_row(&fx, 5, "50%off.net");
    assert_eq!(matching(&fx, &hosts(&["a%b"])), vec![pct]);
    assert_eq!(matching(&fx, &hosts(&["a_b"])), vec![under]);
    assert_eq!(matching(&fx, &hosts(&["a\\b"])), vec![slash]);
    assert_eq!(matching(&fx, &hosts(&["%"])), vec![off, pct]);
    assert_eq!(matching(&fx, &hosts(&["_"])), vec![under]);
    assert_eq!(matching(&fx, &hosts(&["a"])), vec![slash, under, any, pct]);
}

#[test]
fn matching_is_a_substring_not_a_domain() {
    let fx = Fx::new();
    let a = host_row(&fx, 1, "example.org");
    let b = host_row(&fx, 2, "notexample.org");
    let c = host_row(&fx, 3, "example.org.attacker.net");
    host_row(&fx, 4, "other.net");
    assert_eq!(matching(&fx, &hosts(&["example.org"])), vec![c, b, a]);
}

#[test]
fn case_folding_is_ascii_only() {
    let fx = Fx::new();
    let ascii = put(
        &fx,
        1,
        Action::Allow,
        AnsweredBy::Rule,
        Row {
            path: Some("/usr/bin/Firefox"),
            host: Some("école.fr"),
            ..Row::default()
        },
    );
    let apps = |v: &str| {
        scope(Filter {
            apps: strs(&[v]),
            ..Filter::default()
        })
    };
    assert_eq!(matching(&fx, &apps("FIREFOX")), vec![ascii]);
    assert_eq!(matching(&fx, &apps("firefox")), vec![ascii]);
    assert_eq!(matching(&fx, &hosts(&["école"])), vec![ascii]);
    assert!(
        matching(&fx, &hosts(&["ÉCOLE"])).is_empty(),
        "É does not fold to é: ASCII only"
    );
}

#[test]
fn hosts_match_the_host_or_the_ip_and_null_never_matches() {
    let fx = Fx::new();
    let by_ip = put(
        &fx,
        1,
        Action::Allow,
        AnsweredBy::Rule,
        Row {
            ip: Some("10.0.0.7"),
            ..Row::default()
        },
    );
    let by_host = put(
        &fx,
        2,
        Action::Allow,
        AnsweredBy::Rule,
        Row {
            host: Some("10.example.org"),
            ip: Some("93.184.216.34"),
            ..Row::default()
        },
    );
    let neither = put(&fx, 3, Action::Allow, AnsweredBy::Rule, Row::default());
    let one_null_no_match = host_row(&fx, 4, "zzz");
    assert_eq!(matching(&fx, &hosts(&["10."])), vec![by_host, by_ip]);
    assert_eq!(matching(&fx, &hosts(&["93.184"])), vec![by_host]);
    let none = matching(&fx, &hosts(&["10."]));
    assert!(!none.contains(&neither) && !none.contains(&one_null_no_match));
    // A NULL column is "not a match", whatever the field.
    let rules = scope(Filter {
        rules: strs(&["r"]),
        ..Filter::default()
    });
    assert!(matching(&fx, &rules).is_empty());
}

#[test]
fn values_or_within_a_field_and_and_across_fields() {
    let fx = Fx::new();
    let r = |port, proto, rule| Row {
        port: Some(port),
        proto: Some(proto),
        rule: Some(rule),
        ..Row::default()
    };
    let a = put(&fx, 1, Action::Deny, AnsweredBy::Rule, r(443, "tcp", "r1"));
    let b = put(&fx, 2, Action::Deny, AnsweredBy::Default, r(80, "tcp", "r2"));
    put(&fx, 3, Action::Allow, AnsweredBy::Rule, r(443, "tcp", "r1"));
    put(&fx, 4, Action::Deny, AnsweredBy::Rule, r(22, "tcp", "r1"));
    put(&fx, 5, Action::Deny, AnsweredBy::Rule, r(443, "udp", "r1"));
    put(&fx, 6, Action::Deny, AnsweredBy::Gui, r(443, "tcp", "r1"));
    let s = scope(Filter {
        ports: Some(vec![443, 80]),
        actions: strs(&["deny", "blocklist"]),
        answered_by: strs(&["rule", "default"]),
        protocols: strs(&["tcp"]),
        rules: strs(&["r1", "r2"]),
        ..Filter::default()
    });
    assert_eq!(matching(&fx, &s), vec![b, a]);
}

#[test]
fn a_nul_in_a_pattern_is_bound_whole_and_pinned_here() {
    let fx = Fx::new();
    let id = put(
        &fx,
        1,
        Action::Allow,
        AnsweredBy::Rule,
        Row {
            path: Some("/usr/bin/curl"),
            ..Row::default()
        },
    );
    let apps = |v: &str| {
        scope(Filter {
            apps: strs(&[v]),
            ..Filter::default()
        })
    };
    assert_eq!(matching(&fx, &apps("curl")), vec![id]);
    // What SQLite's LIKE does with a NUL byte in the pattern is pinned here
    // so a SQLite upgrade that changes it is seen.
    assert_eq!(matching(&fx, &apps("curl\0nope")), vec![id]);
}

/// Rows at the given instants, one id each, returning (ts, id) newest first.
fn walk(fx: &Fx, s: &Scope, limit: usize) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    let mut after: Option<(i64, i64)> = None;
    loop {
        let steps: &[Seek] = if after.is_some() {
            &[Seek::Ties, Seek::Older]
        } else {
            &[Seek::Head]
        };
        let mut got = 0;
        for seek in steps {
            let st = window_statement(*seek, after.unwrap_or((0, 0)), limit, s);
            let mut stmt = fx.conn().prepare(&st.sql).unwrap();
            let rows: Vec<(i64, i64)> = stmt
                .query_map(rusqlite::params_from_iter(&st.params), |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .unwrap()
                .map(Result::unwrap)
                .collect();
            got += rows.len();
            if let Some(last) = rows.last() {
                after = Some(*last);
            }
            out.extend(rows);
            if got >= limit {
                break;
            }
        }
        if got == 0 {
            return out;
        }
    }
}

#[test]
fn a_range_is_from_inclusive_and_to_exclusive_at_every_seek() {
    let fx = Fx::new();
    for ts in [99, 100, 100, 100, 101, 150, 150, 199, 200, 200, 201] {
        host_row(&fx, ts, "h");
    }
    let s = Scope::new(Filter::default(), range(100, 200), NOW).unwrap();
    for limit in [1, 2, 3, 100] {
        let got = walk(&fx, &s, limit);
        let ts: Vec<i64> = got.iter().map(|g| g.0).collect();
        assert_eq!(ts, vec![199, 150, 150, 101, 100, 100, 100], "limit {limit}");
        assert!(got.windows(2).all(|w| w[0] > w[1]), "(ts, id) strictly descends");
    }
}

fn plan(fx: &Fx, st: &Statement) -> String {
    let mut stmt = fx
        .conn()
        .prepare(&format!("EXPLAIN QUERY PLAN {}", st.sql))
        .unwrap();
    let rows: Vec<String> = stmt
        .query_map(rusqlite::params_from_iter(&st.params), |r| r.get(3))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    rows.join(" | ")
}

#[test]
fn window_statements_are_pure_time_index_ranges_with_no_sort() {
    let fx = Fx::new();
    for r in [None, range(10, 20)] {
        let s = Scope::new(sample(), r, NOW).unwrap();
        for seek in [Seek::Head, Seek::Ties, Seek::Older] {
            let st = window_statement(seek, (15, 15), 512, &s);
            let p = plan(&fx, &st);
            assert!(p.contains("events_ts"), "{seek:?}: {p}");
            assert!(!p.contains("TEMP B-TREE"), "{seek:?} sorts: {p}");
            assert!(p.contains("events"), "{p}");
            assert!(!p.contains("history_events"), "reads the base table: {p}");
        }
    }
}

fn window_steps(fx: &Fx, s: &Scope, seek: Seek, after: (i64, i64)) -> i32 {
    let st = window_statement(seek, after, 100, s);
    let mut stmt = fx.conn().prepare(&st.sql).unwrap();
    let mut rows = stmt.query(rusqlite::params_from_iter(&st.params)).unwrap();
    let mut n = 0;
    while rows.next().unwrap().is_some() {
        n += 1;
    }
    drop(rows);
    assert_eq!(n, 100);
    stmt.get_status(StatementStatus::VmStep)
}

#[test]
fn tied_rows_cost_the_same_at_every_depth_with_a_filter_and_a_range() {
    let fx = Fx::new();
    fx.conn()
        .execute_batch(
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 20000) \
             INSERT INTO events (ts_ms, action, answered_by) SELECT 50, 'allow', 'rule' FROM c;",
        )
        .unwrap();
    let f = Filter {
        actions: strs(&["deny"]),
        ..Filter::default()
    };
    for r in [None, range(10, 100)] {
        let s = Scope::new(f.clone(), r, NOW).unwrap();
        let head = window_steps(&fx, &s, Seek::Head, (0, 0));
        let deep = window_steps(&fx, &s, Seek::Ties, (50, 18_000));
        let deepest = window_steps(&fx, &s, Seek::Ties, (50, 300));
        // A seek that walked past the ties would cost thousands of steps more.
        assert!(deep <= head * 2, "range {r:?}: head {head}, deep {deep}");
        assert!(deepest <= head * 2, "range {r:?}: head {head}, deepest {deepest}");
    }
}

#[test]
fn fetch_returns_the_rows_that_are_still_there_in_page_order() {
    let fx = Fx::new();
    let ids: Vec<i64> = (1..=5).map(|ts| host_row(&fx, ts, "h")).collect();
    let ask = [ids[1], 999_999, ids[4], ids[0]];
    let st = fetch_statement(DUPLICATE_PROBE_CAP, &ask);
    assert_params_match(&st);
    let mut stmt = fx.conn().prepare(&st.sql).unwrap();
    let got: Vec<i64> = stmt
        .query_map(rusqlite::params_from_iter(&st.params), |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(got, vec![ids[4], ids[1], ids[0]], "an evicted id is skipped");
}
