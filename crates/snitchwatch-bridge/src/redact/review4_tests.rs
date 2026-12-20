//! Review round 4 of PR #493: every row here failed before its fix.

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
fn a_quoted_value_in_an_unspaced_list_is_hidden_whole() {
    must_hide(&[
        (r#"["--password","blue moon"]"#, "moon"),
        ("['--password','blue moon']", "moon"),
        (r#"{"args":["--api-key","k1 k2"]}"#, "k2"),
        (r#"argv=["--token","a,b"]"#, "b\""),
        (r#"["--password","a\"b,c d"]"#, "c d"),
        (r#"["--password","blue,green"]"#, "green"),
    ]);
    // The closing wrappers of the list stay.
    assert_eq!(
        redact_text(r#"["--password","blue moon"]"#, HOME),
        r#"["--password",[redacted]]"#
    );
}

#[test]
fn an_auth_scheme_word_after_an_assignment_hides_the_credential_too() {
    must_hide(&[
        ("Authorization=Bearer abc123", "abc123"),
        ("authorization = Basic dXNlcjpw", "dXNlcjpw"),
        ("Proxy-Authorization = Bearer tok4en", "tok4en"),
        ("auth=Bearer tok4en", "tok4en"),
        ("AUTH_HEADER=Bearer tok4en", "tok4en"),
        ("--header Authorization=Bearer tok4en", "tok4en"),
        ("--auth Bearer tok4en", "tok4en"),
        ("Authorization => Bearer tok4en", "tok4en"),
        ("--auth=Basic dXNlcjpw", "dXNlcjpw"),
        ("authorization=bearer tok4en", "tok4en"),
        (
            "authorization=AWS4-HMAC-SHA256 Credential_x",
            "Credential_x",
        ),
    ]);
    // Only the scheme and the word after it go; the rest of the line stays.
    assert_eq!(
        redact_text("Authorization=Bearer abc123 --verbose", HOME),
        "Authorization=[redacted] --verbose"
    );
    // A scheme word alone at the end of the line has nothing to extend over.
    assert_eq!(
        redact_text("Authorization=Bearer\nnext line", HOME),
        "Authorization=[redacted] next line"
    );
}

#[test]
fn a_spaced_assignment_value_may_hold_an_escaped_space() {
    must_hide(&[
        (r"password = blue\ green", "green"),
        (r"password= blue\ green\ violet", "violet"),
        (r"secret => blue\ green", "green"),
    ]);
}

#[test]
fn bracket_names_are_charged_for_the_bytes_looked_at() {
    for unit in ["a[", "-a[", "a[]", "x=a[", "a[b"] {
        for prefix in ["", "\""] {
            let input = format!("{prefix}{}", unit.repeat(16 * 1024 / unit.len()));
            let r = try_redact_text(&input, HOME)
                .unwrap_or_else(|e| panic!("{e} for {prefix:?}{unit:?}"));
            let ratio = r.steps as f64 / input.len() as f64;
            assert!(ratio < 32.0, "{ratio:.1} steps/byte for {prefix:?}{unit:?}");
        }
    }
    // Short adversarial text must not fail closed.
    let short = format!("\"{}", "a[".repeat(500));
    assert!(try_redact_text(&short, HOME).is_ok());
    let json = format!("{{\"message\":\"{}\"}}", "a[".repeat(500));
    assert!(try_redact_text(&json, HOME).is_ok());
}

#[test]
fn a_quoted_home_path_with_a_space_is_one_component() {
    assert_eq!(
        redact_text(r#""/home/Alex Smith/docs""#, None),
        r#""/home/[user]/docs""#
    );
    assert_eq!(
        redact_text("'/home/Ada Lovelace/x'", None),
        "'/home/[user]/x'"
    );
    // Not the owner: the owner home `/home/Ada` is a different directory.
    assert_eq!(
        redact_text("'/home/Ada Lovelace/x'", Some("/home/Ada")),
        "'/home/[user]/x'"
    );
    // The owner's own quoted home still becomes `~`.
    assert_eq!(
        redact_text("'/home/Ada Lovelace/x'", Some("/home/Ada Lovelace")),
        "'~/x'"
    );
    // A closing quote right before a path does not open one.
    assert_eq!(
        redact_text(r#""a"/home/bob and more"#, None),
        r#""a"/home/[user] and more"#
    );
}
