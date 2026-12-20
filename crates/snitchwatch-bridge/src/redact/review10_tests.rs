//! Review round 10 of PR #498: every row here failed (or had no test) before
//! its fix.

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
    for argv in rows {
        assert_eq!(run(argv).args, *argv, "{argv:?}");
    }
}

#[test]
fn a_table_program_straight_after_an_equals_sign_still_runs_its_row() {
    must_hide(&[
        &[
            "ssh",
            "-o",
            "RemoteCommand=mysql -uroot -pS3cret db",
            "host",
        ],
        &["ssh", "-oRemoteCommand=curl -u me:S3cret x", "host"],
        &["gcloud", "compute", "ssh", "vm", "--command=mysql -pS3cret"],
        &[
            "gcloud",
            "compute",
            "ssh",
            "vm",
            "--command=cd /app;mysql -pS3cret",
        ],
        &[
            "ssh",
            "-o",
            "ProxyCommand=sshpass -p S3cret ssh -W %h:%p jump",
            "host",
        ],
        &["git", "-c", "core.sshCommand=sshpass -p S3cret ssh", "pull"],
        &["rsync", "--rsh=sshpass -p S3cret ssh", "a", "h:b"],
        &[
            "env",
            "GIT_SSH_COMMAND=sshpass -p S3cret ssh",
            "git",
            "pull",
        ],
        &[
            "sh",
            "-c",
            "GIT_SSH_COMMAND=\"sshpass -p S3cret ssh\" git pull",
        ],
        &["sh", "-c", "export CMD=\"redis-cli -a S3cret\""],
        &["app", "--exec=redis-cli -a S3cret"],
        &["app", "--exec=/usr/bin/redis-cli -a S3cret"],
    ]);
}

#[test]
fn a_table_name_after_an_equals_sign_with_no_flag_after_it_survives() {
    must_survive(&[
        &["app", "--name=mysql"],
        &["app", "--name=mysql", "-p", "8080"],
        &["ssh", "-o", "RemoteCommand=mysql", "host"],
    ]);
}

#[test]
fn a_quoted_flag_name_inside_a_shell_string_is_still_matched() {
    // flag_start skips the quotes left by a plain split: without it these leak.
    must_hide(&[
        &["sh", "-c", "mysql \"-pS3cret\""],
        &["sh", "-c", "curl \"-u\" me:S3cret x"],
        &["sh", "-c", "sshpass \"-p\" S3cret ssh h"],
    ]);
}

#[test]
fn a_login_shell_argv0_still_carries_a_command_string() {
    must_hide(&[&["-bash", "-c", "x -pS3cret 'oops"]]);
}

#[test]
fn ssh_short_options_b_and_p_take_a_value() {
    // `-B eth0` is not the host: the remote command still starts at its word.
    must_hide(&[&["ssh", "-B", "eth0", "host", "mysql", "-pS3cret"]]);
    must_survive(&[
        &["ssh", "-B", "en0", "-p", "2222", "host"],
        &["ssh", "-P", "tag", "-p", "2222", "host"],
    ]);
}
