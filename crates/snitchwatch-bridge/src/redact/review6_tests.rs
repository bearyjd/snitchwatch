//! Review round 6 of PR #498: every row here failed before its fix.

use super::argv_tests::run;
use super::{try_redact_argv, DepthBudget};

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
fn quotes_and_multibyte_in_a_wrapper_cluster_never_panic() {
    // The attached form's offset is in unquoted coordinates; the text is raw.
    must_hide(&[
        &["env", "-''éScurl -u me:S3cret x"],
        &["su", "-''écmysql -pS3cret"],
        &["runuser", "-''écmysql -pS3cret"],
        &["env", "-éScurl -u me:S3cret x"],
        // An odd number of quotes: the raw text from the unquoted offset is
        // balanced and starts inside the flag.
        &["env", "-'''Scurl -u me:S3cret x"],
        &["su", "-'''cmysql -pS3cret"],
        &["runuser", "-'''cmysql -pS3cret"],
        &["env", "-'S'curl -u me:S3cret x"],
        &["env", "--split-str''ing=curl -u me:S3cret x"],
        &["su", "--comm''and=mysql -pS3cret"],
    ]);
    // The ordinary attached forms still find their string.
    must_hide(&[
        &["env", "-Scurl -u me:S3cret x"],
        &["su", "-cmysql -pS3cret"],
        &["env", "--split-string=curl -u me:S3cret x"],
    ]);
}

#[test]
fn wrapper_attached_forms_with_quotes_and_multibyte_never_panic() {
    // Deterministic enumeration over a small alphabet in front of the string.
    let alphabet = [
        "-", "'", "\"", "é", "S", "c", "\\", "=", "-S", "-c", " ", "--",
    ];
    let mut checked = 0usize;
    let mut stack: Vec<Vec<usize>> = vec![Vec::new()];
    while let Some(cur) = stack.pop() {
        let cluster: String = cur.iter().map(|&i| alphabet[i]).collect();
        for wrapper in ["env", "su", "runuser", "ssh", "sudo", "sh"] {
            let word = format!("{cluster}curl -u me:S3cret x");
            let argv = vec![wrapper.to_string(), word];
            let _ = crate::redact::redact_argv(&argv, Some("/home/me"));
            checked += 1;
        }
        if cur.len() < 4 {
            for i in 0..alphabet.len() {
                let mut next = cur.clone();
                next.push(i);
                stack.push(next);
            }
        }
    }
    assert!(checked > 10_000, "{checked}");
}

#[test]
fn separators_glued_to_a_word_inside_paired_stray_apostrophes() {
    must_hide(&[
        &["sh", "-c", "echo don't;curl -u me:S3cret x;echo it's"],
        &["sh", "-c", "echo don't&&mysql -pS3cret;echo it's"],
        &["sh", "-c", "echo don't|curl -u me:S3cret x;echo it's"],
        &["sh", "-c", "echo don't$(mysql -pS3cret) it's"],
        &["sh", "-c", "echo don't`mysql -pS3cret` it's"],
        &["sh", "-c", "echo don't(mysql -pS3cret) it's"],
    ]);
    // A separator still ends the command in the plain pass.
    must_survive(&[&["sh", "-c", "echo 'a' ; curl x ; echo -u a:b"]]);
}

#[test]
fn redirections_do_not_split_a_command() {
    must_hide(&[
        &["sh", "-c", "curl 2>&1 -u me:S3cret x"],
        &["sh", "-c", "curl &>/dev/null -u me:S3cret x"],
        &["sh", "-c", "mysql >&2 -pS3cret"],
        &["sh", "-c", "curl <&3 -u me:S3cret x"],
        &["sh", "-c", "curl |& cat; mysql -pS3cret"],
    ]);
    // A real `&` still ends the command.
    must_survive(&[&["sh", "-c", "curl x & echo -u a:b"]]);
}

#[test]
fn ssh_remote_words_are_one_command_string() {
    must_hide(&[
        &["ssh", "host", "curl -u", "me:S3cret"],
        &["ssh", "host", "mysql", "-pS3cret"],
        &["ssh", "-p", "22", "host", "sh -c", "'mysql -pS3cret'"],
        &["ssh", "--", "host", "curl -u", "me:S3cret"],
    ]);
    // The remote command keeps its own option context.
    must_survive(&[&["ssh", "host", "ssh", "-p22", "remote"]]);
    assert_eq!(
        out(&["ssh", "--", "host", "echo\t\tok"]),
        ["ssh", "--", "host", "echo  ok"]
    );
}

#[test]
fn getopt_clusters_reach_their_rows() {
    must_hide(&[
        &["curl", "-sume:S3cret", "x"],
        &["curl", "-sualice:S3cret", "https://example.test/"],
        &["curl", "-sSu", "me:S3cret", "x"],
        &["curl", "-Uus:S3cret", "x"],
        &["ldapsearch", "-xw", "S3cret"],
        &["ldapsearch", "-xwS3cret"],
        &["sshpass", "-vpS3cret", "ssh"],
        &["sshpass", "-vp", "S3cret", "ssh"],
        &["smbclient", "-NU", "alice%S3cret", "//h/s"],
        &["smbclient", "-NUalice%S3cret", "//h/s"],
        &["redis-cli", "-ca", "S3cret"],
    ]);
    // An option that takes a value ends the cluster.
    must_survive(&[&["ldapsearch", "-xb", "dc=example"]]);
    // A value option before the flag letter: the cluster is not placed with
    // certainty (the letter may take no value here), so it fails closed and
    // the text after the flag letter is hidden (round 11).
    for argv in [
        &["curl", "-oumask:x", "https://example.test/"],
        &["curl", "-dusername:x", "https://example.test/"],
    ] {
        assert_ne!(out(argv), argv, "{argv:?}");
    }
}

#[test]
fn two_rows_on_one_flag_both_apply() {
    // The trace file name turns the curl row on; the SMB row must still hide.
    must_hide(&[&[
        "strace",
        "-o",
        "/tmp/curl",
        "smbclient",
        "-U",
        "alice%S3cret",
        "//host/share",
    ]]);
    must_hide(&[&[
        "strace",
        "-o",
        "/tmp/curl",
        "smbclient",
        "-Ualice%S3cret",
        "//host/share",
    ]]);
}

#[test]
fn a_sensitive_wrapper_assignment_hides_the_whole_element() {
    assert_eq!(
        out(&["env", "DB_PASSWORD=red S3cret", "true"]),
        ["env", "DB_PASSWORD=[redacted]", "true"]
    );
    assert_eq!(
        out(&["sudo", "-E", "TOKEN=blue S3cret", "cmd"]),
        ["sudo", "-E", "TOKEN=[redacted]", "cmd"]
    );
    must_survive(&[&["env", "LANG=en US", "true"]]);
}

#[test]
fn an_auth_scheme_reaches_the_credential_in_the_next_argument() {
    assert_eq!(
        out(&["app", "--auth", "Bearer", "S3cret"]),
        ["app", "--auth", "[redacted]", "[redacted]"]
    );
    assert_eq!(
        out(&["app", "--auth=Bearer", "S3cret"]),
        ["app", "--auth=[redacted]", "[redacted]"]
    );
    assert_eq!(
        out(&["app", "Authorization=Bearer", "S3cret"]),
        ["app", "Authorization=[redacted]", "[redacted]"]
    );
    // Only the credential: not a separator, not an empty element, not a later one.
    assert_eq!(
        out(&["app", "--auth", "Bearer"]),
        ["app", "--auth", "[redacted]"]
    );
    must_survive(&[&["app", "--other", "x"]]);
    assert_eq!(
        out(&["app", "--auth", "Bearer", ";", "ls"]),
        ["app", "--auth", "[redacted]", ";", "ls"]
    );
    assert_eq!(
        out(&["app", "--auth", "Bearer", "", "x"]),
        ["app", "--auth", "[redacted]", "", "x"]
    );
}

#[test]
fn a_comma_in_one_argument_does_not_pair_the_flag_with_the_next_one() {
    must_survive(&[&["app", "--token", "", "report", "a,b"]]);
    // The list form inside one element still works.
    assert_eq!(
        out(&["app", "[--token,S3cret]"]),
        ["app", "[--token,[redacted]]"]
    );
}

#[test]
fn shell_recursion_uses_the_wrapper_budget_left_at_the_shell() {
    must_hide(&[
        &[
            "sudo",
            "env",
            "nice",
            "nohup",
            "sh",
            "-c",
            "env printf -pS3cret",
        ],
        &[
            "sudo",
            "env",
            "nice",
            "nohup",
            "bash",
            "-c",
            "mysql -pS3cret",
        ],
    ]);
}

#[test]
fn many_shell_options_stay_cheap_and_still_find_the_string() {
    let mut argv: Vec<String> = vec!["bash".into()];
    argv.extend(std::iter::repeat_n("-e".to_string(), 3000));
    argv.push("-c".into());
    argv.push("mysql -pS3cret".into());
    let (r, _) = try_redact_argv(&argv, Some("/home/me")).expect("within the budget");
    assert!(!r.args.join(" ").contains(CANARY));
    let mut argv: Vec<String> = vec!["sh".into()];
    argv.extend(std::iter::repeat_n("-/sh".to_string(), 200));
    argv.push("-c".into());
    argv.push("mysql -pS3cret".into());
    let (r, _) = try_redact_argv(&argv, Some("/home/me")).expect("within the budget");
    assert!(!r.args.join(" ").contains(CANARY));
}

#[test]
fn shell_look_alike_options_cost_linear_steps() {
    // `-/sh` is an option word whose basename is a shell: each one once
    // rescanned every option after it.
    for unit in ["-/sh ", "+/sh ", "-x/bash ", "sh --rcfile "] {
        let one = unit.repeat(16 * 1024 / unit.len());
        let argv = vec![one; 64];
        let (_, steps) = try_redact_argv(&argv, Some("/home/me")).expect("within the budget");
        let examined = 64 * (16 * 1024 + 1);
        let limit = 4096 + 64 * examined;
        assert!(steps * 3 < limit, "{unit:?}: {steps} steps of {limit}");
    }
    let _ = DepthBudget::new();
}

#[test]
fn the_option_scan_visits_each_state_once() {
    use super::shell::StringIndex;
    // 3000 shell look-alike options and no `-c`: every start finds the same end.
    let args: Vec<String> = vec!["-/sh".to_string(); 3000];
    let mut index = StringIndex::new(args.len());
    for from in 0..args.len() {
        assert_eq!(index.find(false, &args, from), None);
    }
    assert!(index.visited <= 2 * args.len() + 2, "{}", index.visited);
    // And with a `-c` at the end the answer is the same for every start.
    let mut args = args;
    args.extend(["-c".to_string(), "mysql -pX".to_string()]);
    let mut index = StringIndex::new(args.len());
    for from in 0..3000 {
        assert_eq!(index.find(false, &args, from), Some(3001));
    }
    assert!(index.visited <= 2 * args.len() + 2, "{}", index.visited);
}

#[test]
fn two_rows_on_the_long_user_option_both_apply() {
    must_hide(&[
        &[
            "strace",
            "-o",
            "/tmp/curl",
            "smbclient",
            "--user",
            "alice%S3cret",
            "//h/s",
        ],
        &[
            "strace",
            "-o",
            "/tmp/curl",
            "smbclient",
            "--user=alice%S3cret",
            "//h/s",
        ],
    ]);
}
