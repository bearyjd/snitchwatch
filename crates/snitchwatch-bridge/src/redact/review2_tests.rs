//! Review round 2 of PR #493: every row here failed before its fix.

use super::headers::LineEnd;
use super::{redact_text, try_redact_text, RedactError};

const HOME: Option<&str> = Some("/home/me");

fn check_with(home: Option<&str>, table: &[(&str, &str)]) {
    let bad: Vec<String> = table
        .iter()
        .filter_map(|(input, want)| {
            let got = redact_text(input, home);
            (got != *want).then(|| format!("{input:?}\n   want {want:?}\n   got  {got:?}"))
        })
        .collect();
    assert!(
        bad.is_empty(),
        "{} row(s) wrong:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

fn check(table: &[(&str, &str)]) {
    check_with(HOME, table);
}

#[test]
fn line_ends_are_found_once_per_line_not_once_per_value() {
    // `"sid":1,` repeated: every value is short, so the old pre-scan to the end
    // of the line ran once per key (n^2/16 byte visits) and was never charged.
    let text = "\"sid\":1,".repeat(2048);
    let mut line = LineEnd::default();
    for v in (7..text.len()).step_by(8) {
        assert_eq!(line.end(text.as_bytes(), v), text.len());
    }
    assert!(line.visited() <= text.len(), "visited {}", line.visited());
    // A newline ends the line, and the next line is scanned afresh.
    let two = "\"a\":1,\n\"b\":2,";
    let mut line = LineEnd::default();
    assert_eq!(line.end(two.as_bytes(), 4), 6);
    assert_eq!(line.end(two.as_bytes(), 9), two.len());
    assert!(line.visited() <= two.len());
}

#[test]
fn sensitive_keys_repeated_on_one_line_are_all_hidden_and_charged() {
    for unit in ["\"sid\":1,", "'key':1,", "\"key\":\"\",", "\"key\":[],"] {
        let count = 16 * 1024 / unit.len();
        let text = unit.repeat(count);
        let r = try_redact_text(&text, HOME).unwrap();
        assert_eq!(r.redactions, count, "{unit}");
        assert!(r.steps <= 64 * text.len(), "{unit}: {} steps", r.steps);
    }
    let arr = format!("[{}]", vec!["{\"token\":0}"; 1024].join(","));
    let r = try_redact_text(&arr, HOME).unwrap();
    assert_eq!(r.redactions, 1024);
}

#[test]
fn an_ansi_lookalike_never_joins_words_or_drops_text() {
    check(&[
        ("--password\u{1b}[ S3cretCSI", "--password  [redacted]"),
        ("note\u{1b}[12", "note 12"),
        // A complete sequence is still removed whole.
        ("a\u{1b}[31mb", "ab"),
        ("a\u{1b}[1;31mb", "ab"),
    ]);
}

#[test]
fn the_fat_arrow_is_a_key_value_separator() {
    check(&[
        ("secret_key => 'S3cretPHP' x", "secret_key => [redacted] x"),
        ("{\"password\"=>\"S3cretRB\"}", "{\"password\"=>[redacted]}"),
        (
            "{:password=>\"S3cretRB2\", :a=>1}",
            "{:password=>[redacted], :a=>1}",
        ),
    ]);
}

#[test]
fn a_password_in_a_url_may_hold_a_slash_a_question_mark_or_a_hash() {
    check(&[
        (
            "mysql://root:p#ss@localhost/db",
            "mysql://[redacted]@localhost/db",
        ),
        ("https://u:p?ss@h/x", "https://[redacted]@h/x"),
        ("https://u:pa/ss@h/x", "https://[redacted]@h/x"),
        // No credentials: an `@` in the path, with or without a port, stays.
        ("https://example.org/a@b", "https://example.org/a@b"),
        (
            "https://example.org:8080/a@b",
            "https://example.org:8080/a@b",
        ),
        ("http://[::1]:8080/a@b", "http://[::1]:8080/a@b"),
    ]);
}

#[test]
fn an_escaped_quote_inside_an_escaped_json_value_does_not_end_it() {
    check(&[(
        "{\\\"token\\\":\\\"alpha\\\\\\\"beta\\\"}",
        "{\\\"token\\\":[redacted]}",
    )]);
}

#[test]
fn a_libpq_value_may_hold_an_escaped_single_quote_and_spaces() {
    check(&[
        ("password='alpha\\'beta gamma'", "password=[redacted]"),
        (
            "dbname=x password='a\\'b c' user=u",
            "dbname=x password=[redacted] user=u",
        ),
    ]);
}

#[test]
fn a_name_may_follow_any_non_name_byte() {
    for prefix in ["$", ":", "/", "|", "<", ")", "\\", "*"] {
        let line = format!("x {prefix}password='S3cretPFX'");
        let out = redact_text(&line, HOME);
        assert!(!out.contains("S3cretPFX"), "{prefix}: {out}");
    }
}

#[test]
fn an_attached_flag_value_runs_to_the_end_of_the_word() {
    check(&[(
        "--password=\"two words\"tail next",
        "--password=[redacted] next",
    )]);
}

#[test]
fn a_json_key_may_hold_spaces() {
    check(&[
        (
            "{\"access token\":\"sample123\"}",
            "{\"access token\":[redacted]}",
        ),
        (
            "{\"my pass phrase\": \"swordfish\"}",
            "{\"my pass phrase\": [redacted]}",
        ),
        ("{\"a b\":\"keep\"}", "{\"a b\":\"keep\"}"),
    ]);
}

#[test]
fn a_bracketed_query_key_is_classified_whole() {
    check(&[
        (
            "https://host.test/?token[]=sample123",
            "https://host.test/?token[]=[redacted]",
        ),
        (
            "https://host.test/?a=1&token[0]=sample123&b=2",
            "https://host.test/?a=1&token[0]=[redacted]&b=2",
        ),
    ]);
}

#[test]
fn the_shape_rule_matches_whole_path_components() {
    check_with(
        None,
        &[
            ("/home/alex+work/docs", "/home/[user]/docs"),
            ("/root+backup/x", "/root+backup/x"),
            ("/root+archive/etc", "/root+archive/etc"),
            ("/var/roothome.old/x", "/var/roothome.old/x"),
            ("/root/x", "/home/[user]/x"),
            ("/var/roothome", "/home/[user]"),
        ],
    );
}

#[test]
fn a_path_after_a_path_list_separator_is_a_path_not_a_url() {
    check(&[
        (
            "PATH=/usr/bin://home/example/bin",
            "PATH=/usr/bin:/home/[user]/bin",
        ),
        // A real URL scheme still suppresses the path start.
        (
            "curl http://host/home/example",
            "curl http://host/home/example",
        ),
    ]);
}

#[test]
fn a_url_userinfo_is_not_taken_for_a_header_name() {
    check(&[(
        "https://token:demo@host.test/path",
        "https://[redacted]@host.test/path",
    )]);
}

#[test]
fn an_odbc_braced_value_runs_to_its_closing_brace() {
    check(&[("PWD={alpha;beta};Server=h", "PWD=[redacted];Server=h")]);
}

#[test]
fn owner_home_matching_is_charged_to_the_budget() {
    let line = "/a ".repeat(5000);
    let home = format!("{}/tail", "/a ".repeat(1000).trim_end());
    let plain = try_redact_text(&line, None).unwrap();
    assert!(plain.steps < 200_000, "{}", plain.steps);
    // About 5M failed component comparisons: far over the budget, so it fails
    // closed instead of spending the time.
    assert_eq!(
        try_redact_text(&line, Some(&home)),
        Err(RedactError::StepBudget)
    );
}
