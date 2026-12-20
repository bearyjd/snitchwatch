//! Review round 8 of PR #498: every row here failed before its fix.

use super::argv_tests::run;

const CANARY: &str = "S3cret";

fn must_hide(rows: &[&[&str]]) {
    let bad: Vec<String> = rows
        .iter()
        .filter_map(|argv| {
            let r = run(argv);
            (r.args.join(" ").contains(CANARY) || r.args.len() != argv.len())
                .then(|| format!("{argv:?}\n   got {:?}", r.args))
        })
        .collect();
    assert!(bad.is_empty(), "{} leaked:\n{}", bad.len(), bad.join("\n"));
}

fn must_survive(rows: &[&[&str]]) {
    let bad: Vec<String> = rows
        .iter()
        .filter_map(|argv| {
            let got = run(argv).args;
            (got != *argv).then(|| format!("{argv:?}\n   got {got:?}"))
        })
        .collect();
    assert!(bad.is_empty(), "{} changed:\n{}", bad.len(), bad.join("\n"));
}

/// Double-quote a string for a shell: one escape layer.
fn dq(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

#[test]
fn a_multi_line_value_inside_one_element_is_hidden_whole() {
    must_hide(&[
        &["curl", "-d", "{\"apiKey\": {\n\"value\": \"S3cret\"}}"],
        &["curl", "--json", "{\n \"secrets\": [\n  \"S3cret\"\n ]\n}"],
        &[
            "sh",
            "-c",
            "curl -d '{\n\"token\": {\n\"v\": \"S3cret\"}}' x",
        ],
        &["app", "password =\nS3cret"],
        &["app", "password =\n\n  S3cret"],
        &["curl", "-H", "Authorization:\nBearer S3cret"],
    ]);
    // A value that closes on its own line leaves the next element alone.
    must_survive(&[&["curl", "-d", "{\"name\": {\"a\": 1}}", "x"]]);
    assert_eq!(
        run(&["app", "{\n\"user\": 1\n}", "x"]).args,
        ["app", "{ \"user\": 1 }", "x"]
    );
}

#[test]
fn nested_command_strings_lose_the_outer_escaping() {
    must_hide(&[
        &["sh", "-c", "sh -c mysql\\ -pS3cret"],
        &["sh", "-c", "sh -c \"mysql\\\\ -pS3cret\""],
        &["bash", "-c", "mysql\\ -pS3cret"],
    ]);
    // Double-quote nesting down to the cap and past it.
    for base in ["mysql -pS3cret", "x -pS3cret"] {
        let mut cmd = base.to_string();
        for level in 1..=6 {
            cmd = format!("sh -c {}", dq(&cmd));
            // `x` is no table word: one layer of quotes is not enough to read it
            // as free text.
            if base.starts_with('x') && level < 2 {
                continue;
            }
            let got = run(&["sh", "-c", &cmd]).args.join(" ");
            assert!(!got.contains(CANARY), "{base:?} level {level}: {got}");
        }
    }
}

#[test]
fn redirections_are_not_flag_values() {
    must_hide(&[
        &[
            "sh",
            "-c",
            "curl -u >out alice:S3cret https://example.invalid",
        ],
        &[
            "sh",
            "-c",
            "curl -u 2>/dev/null alice:S3cret https://example.invalid",
        ],
        &[
            "sh",
            "-c",
            "curl -u > out alice:S3cret https://example.invalid",
        ],
        &[
            "sh",
            "-c",
            "curl -u <in alice:S3cret https://example.invalid",
        ],
        &["sh", "-c", "sshpass -p >/dev/null S3cret ssh h"],
    ]);
    must_survive(&[&["sh", "-c", "echo hi >out"]]);
}

#[test]
fn env_split_string_takes_the_trailing_arguments() {
    must_hide(&[
        &[
            "env",
            "-S",
            "curl -u",
            "alice:S3cret",
            "https://example.invalid",
        ],
        &["env", "--split-string", "mysql", "-pS3cret"],
        &["env", "-S", "sshpass -p", "S3cret", "ssh", "h"],
    ]);
}

#[test]
fn mysql_short_option_clusters_end_in_the_password() {
    must_hide(&[
        &["mysql", "-vpS3cret"],
        &["mysql", "-BpS3cret"],
        &["mysqldump", "-uroot", "-sNpS3cret", "db"],
        &["mysql", "-uroot", "-pS3cret"],
    ]);
    must_survive(&[
        &["mysql", "-p"],
        &["mysql", "-vp", "db"],
        &["mysql", "-P3306", "-h", "db"],
        &["mysql", "-e", "select 1", "db"],
    ]);
}

#[test]
fn an_auth_scheme_header_reaches_the_next_element() {
    must_hide(&[&["x", "Authorization: Bearer", "S3cret"]]);
}
