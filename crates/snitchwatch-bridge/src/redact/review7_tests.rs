//! Review round 7 of PR #498: every row here failed before its fix.

use super::argv_tests::run;
use super::shell::command_string_index;

const CANARY: &str = "S3cret";

fn out(argv: &[&str]) -> Vec<String> {
    run(argv).args
}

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
            let got = out(argv);
            (got != *argv).then(|| format!("{argv:?}\n   got {got:?}"))
        })
        .collect();
    assert!(bad.is_empty(), "{} changed:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn a_leftover_element_is_split_at_glued_separators() {
    must_hide(&[
        &["watch", "true;mysql -pS3cret"],
        &["watch", "x|curl -u me:S3cret y"],
        &["watch", "a&&mysql -pS3cret"],
        &["watch", "cd x;curl -u me:S3cret y"],
        &["script", "-qc", "a;mysql -pS3cret", "/dev/null"],
        &["script", "-qc", "cd x;mysql -pS3cret", "/dev/null"],
        &["tmux", "new", "-d", "a;mysql -pS3cret"],
        &[
            "gcloud",
            "compute",
            "ssh",
            "vm",
            "--command=cd /app;mysql -pS3cret",
        ],
        &[
            "gcloud",
            "compute",
            "ssh",
            "vm",
            "--command",
            "cd /app&&mysql -pS3cret",
        ],
        &[
            "gcloud",
            "compute",
            "ssh",
            "vm",
            "--command=x|curl -u me:S3cret y",
        ],
        &[
            "az",
            "vm",
            "run-command",
            "invoke",
            "--scripts",
            "cd /;curl -u me:S3cret x",
        ],
        &["pssh", "-H", "h", "cd /app;mysql -pS3cret"],
        &["pssh", "-H", "h", "a&&curl -u me:S3cret x"],
    ]);
}

#[test]
fn the_split_of_a_leftover_element_never_turns_every_row_on() {
    // No table word: nothing is guessed from a bare `-p` or `-a`.
    must_survive(&[
        &["watch", "echo -p 22;ls -a 5"],
        &["watch", "x|nc -p 22 host"],
    ]);
}

#[test]
fn a_stray_apostrophe_in_a_leftover_element_does_not_hide_the_program() {
    must_hide(&[
        &["watch", "it's 'curl -u me:S3cret x"],
        &["watch", "don't mysql -pS3cret it's"],
    ]);
}

#[test]
fn the_plain_pass_of_a_leftover_element_keeps_a_value_with_a_separator_whole() {
    // The cut pass alone would hide `S3` and leave `cret` in view.
    let got = out(&["watch", "it's 'curl -u me:S3;cret x"]);
    assert!(!got.join(" ").contains("cret"), "{got:?}");
}

#[test]
fn the_wrapper_cap_scans_an_element_with_spaces_as_free_text() {
    must_hide(&[
        &["sudo", "sudo", "sudo", "sudo", "sudo", "foo", "x -pS3cret"],
        &[
            "sudo",
            "nice",
            "ionice",
            "timeout",
            "5",
            "su",
            "-c",
            "cd /;mysql -pS3cret",
        ],
        &[
            "sudo",
            "sudo",
            "sudo",
            "sudo",
            "sudo",
            "sh",
            "-c",
            "cd /;mysql -pS3cret",
        ],
    ]);
}

#[test]
fn runuser_long_user_option_still_reaches_the_program() {
    must_hide(&[
        &[
            "runuser",
            "--user",
            "alice",
            "--",
            "env",
            "-S",
            "echo ok;curl -u me:S3cret x",
        ],
        &[
            "runuser",
            "--user=alice",
            "--",
            "env",
            "-S",
            "echo ok;curl -u me:S3cret x",
        ],
        &[
            "runuser",
            "-u",
            "alice",
            "--",
            "env",
            "-S",
            "echo ok;curl -u me:S3cret x",
        ],
        &[
            "runuser",
            "--user",
            "bob",
            "--",
            "ssh",
            "host",
            "curl -u",
            "me:S3cret",
        ],
        &[
            "runuser",
            "--user=bob",
            "--",
            "ssh",
            "host",
            "curl -u",
            "me:S3cret",
        ],
    ]);
}

#[test]
fn a_login_shell_name_is_a_shell() {
    must_hide(&[
        &["-bash", "-c", "cd /;mysql -pS3cret"],
        &["-sh", "-c", "cd /;mysql -pS3cret"],
        &["-zsh", "-c", "mysql -pS3cret"],
    ]);
    must_survive(&[&["-bash"], &["-zsh", "-l"], &["-sh", "-c", "echo hi"]]);
}

#[test]
fn fish_long_command_option_takes_the_string() {
    let idx = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        command_string_index("fish", &args)
    };
    assert_eq!(idx(&["--command", "x"]), Some(1));
    assert_eq!(idx(&["--command=x"]), Some(0));
    assert_eq!(idx(&["-N", "--command", "x"]), Some(2));
    // Other shells have no such long option.
    let bash: Vec<String> = ["--command", "x"].iter().map(|s| s.to_string()).collect();
    assert_eq!(command_string_index("bash", &bash), None);
    must_hide(&[
        &["fish", "--command", "true;mysql -pS3cret"],
        &["fish", "--command=true;mysql -pS3cret"],
    ]);
}

#[test]
fn a_redirection_glued_to_the_program_does_not_hide_it() {
    must_hide(&[
        &["sh", "-c", "curl>/dev/null -u me:S3cret x"],
        &["bash", "-c", "mysql<x -pS3cret"],
        &["ssh", "h", "mysql<x -pS3cret"],
        &["sh", "-c", "curl 2>/dev/null -u me:S3cret x"],
        &["sh", "-c", "curl>out -u me:S3cret x"],
        &["sh", "-c", "curl&>out -u me:S3cret x"],
        &["bash", "-c", "curl >|out -u me:S3cret x"],
        &["bash", "-c", "curl>|out -u me:S3cret x"],
        &["bash", "-c", "x >|o;mysql -pS3cret"],
        // A stray apostrophe leaves the string balanced but the program word
        // quoted: only the cut plain pass finds it.
        &["sh", "-c", "it's 'curl>out -u me:S3cret x"],
        &["bash", "-c", "it's 'curl>|out -u me:S3cret x"],
        &["bash", "-c", "it's 'curl&>out -u me:S3cret x"],
    ]);
    // A redirection is not a command boundary: the arguments stay with the program.
    must_survive(&[&["sh", "-c", "echo a>b c"], &["sh", "-c", "echo 2>&1 ok"]]);
}

#[test]
fn a_header_name_with_spaces_hides_the_next_elements() {
    must_hide(&[
        &["echo", "Authorization :", "Bearer", "S3cret"],
        &["echo", "Authorization: ", "Bearer", "S3cret"],
        &["echo", "Authorization : ", "Bearer", "S3cret"],
        &["echo", "Authorization:", "Bearer", "S3cret"],
    ]);
    must_survive(&[
        &["echo", "Note :", "hello"],
        &["echo", "Accept: ", "text/plain"],
    ]);
}

#[test]
fn curl_hash_flag_does_not_end_the_cluster() {
    must_hide(&[
        &["curl", "-#u", "me:S3cret", "x"],
        &["curl", "-#uS3:S3cret", "x"],
    ]);
}

#[test]
fn a_real_newline_inside_a_joined_ssh_element_ends_the_command() {
    // (The newline itself shows as a space.)
    assert_eq!(
        out(&["ssh", "host", "mysql --help\nssh", "-p22", "inner"]),
        ["ssh", "host", "mysql --help ssh", "-p22", "inner"]
    );
    assert_eq!(
        out(&["ssh", "host", "mysql\nssh", "-p2222", "other"]),
        ["ssh", "host", "mysql ssh", "-p2222", "other"]
    );
    // The inserted join still reads as a space.
    must_hide(&[&["ssh", "host", "mysql", "-pS3cret"]]);
}

#[test]
fn every_element_of_the_joined_ssh_command_keeps_its_whitespace() {
    assert_eq!(
        out(&["ssh", "host", "echo", "a\t\tb"]),
        ["ssh", "host", "echo", "a  b"]
    );
}

#[test]
fn a_clipped_empty_element_is_not_counted_as_a_redaction() {
    let r = run(&["ssh", "host", "sshpass", "-p 'example", "", "value'"]);
    assert_eq!(r.args.len(), 6);
    assert_eq!(r.args[4], "", "{:?}", r.args);
    assert_eq!(r.redactions, 2, "{:?}", r.args);
}
