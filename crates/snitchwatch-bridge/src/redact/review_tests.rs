//! Review round 1 of PR #493: every row here failed before its fix.

use super::bounds::bound_input;
use super::redact_text;
use proptest::prelude::*;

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
fn quoted_values_honour_backslash_escapes() {
    check(&[
        ("password=\"ab\\\"S3cretLOGFMT\"", "password=[redacted]"),
        (
            "level=info password=\"p w\\\"S3cretLF2 x\" tail",
            "level=info password=[redacted] tail",
        ),
        // libpq escapes a quote inside single quotes too.
        ("password='alpha\\'beta' x", "password=[redacted] x"),
    ]);
}

#[test]
fn json_pairs_without_a_brace_and_with_single_quoted_keys() {
    check(&[
        (
            "x \"password\": \"S3cretNB\" y",
            "x \"password\": [redacted] y",
        ),
        (
            "\"Authorization\": \"Bearer S3cretJH\"",
            "\"Authorization\": [redacted]",
        ),
        ("{'password': 'S3cretPY'}", "{'password': [redacted]}"),
        (
            "{'password': 'a b', 'n': 1}",
            "{'password': [redacted], 'n': 1}",
        ),
        ("{'token': 7, 'a': 1}", "{'token': [redacted], 'a': 1}"),
    ]);
}

#[test]
fn json_array_and_object_values_are_hidden_whole() {
    check(&[
        (
            "{\"Authorization\":[\"Bearer S3cretHDR\"]}",
            "{\"Authorization\":[redacted]}",
        ),
        (
            "{\"tokens\":[\"t1\",\"S3cretARR\"]}",
            "{\"tokens\":[redacted]}",
        ),
        (
            "{\"secrets\":{\"aws\":\"A\",\"gcp\":\"S3cretOBJ\"}}",
            "{\"secrets\":[redacted]}",
        ),
        (
            "{\"tokens\":[\"a]\",\"S3cretBR\"],\"n\":1}",
            "{\"tokens\":[redacted],\"n\":1}",
        ),
        (
            "{\"tokens\":[[\"a\"],[\"S3cretNEST\"]],\"n\":1}",
            "{\"tokens\":[redacted],\"n\":1}",
        ),
        // Never closed: hidden to the end of the line, and no further.
        (
            "{\"tokens\":[\"a\",\"S3cretUB\"\nnext",
            "{\"tokens\":[redacted] next",
        ),
    ]);
}

#[test]
fn json_keys_with_unicode_escapes_are_decoded() {
    check(&[
        (
            "{\"pass\\u0077ord\":\"S3cretESC\"}",
            "{\"pass\\u0077ord\":[redacted]}",
        ),
        (
            "{\"\\u0070assword\":\"S3cretESC3\"}",
            "{\"\\u0070assword\":[redacted]}",
        ),
        ("{\"na\\u006de\":\"bob\"}", "{\"na\\u006de\":\"bob\"}"),
    ]);
}

#[test]
fn a_hazard_never_joins_two_words() {
    check(&[
        ("x\u{2028}key=S3cretLS", "x key=[redacted]"),
        ("x\u{2029}key=S3cretPS", "x key=[redacted]"),
        ("x\u{85}pass=S3cretNEL", "x pass=[redacted]"),
        ("a\0key=S3cretNUL", "a key=[redacted]"),
        ("a\u{1b}key=S3cretESC2", "a key=[redacted]"),
        // A complete ANSI sequence is removed as one unit.
        (
            "\u{1b}[3mpassword\u{1b}[0m\u{1b}[2m=\u{1b}[0mS3cretANSI",
            "password=[redacted]",
        ),
        // Still deleted inside a word.
        ("--pass\u{200b}word S3cret", "--password [redacted]"),
    ]);
}

#[test]
fn other_whitespace_and_spaces_around_a_separator() {
    check(&[
        ("--api-key\u{a0}S3cretNB2", "--api-key [redacted]"),
        ("password\u{3000}=S3cretIDEO", "password =[redacted]"),
        (
            "Authorization : Bearer S3cretSP",
            "Authorization : [redacted]",
        ),
        ("password = S3cretSP2 next", "password = [redacted] next"),
        ("password= S3cretSP3 next", "password= [redacted] next"),
        (
            "host=h password = demo dbname=d",
            "host=h password = [redacted] dbname=d",
        ),
        (
            "host=h password = 'a b' dbname=d",
            "host=h password = [redacted] dbname=d",
        ),
        // A spaced `=` after a name that is not sensitive hides nothing.
        ("name = value other = thing", "name = value other = thing"),
    ]);
}

#[test]
fn urls_and_flags_with_odd_punctuation() {
    check(&[
        ("https://u:pa'ss@h/", "https://[redacted]@h/"),
        ("'https://u:p@h/x'", "'https://[redacted]@h/x'"),
        (
            "https://h/p?token=part?tail",
            "https://h/p?token=[redacted]",
        ),
        ("https://h/p?%74oken=demo", "https://h/p?%74oken=[redacted]"),
        ("user=a&%74oken=demo", "user=a&%74oken=[redacted]"),
        ("https://h/p?%6eame=demo", "https://h/p?%6eame=demo"),
        (
            "app '--password=alpha;beta' end",
            "app '--password=[redacted]' end",
        ),
        ("X-Token+Secondary: demo", "X-Token+Secondary: [redacted]"),
        ("a 'b --password' S3cretQP", "a 'b --password' [redacted]"),
    ]);
}

#[test]
fn session_cookie_names_are_sensitive_anywhere() {
    check(&[
        ("jsessionid=S3cretJS;path=/", "jsessionid=[redacted];path=/"),
        ("x?a=1;jsessionid=S3cretJ2", "x?a=1;jsessionid=[redacted]"),
        (
            "PHPSESSID=abc sessionid=def sid=ghi",
            "PHPSESSID=[redacted] sessionid=[redacted] sid=[redacted]",
        ),
        ("side=a sidebar=b", "side=a sidebar=b"),
    ]);
}

#[test]
fn home_paths_in_other_spellings() {
    check(&[
        ("/home//alice/x", "/home/[user]/x"),
        ("//home/bob/y", "/home/[user]/y"),
        ("/home/./carol/z", "/home/[user]/z"),
        ("/var//home/dave/z", "/home/[user]/z"),
        ("/var/roothome/x", "/home/[user]/x"),
        ("/var/roothome", "/home/[user]"),
        ("/var/roothomes/x", "/var/roothomes/x"),
        (
            "file://localhost/home/alice/x",
            "file://localhost/home/[user]/x",
        ),
        ("/home//me/x", "~/x"),
        ("/home/./me", "~"),
    ]);
}

#[test]
fn owner_home_matches_whole_components() {
    check_with(
        Some("/srv/alice"),
        &[("/srv/alice+backup/x", "/srv/alice+backup/x")],
    );
    check_with(Some("/srv/alice"), &[("/srv/alice/x /srv/alice", "~/x ~")]);
    check_with(
        Some("/srv/alice smith"),
        &[("'/srv/alice smith/x'", "'~/x'")],
    );
    // `/var/home` is the parent of every home, never one.
    check_with(
        Some("/var/home"),
        &[(
            "/var/home/other/x /home/me/y",
            "/home/[user]/x /home/[user]/y",
        )],
    );
    check_with(
        Some("/var/home/"),
        &[("/var/home/other/x", "/home/[user]/x")],
    );
}

#[test]
fn the_bounded_input_never_prints_its_text() {
    let shown = format!("{:?}", bound_input("password=S3cretDBG"));
    assert!(!shown.contains("S3cretDBG"), "{shown}");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Over-redaction guard: words no rule covers survive unchanged.
    #[test]
    fn words_no_rule_covers_survive(
        pre in "[a-z]{1,8}( [a-z]{1,8}){0,5}",
        post in "[a-z]{1,8}( [a-z]{1,8}){0,5}",
    ) {
        let line = format!("{pre} password=CANARYvalue7Q {post}");
        prop_assert_eq!(
            redact_text(&line, HOME),
            format!("{pre} password=[redacted] {post}")
        );
    }
}
