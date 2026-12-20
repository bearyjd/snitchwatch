//! Review round 5 of PR #493: every row here failed before its fix.

use super::{redact_text, try_redact_text};

const HOME: Option<&str> = Some("/home/me");

/// Each row is (input, canary): the canary must not survive.
fn must_hide(rows: &[(&str, &str)]) {
    let bad: Vec<String> = rows
        .iter()
        .filter_map(|(input, canary)| {
            let got = redact_text(input, HOME);
            got.contains(canary)
                .then(|| format!("{input:?}\n   leaked {canary:?}\n   got    {got:?}"))
        })
        .collect();
    assert!(
        bad.is_empty(),
        "{} row(s) leaked:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn every_credentialed_url_in_one_word_is_hidden() {
    must_hide(&[
        ("upstreams=https://u:apple@a,https://v:plum@b", "plum"),
        (
            "--etcd-servers=https://root:p1@e1:2379,https://root:SECRET3@e2:2379",
            "SECRET3",
        ),
        ("redis://:p1@a,redis://:SECRET6@b", "SECRET6"),
        ("a=https://u:p1@h;b=https://v:SECRET2@h", "SECRET2"),
        ("https://u:p@a|https://v:SECRET4@b", "SECRET4"),
        ("x=https://a@b&y=https://v:SECRET5@c", "SECRET5"),
        ("https://h1,https://v:SECRET7@b", "SECRET7"),
        ("//u:p1@a,//v:SECRET8@b", "SECRET8"),
        ("https://a/x,https://v:SECRET9@b", "SECRET9"),
        (
            "a=https://x:p@h,b=https://y:q@h,c=https://z:SECRETA@h",
            "SECRETA",
        ),
    ]);
    // The hosts and the first (already hidden) userinfo do not change shape.
    assert_eq!(
        redact_text("https://h1,https://v:pw@b", HOME),
        "https://h1,https://[redacted]@b"
    );
}

#[test]
fn nested_and_indexed_form_keys_are_checked_for_sensitivity() {
    must_hide(&[
        ("user[password]=SECRET10", "SECRET10"),
        ("creds[token]=SECRET12", "SECRET12"),
        ("profile[password]=violet&name=alice", "violet"),
        ("password[0][value]=violet", "violet"),
        ("data[attributes][password]=SECRET11", "SECRET11"),
        (
            "curl -d \"user[email]=a@b.c&user[password]=SECRET9\" https://x",
            "SECRET9",
        ),
        ("a[b][c][token]=SECRET13", "SECRET13"),
        ("user%5Bpassword%5D=SECRET14", "SECRET14"),
        ("user[pass%77ord]=SECRET15", "SECRET15"),
    ]);
    // Non-sensitive nested keys, and the other fields of the form, stay.
    assert_eq!(
        redact_text("user[email]=a@b.c&user[password]=pw1", HOME),
        "user[email]=a@b.c&user[password]=[redacted]"
    );
    assert_eq!(
        redact_text("user[name]=alice&user[city]=paris", HOME),
        "user[name]=alice&user[city]=paris"
    );
}

#[test]
fn repeated_bracket_groups_stay_linear() {
    for unit in ["a[b]", "a[b][c]", "a[b][c][d][e]", "a[[b]]", "a[b]["] {
        let input = unit.repeat(16 * 1024 / unit.len());
        let r = try_redact_text(&input, HOME).unwrap_or_else(|e| panic!("{e} for {unit:?}"));
        let ratio = r.steps as f64 / input.len() as f64;
        assert!(ratio < 32.0, "{ratio:.1} steps/byte for {unit:?}");
    }
    let long = format!("a{}=x", "[b]".repeat(2000));
    let r = try_redact_text(&long, HOME).expect("long group chain");
    // A chain longer than the index budget is looked at only up to the budget.
    assert!(r.steps < 40 * long.len());
}

#[test]
fn a_spaced_indexed_assignment_hides_its_value() {
    must_hide(&[
        ("token[0] = sampleValue", "sampleValue"),
        ("token[0]= sampleValue", "sampleValue"),
        ("password[] = sampleValue", "sampleValue"),
        ("user[password] = sampleValue", "sampleValue"),
        ("a[token][0] => sampleValue", "sampleValue"),
    ]);
    assert_eq!(
        redact_text("user[email] = a@b.c", HOME),
        "user[email] = a@b.c"
    );
}

#[test]
fn an_auth_scheme_is_found_through_wrappers_quotes_and_escapes() {
    must_hide(&[
        ("Authorization=[Bearer SECRETD]", "SECRETD"),
        ("--auth [Bearer SECRETA]", "SECRETA"),
        ("auth=(Basic SECRETB)", "SECRETB"),
        ("Authorization={Bearer SECRETC}", "SECRETC"),
        ("Authorization=\"Bearer\" abc123", "abc123"),
        ("--auth \"Bearer\" demo42", "demo42"),
        ("--auth 'Bearer' demo42", "demo42"),
        ("Authorization=Bearer blue\\ moon", "moon"),
        ("--auth Bearer 'blue'violet", "violet"),
        ("--auth Bearer blue\\ moon", "moon"),
        ("Authorization=Bearer 'blue moon'", "moon"),
        ("{Authorization=[Bearer SECRETE]}", "SECRETE"),
    ]);
    // The closing wrappers of the list stay visible.
    assert_eq!(
        redact_text("Authorization=[Bearer abc123]", HOME),
        "Authorization=[redacted]]"
    );
    // A scheme-like word alone, and a credential on the next line, are not extended.
    assert_eq!(
        redact_text("--auth \"Bearer\"\nnext line", HOME),
        "--auth [redacted] next line"
    );
}

#[test]
fn a_spaced_assignment_value_runs_through_glued_quoted_runs() {
    must_hide(&[
        ("password = 'blue'violet", "violet"),
        ("password = \"blue\"violet next=x", "violet"),
        ("password= 'blue'\"green\"violet", "violet"),
    ]);
    // The next field stays.
    assert_eq!(
        redact_text("password = \"blue\"violet next=x", HOME),
        "password = [redacted] next=x"
    );
}

#[test]
fn scheme_relative_urls_after_an_opening_delimiter_are_userinfo() {
    must_hide(&[
        ("(//me:blue@h)", "blue"),
        ("[//me:blue@h]", "blue"),
        ("{//me:blue@h}", "blue"),
        ("<//me:blue@h>", "blue"),
    ]);
    // A name before the colon that sits right after `//` is userinfo, not a
    // header: the host and the rest of the line stay.
    assert_eq!(
        redact_text("//token:blue@example.com/docs status=ok", HOME),
        "//[redacted]@example.com/docs status=ok"
    );
    // A comment is still a comment.
    assert_eq!(
        redact_text("// token: alpha beta", HOME),
        "// token: [redacted]"
    );
}

#[test]
fn another_accounts_home_is_hidden_through_spaces_and_punctuation() {
    assert_eq!(
        redact_text(r"/home/Alex\ Smith/docs", None),
        "/home/[user]/docs"
    );
    assert_eq!(
        redact_text(r#""/home/Alex,Smith/docs""#, None),
        r#""/home/[user]/docs""#
    );
    assert_eq!(
        redact_text(r#"arg="--path=/home/Ada Lovelace/x""#, Some("/home/Ada")),
        r#"arg="--path=/home/[user]/x""#
    );
    assert_eq!(redact_text(r"/home/bob\ smith/x", None), "/home/[user]/x");
    // An apostrophe in prose does not open a quote.
    assert_eq!(
        redact_text("don't read /home/bob and more", None),
        "don't read /home/[user] and more"
    );
    // A closed quote ends the quoted context.
    assert_eq!(
        redact_text(r#""a" /home/bob and more"#, None),
        r#""a" /home/[user] and more"#
    );
}

#[test]
fn local_file_urls_match_case_insensitively() {
    assert_eq!(
        redact_text("FILE://LOCALHOST/home/alex/docs", None),
        "FILE://LOCALHOST/home/[user]/docs"
    );
    assert_eq!(
        redact_text("file://LocalHost/home/me/docs", HOME),
        "file://LocalHost~/docs"
    );
}

#[test]
fn compound_key_names_of_weak_words_are_sensitive() {
    must_hide(&[
        ("--authkey=SECRETE", "SECRETE"),
        ("TS_AUTHKEY=SECRETL", "SECRETL"),
        ("--privatekey=SECRETM", "SECRETM"),
        ("--privkey SECRETN", "SECRETN"),
        ("--accesskey=SECRETO", "SECRETO"),
        ("ACCESSKEY=SECRETP", "SECRETP"),
        ("--masterkey=SECRETQ", "SECRETQ"),
        ("sessionkey=SECRETR", "SECRETR"),
        ("signingkey=SECRETS", "SECRETS"),
    ]);
    // Names that only look similar stay.
    assert_eq!(redact_text("monkey=banana", HOME), "monkey=banana");
    assert_eq!(redact_text("keyboard=us", HOME), "keyboard=us");
}

#[test]
fn json_escaped_slashes_in_a_url_do_not_hide_userinfo() {
    must_hide(&[
        (r#"{"repo":"https:\/\/u:violet@host\/x"}"#, "violet"),
        (
            r#"{"a":"https:\/\/u:p@h","b":"https:\/\/v:violet@h"}"#,
            "violet",
        ),
    ]);
}

#[test]
fn a_c1_csi_is_removed_as_one_unit() {
    must_hide(&[
        ("\u{9b}31mauthorization: Bearer abc123", "abc123"),
        ("\u{9b}1;31mpassword=abc123\u{9b}0m", "abc123"),
    ]);
    // An incomplete one is one space and removes no text.
    assert_eq!(redact_text("a\u{9b} b", HOME), "a  b");
}

#[test]
fn an_odbc_doubled_brace_is_an_escaped_brace() {
    must_hide(&[
        ("PWD={blue}}violet};Server=db", "violet"),
        ("PWD={a}}b}}Zq};x=1", "Zq"),
    ]);
    // An unclosed braced value runs to the end of the word (fail closed).
    assert_eq!(redact_text("PWD={blue}};Server=db", HOME), "PWD=[redacted]");
}
