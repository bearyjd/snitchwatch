//! Review round 3 of PR #493: every row here failed before its fix.

use super::headers::LineEnd;
use super::{redact_text, redact_with_limit};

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
fn argv_written_out_as_a_list_is_hidden() {
    must_hide(&[
        // Rust `{:?}` of a Vec<String>, JSON, Python repr.
        (r#"args: ["mysql", "--password", "hunter2"]"#, "hunter2"),
        (r#"argv=["mysql","--password","hunter2"]"#, "hunter2"),
        ("['--token', 'abc123']", "abc123"),
        (r#"{"args":["--password","hunter2"]}"#, "hunter2"),
        (r#"Command { args: ["--password", "hunter2"] }"#, "hunter2"),
        ("cmd=[--password hunter2]", "hunter2"),
        ("(--password hunter2)", "hunter2"),
        (r#"cmd \"--password hunter2"#, "hunter2"),
        // A flag at the end of a list, value after a comma with no space.
        ("[--token,abc123]", "abc123"),
        // A wrapper after the flag, in a plain space-separated word.
        ("f(--password) hunter2", "hunter2"),
    ]);
}

#[test]
fn a_backslash_before_a_flag_still_splits_the_plain_words() {
    // Dropping `\\` from the plain-split trigger left all of these visible.
    must_hide(&[
        (r"x\ --password hunter2", "hunter2"),
        (r"path\ --token hunter2", "hunter2"),
    ]);
}

#[test]
fn only_the_closing_wrappers_of_a_listed_value_stay_visible() {
    assert_eq!(
        redact_text("(--password hunter2)", HOME),
        "(--password [redacted])"
    );
}

#[test]
fn list_forms_do_not_hide_what_is_not_a_secret_flag() {
    assert_eq!(
        redact_text(r#"args: ["ls", "--all", "dir"]"#, HOME),
        r#"args: ["ls", "--all", "dir"]"#
    );
}

#[test]
fn line_end_scans_are_charged_to_the_budget() {
    // 64 keys on one line. The cached line scan visits the line once; that
    // visit (about 1 step per byte) must be counted. Measured on this head:
    // 15.6 steps per byte with the charge, 14.6 without it, so a floor of 15
    // is passed only when the scan is charged. If a later change makes the
    // other rules cheaper, move the floor, do not drop the check.
    let text = "\"sid\":1,".repeat(64);
    let steps = redact_with_limit(&text, HOME, None).unwrap().steps;
    assert!(
        steps >= 15 * text.len(),
        "{steps} steps for {} bytes: the line scan is not charged",
        text.len()
    );
    // And the scan itself is what the charge counts.
    let mut line = LineEnd::default();
    line.end(text.as_bytes(), 7);
    assert!(line.visited() >= text.len() - 7);
}

#[test]
fn scheme_relative_urls_lose_their_credentials() {
    must_hide(&[
        ("//user:hunter2@host/x", "hunter2"),
        ("url=//user:hunter2@host/x", "hunter2"),
        ("curl '//user:hunter2@host/x'", "hunter2"),
    ]);
    assert_eq!(redact_text("//host/path", HOME), "//host/path");
    assert_eq!(redact_text("a//b@c", HOME), "a//b@c");
}

#[test]
fn an_escaped_space_or_a_quote_run_does_not_end_an_assignment_value() {
    must_hide(&[
        (r"PGPASSWORD=my\ secret", "secret"),
        (r"PASSWORD=alpha\ beta", "beta"),
        ("PASSWORD='blue'violet", "violet"),
        (r#"PASSWORD="blue"violet"#, "violet"),
        ("PASSWORD='a b'cc d", "cc"),
    ]);
    // The word after the value is its own word.
    assert!(redact_text("PASSWORD=x next", HOME).ends_with("next"));
}

#[test]
fn bracketed_form_field_names_are_classified() {
    must_hide(&[
        ("-d 'user=a&password[]=sample&x=1'", "sample"),
        ("password[]=sample", "sample"),
        ("-d 'a=1&token[0]=sample'", "sample"),
    ]);
    assert_eq!(redact_text("a[]=ok", HOME), "a[]=ok");
}

#[test]
fn other_homes_inside_a_longer_path_are_rewritten() {
    must_hide(&[
        (
            "/sysroot/ostree/deploy/default/var/home/bob/.ssh/id_ed25519",
            "bob",
        ),
        ("-I/usr/lib/../../home/bob/src", "bob"),
        ("../home/bob/x", "bob"),
        ("/tmp/../home/bob/x", "bob"),
        ("/home/../home/bob/x", "bob"),
        ("/tmp/tool&&/home/atlas/docs", "atlas"),
        ("/var/home/alice/x", "alice"),
        ("/sysroot/ostree/var/roothome/.ssh", "roothome"),
    ]);
    // A plain path that only contains the word `home` is not a home path.
    assert_eq!(redact_text("/usr/share/home/x", HOME), "/usr/share/home/x");
    assert_eq!(redact_text("/opt/var/lib/x", HOME), "/opt/var/lib/x");
}

#[test]
fn an_owner_home_cap_applies_before_trimming() {
    let long = format!("/home/atlas{}", "/".repeat(4096));
    assert_eq!(
        redact_text("/home/atlas/docs", Some(&long)),
        "/home/[user]/docs"
    );
    assert_eq!(
        redact_text("/home/atlas/docs", Some("/home/atlas/")),
        "~/docs"
    );
}
