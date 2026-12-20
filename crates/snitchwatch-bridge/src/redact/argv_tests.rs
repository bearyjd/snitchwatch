//! `redact_argv`: the shape corpus of spec test 1 (wrappers, unlisted programs,
//! shell strings, separators, separated values, bodies), exact outputs, the
//! nesting caps, whitespace handling and the output bounds.

use super::argv::{fail_closed, try_redact_argv_with};
use super::bounds::{
    MAX_ARGS, MAX_ARG_CHARS, MAX_INPUT_BYTES_PER_ARG, MAX_TOTAL_CHARS, STEP_LIMIT_BASE,
    STEP_LIMIT_PER_BYTE,
};
use super::{redact_argv, try_redact_argv, DepthBudget, RedactError, Redacted};

const HOME: Option<&str> = Some("/home/me");
const CANARY: &str = "S3cret";

pub(super) fn run(argv: &[&str]) -> Redacted {
    let owned: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
    redact_argv(&owned, HOME)
}

fn out(argv: &[&str]) -> Vec<String> {
    run(argv).args
}

thread_local! {
    /// (rows that must hide, rows that must survive) seen by this thread.
    static COVERAGE: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

/// Every row must hide the canary and keep the argument count.
fn must_hide(rows: &[&[&str]]) {
    COVERAGE.with(|c| c.set((c.get().0 + rows.len(), c.get().1)));
    let bad: Vec<String> = rows
        .iter()
        .filter_map(|argv| {
            let r = run(argv);
            let joined = r.args.join(" ");
            (joined.contains(CANARY) || r.args.len() != argv.len())
                .then(|| format!("{argv:?}\n   got {:?}", r.args))
        })
        .collect();
    assert!(bad.is_empty(), "{} leaked:\n{}", bad.len(), bad.join("\n"));
}

/// Every row must come out unchanged.
fn must_survive(rows: &[&[&str]]) {
    COVERAGE.with(|c| c.set((c.get().0, c.get().1 + rows.len())));
    let bad: Vec<String> = rows
        .iter()
        .filter_map(|argv| {
            let got = out(argv);
            (got != *argv).then(|| format!("{argv:?}\n   got {got:?}"))
        })
        .collect();
    assert!(bad.is_empty(), "{} changed:\n{}", bad.len(), bad.join("\n"));
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[test]
fn exact_outputs() {
    assert_eq!(
        out(&["curl", "-u", "me:S3cret", "https://example.org/"]),
        ["curl", "-u", "me:[redacted]", "https://example.org/"]
    );
    assert_eq!(out(&["mysql", "-pS3cret"]), ["mysql", "-p[redacted]"]);
    assert_eq!(
        out(&["sshpass", "-p", "S3cret", "ssh", "h"]),
        ["sshpass", "-p", "[redacted]", "ssh", "h"]
    );
    assert_eq!(
        out(&["curl", "--user=me:S3cret", "x"]),
        ["curl", "--user=me:[redacted]", "x"]
    );
    assert_eq!(
        out(&["smbclient", "-U", "me%S3cret", "//h/s"]),
        ["smbclient", "-U", "me%[redacted]", "//h/s"]
    );
    let r = run(&["curl", "-u", "me:S3cret", "x"]);
    assert_eq!(r.redactions, 1);
    assert_eq!(r.rules_version, "redact-v1");
    assert!(r.withheld.is_empty());
}

#[test]
fn wrappers_reach_the_program_row() {
    must_hide(&[
        &["sudo", "-u", "x", "mysql", "-pS3cret"],
        &["env", "DB_PASSWORD=S3cret", "cmd"],
        &["timeout", "5", "curl", "-u", "me:S3cret", "https://x"],
        &["flatpak-spawn", "--host", "sshpass", "-pS3cret", "ssh", "h"],
        &["nice", "-n", "5", "redis-cli", "-a", "S3cret"],
        &["nohup", "curl", "-u", "me:S3cret", "https://x"],
        &["setsid", "mysql", "-pS3cret"],
        &["stdbuf", "-oL", "mysql", "-pS3cret"],
        &["ionice", "-c3", "mysql", "-pS3cret"],
        &["chrt", "10", "mysql", "-pS3cret"],
        &["taskset", "0x3", "mysql", "-pS3cret"],
        &["xargs", "mysql", "-pS3cret"],
        &["pkexec", "mysql", "-pS3cret"],
        &["doas", "-u", "x", "mysql", "-pS3cret"],
        &["runuser", "-u", "x", "--", "mysql", "-pS3cret"],
        &["systemd-run", "--user", "mysql", "-pS3cret"],
        &["su", "-c", "mysql -pS3cret"],
        &["su", "-c", "mysql -pS3cret", "root"],
        &["runuser", "-c", "mysql -pS3cret", "x"],
        &["ssh", "host", "mysql -pS3cret"],
        &["ssh", "-p", "22", "host", "mysql", "-pS3cret"],
        &["env", "-S", "curl -u me:S3cret https://x"],
        &["env", "-SS", "curl -u me:S3cret https://x"],
        &["env", "-Scurl -u me:S3cret https://x"],
        &["env", "--split-string=curl -u me:S3cret https://x"],
        &["firejail", "curl", "-u", "me:S3cret", "https://x"],
        &[
            "sudo", "env", "FOO=1", "nice", "-n", "5", "mysql", "-pS3cret",
        ],
        &["/usr/bin/sudo", "/usr/bin/mysql", "-pS3cret"],
    ]);
}

#[test]
fn unlisted_programs_shapes_reach_the_row() {
    must_hide(&[
        &["script", "-c", "curl -u me:S3cret x"],
        &["firejail", "bash", "-c", "mysql -pS3cret"],
        &["podman", "exec", "c", "sh", "-c", "mysql -pS3cret"],
        &["watch", "curl -u me:S3cret x"],
        &["distrobox-enter", "--", "bash", "-lc", "mysql -pS3cret"],
        &["unshare", "-r", "mysql", "-pS3cret"],
        &["chroot", "/r", "mysql", "-pS3cret"],
        &["nsenter", "-t", "1", "-m", "mysql", "-pS3cret"],
        &["strace", "-f", "sh", "-c", "mysql -pS3cret"],
        &["strace", "-o", "/tmp/curl", "mysql", "-pS3cret"],
        &["watch", "watch", "curl -u me:S3cret x"],
    ]);
}

#[test]
fn shell_strings_with_full_option_parsing() {
    let c = "curl -u me:S3cret https://x";
    must_hide(&[
        &["bash", "-c", c],
        &["bash", "-lc", c],
        &["sh", "-ec", c],
        &["dash", "-c", c],
        &["zsh", "-c", c],
        &["ksh", "-c", c],
        &["fish", "-c", c],
        &["/bin/bash", "-c", c],
        &["bash", "-o", "pipefail", "-c", c],
        &["bash", "-eo", "pipefail", "-c", c],
        &["bash", "-c", "-e", c],
        &["bash", "-c", "--", c],
        &["sh", "-c", "-e", c],
        &["bash", "+o", "history", "-c", c],
        &["bash", "-O", "extglob", "-c", c],
        &["bash", "+O", "extglob", "-c", c],
        &["bash", "--rcfile", "F", "-c", c],
        &["bash", "--init-file", "F", "-c", c],
        &["bash", "--norc", "-c", c, "name", "arg"],
        &["bash", "-c", "curl -u me:S3cret 'unbalanced"],
        &["bash", "-c", "curl -u me:S3cret \"unbalanced"],
        &["bash", "-c", "echo don't; curl -u me:S3cret x; echo it's"],
    ]);
    // Later operands are scanned as plain words.
    must_hide(&[&["bash", "-c", "true", "x", "--password", "S3cret"]]);
    // An unbalanced quote applies every row to the plain words; a balanced one does not.
    must_hide(&[
        &["sh", "-c", "x -pS3cret 'oops"],
        &["sh", "-c", "x -pS3cret \"oops"],
    ]);
    // No `c` means no command string: the first operand is a script.
    assert_eq!(
        out(&["bash", "script.sh", "-c"]),
        ["bash", "script.sh", "-c"]
    );
}

#[test]
fn nested_shells_and_wrappers() {
    let inner = sh_quote("mysql -pS3cret");
    let mid = format!("sudo -u x sh -c {inner}");
    let top = format!("sh -c {}", sh_quote(&mid));
    must_hide(&[&["sh", "-c", &mid], &["bash", "-c", &top]]);
}

#[test]
fn separators_each_with_a_secret_in_the_second_command() {
    let mut rows: Vec<Vec<String>> = Vec::new();
    for second in ["curl -u me:S3cret https://x", "mysql -pS3cret"] {
        for sep in [
            "\n", "\t", "\r", " ; ", ";", " | ", "|", " & ", "&", " && ", "&&", " || ", "||",
            "\n\n", "\r\n",
        ] {
            rows.push(vec![
                "sh".into(),
                "-c".into(),
                format!("cd /tmp{sep}{second}"),
            ]);
        }
        for text in [
            format!("(cd /tmp; {second})"),
            format!("(cd /tmp)({second})"),
            format!("echo $({second})"),
            format!("echo `{second}`"),
            format!("echo \"$({second})\""),
            format!("x=$({second})"),
            format!("echo ok\n{second}"),
            format!("curl https://x\n{second}"),
        ] {
            rows.push(vec!["sh".into(), "-c".into(), text]);
        }
    }
    let refs: Vec<Vec<&str>> = rows
        .iter()
        .map(|r| r.iter().map(String::as_str).collect())
        .collect();
    let slices: Vec<&[&str]> = refs.iter().map(Vec::as_slice).collect();
    must_hide(&slices);
}

#[test]
fn separated_values_and_names() {
    must_hide(&[
        &["openssl", "x509", "-passin", "pass:S3cret"],
        &["openssl", "x509", "-passout", "env:S3cret"],
        &["openssl", "x509", "-pass", "file:S3cret"],
        &["keytool", "-storepass", "S3cret"],
        &["redis-cli", "-a", "S3cret"],
        &["ldapsearch", "-w", "S3cret"],
        &["ldapsearch", "-wS3cret"],
        &["ldappasswd", "-w", "S3cret"],
        &["docker", "login", "-p", "S3cret"],
        &["podman", "login", "-u", "me", "-p", "S3cret", "r"],
        &["sshpass", "-pS3cret", "ssh", "h"],
        &["smbclient", "-U", "me%S3cret", "//h/s"],
        &["rpcclient", "--user=me%S3cret", "h"],
        &["curl", "-U", "me:S3cret", "x"],
        &["curl", "--proxy-user", "me:S3cret", "x"],
        &["curl", "-sSu", "me:S3cret", "x"],
        &["wget", "--password", "S3cret", "x"],
        &["wget", "--http-password=S3cret", "x"],
        &["wget", "--ftp-password", "S3cret", "x"],
        &["mysqldump", "-uroot", "-pS3cret", "db"],
        &["mariadb", "-pS3cret"],
        &["mysqladmin", "-pS3cret", "status"],
        &[
            "git",
            "-c",
            "http.extraHeader=Authorization: Bearer S3cret",
            "fetch",
        ],
        &["curl", "-ume:S3cret", "x"],
        &["curl", "-Ume:S3cret", "x"],
        &["curl", "--proxy-user=me:S3cret", "x"],
        &["smbclient", "-Ume%S3cret"],
        &["docker", "login", "-pS3cret"],
        &["wget", "--password=S3cret", "x"],
        &["sshpass", "-pS3cret", "x"],
        &["openssl", "x", "-passout", "pass:S3cret"],
        &["app", "--clientSecret=S3cret"],
        &["app", "awsSecretAccessKey=S3cret"],
        &["app", "--access-tokens=S3cret"],
        &["app", "X-Auth-Token: S3cret"],
    ]);
}

#[test]
fn bodies_lists_and_token_shapes() {
    let hex = "0123456789abcdef0123456789abcdef".to_string() + CANARY;
    must_hide(&[
        &["psql", "host=h password=S3cret dbname=d"],
        &["mount", "-o", "username=a,password=S3cret", "x"],
        &["curl", "-d", "{\"password\":\"S3cret\"}", "x"],
        &["curl", "-d", "user=a&password=S3cret", "x"],
        &[
            "curl",
            "-d",
            "{\"user\": \"a\", \"password\": \"S3cret\"}",
            "x",
        ],
        &["curl", "-H", "Authorization: Basic S3cret", "x"],
        &["curl", "-H", "Authorization: Bearer S3cret", "x"],
        &["curl", "https://me:S3cret@host/x"],
        &["curl", "https://h/p?token=S3cret"],
        &["echo", "ghp_aBcDeFgHiJkLmNoPqRsTuVwXyZ0123456789S3cret"],
        &["echo", &hex],
    ]);
}

#[test]
fn header_rule_is_scoped_across_argv_words() {
    must_hide(&[
        &["echo", "Authorization:", "Bearer", "S3cret"],
        &["sh", "-c", "echo Authorization: Bearer S3cret"],
    ]);
    // A header inside one element stops at the element.
    assert_eq!(
        out(&["curl", "-H", "Authorization: Bearer S3cret", "https://x"]),
        ["curl", "-H", "Authorization: [redacted]", "https://x"]
    );
    // A command separator word ends the scope.
    assert_eq!(
        out(&["echo", "Authorization:", ";", "ls"]),
        ["echo", "Authorization:", ";", "ls"]
    );
}

#[test]
fn generic_dash_p_and_other_uncovered_shapes_survive() {
    must_survive(&[
        &["ssh", "-p", "22", "host"],
        &["ssh", "-p22", "host", "ls"],
        &["ls", "-p", "/tmp"],
        &["mysql", "-p"],
        &["mysql", "-P", "3306", "-h", "h"],
        &["docker", "run", "-p", "80:80", "img"],
        &["scp", "-P", "22", "a", "h:b"],
        &["curl", "-u", "me", "https://x"],
        &["nc", "-p", "80", "h"],
        &["redis-cli", "-p", "6379", "-h", "h"],
        &["ldapsearch", "-p", "389", "-h", "h"],
        &["sshpass", "-e", "ssh", "h"],
        &["wget", "-p", "x"],
        &["curl", "-p", "x", "-x", "proxy:80"],
        &["docker", "login", "-u", "me", "registry"],
        &["smbclient", "-L", "h", "-N"],
        &["openssl", "s_client", "-connect", "h:443"],
        &["bash", "-c", "x -pS3cret 'ok'"],
        &["echo", "hello", "world"],
        &["app", "--keyboard", "--passive", "--author", "me"],
        &["sudo", "-p", "prompt", "ls", "-p"],
        &["bash", "-c", "ls -p /tmp"],
        &["bash", "-c", "ssh -p 22 host ls"],
        &["myprog", "-p 22 x"],
        &["myprog", "-d", "{\"user\": \"a\", \"n\": \"b\"}"],
        &["app", "--flag", "a b", "c"],
        // `su` has no program, so its operands get no every-row fallback.
        &["su", "-c", "ls", "root", "--", "-p", "22"],
        // A separator ends the row of the program before it.
        &["curl", "x", ";", "ssh", "-u", "a:b"],
        &["sh", "-c", "echo 'a' ; curl x ; echo -u a:b"],
    ]);
}

#[test]
fn every_row_fallback_needs_no_table_word_and_no_program() {
    // No program word is left after the wrapper: every row applies.
    must_hide(&[
        &["sudo", "--", "-pS3cret"],
        &["nice", "-n", "5", "--", "-wS3cret"],
        &["sudo", "-u", "x", "--", "-a", "S3cret"],
    ]);
    // A table word anywhere switches the fallback off.
    assert_eq!(
        out(&["sudo", "--", "-p", "22", "curl", "-s"]),
        ["sudo", "--", "-p", "22", "curl", "-s"]
    );
}

/// Run with the given counters already spent.
fn out_spent(argv: &[&str], wrappers: u8, shells: u8, rescans: u8) -> Vec<String> {
    let mut budget = DepthBudget::new();
    for _ in 0..wrappers {
        budget = budget.enter_wrapper().unwrap();
    }
    for _ in 0..shells {
        budget = budget.enter_shell().unwrap();
    }
    for _ in 0..rescans {
        budget = budget.enter_rescan().unwrap();
    }
    let owned: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
    try_redact_argv_with(&owned, HOME, budget, None)
        .unwrap()
        .0
        .args
}

#[test]
fn nesting_caps_apply_every_row_to_the_over_deep_string_only() {
    // Generic `-p` has no row of its own: only a cap hit hides it.
    let shell = ["sh", "-c", "x -pS3cret"];
    assert_eq!(out_spent(&shell, 0, 0, 0), shell);
    assert_eq!(
        out_spent(&shell, 0, 2, 0),
        shell,
        "the third shell string is entered"
    );
    assert_eq!(out_spent(&shell, 0, 3, 0), ["sh", "-c", "x -p[redacted]"]);
    let wrap = ["sudo", "nice", "x", "-pS3cret"];
    assert_eq!(out_spent(&wrap, 0, 0, 0), wrap);
    assert_eq!(
        out_spent(&wrap, 2, 0, 0),
        wrap,
        "the fourth wrapper is entered"
    );
    assert_eq!(
        out_spent(&wrap, 3, 0, 0),
        ["sudo", "nice", "x", "-p[redacted]"],
        "the fifth wrapper hits the cap"
    );
    let leftover = ["watch", "x -pS3cret"];
    assert_eq!(out_spent(&leftover, 0, 0, 0), leftover);
    assert_eq!(
        out_spent(&leftover, 0, 0, 1),
        leftover,
        "the second rescan is entered"
    );
    assert_eq!(out_spent(&leftover, 0, 0, 2), ["watch", "x -p[redacted]"]);
    // The cap applies to the over-deep string only: its sibling is untouched.
    let mixed = ["sh", "-c", "x -pS3cret", "ssh", "-p", "22"];
    let got = out_spent(&mixed, 0, 3, 0);
    assert_eq!(&got[..3], ["sh", "-c", "x -p[redacted]"]);
    assert_eq!(&got[3..], ["ssh", "-p", "22"]);
}

#[test]
fn real_nesting_never_leaks_a_table_secret() {
    // Quote-in-quote nesting down to the cap and beyond: the real shapes.
    let mut cmd = "mysql -pS3cret".to_string();
    for level in 1..=6 {
        let got = out(&["sh", "-c", &cmd]).join(" ");
        assert!(!got.contains(CANARY), "level {level}: {got}");
        cmd = format!("sh -c {}", sh_quote(&cmd));
    }
    let deep = (0..5).fold("true".to_string(), |t, _| format!("sh -c {}", sh_quote(&t)));
    let r = out(&["ssh", "-p", "22", "h", &deep, "mysql", "-pS3cret"]);
    assert_eq!(&r[..3], ["ssh", "-p", "22"]);
    assert!(!r.join(" ").contains(CANARY));
    must_hide(&[
        &["watch", "watch curl -u me:S3cret x"],
        &["watch", "watch watch curl -u me:S3cret x"],
        &["watch", "watch 'watch \"mysql -pS3cret\"'"],
    ]);
}

#[test]
fn control_whitespace_runs_become_one_space() {
    assert_eq!(out(&["a\n\n\tb"]), ["a b"]);
    assert_eq!(out(&["x", "a\r\nb\u{b}\u{c}c"]), ["x", "a b c"]);
    // A command string keeps one space per character.
    assert_eq!(out(&["sh", "-c", "cd /x\n\nls"]), ["sh", "-c", "cd /x  ls"]);
    // Hazard characters never glue words: the newline stays a separator.
    must_hide(&[&["sh", "-c", "cd /tmp\ncurl -u me:S3cret https://x"]]);
    // A hazard inside a name is removed so the rule sees the real name.
    must_hide(&[&["app", "--pass\u{200b}word=S3cret"]]);
}

#[test]
fn a_cut_token_is_hidden_whole() {
    // One token that runs across the 16 KiB cut: its head may start a secret.
    let long = "a".repeat(MAX_INPUT_BYTES_PER_ARG + 100);
    let r = run(&["echo", &long, "ok"]);
    assert_eq!(r.args, ["echo", "[redacted: cut]…", "ok"]);
    assert!(r.args_truncated);
    let straddle = format!("pre {}", CANARY.repeat(MAX_INPUT_BYTES_PER_ARG / 4));
    let r = run(&[&straddle]);
    assert_eq!(r.args, ["pre [redacted: cut]…"]);
    // A cut that falls between words hides nothing.
    let between = format!("{}  tail", "ab ".repeat(MAX_INPUT_BYTES_PER_ARG / 3));
    assert!(!run(&[&between]).args[0].contains("[redacted"));
}

#[test]
fn output_bounds() {
    let many: Vec<String> = (0..MAX_ARGS + 6).map(|i| format!("a{i}")).collect();
    let r = redact_argv(&many, HOME);
    assert_eq!((r.args.len(), r.args_omitted), (MAX_ARGS, 6));

    let long = "x".repeat(MAX_ARG_CHARS * 2);
    let r = run(&["echo", &long]);
    assert!(r.args_truncated);
    assert_eq!(r.args[1].chars().count(), MAX_ARG_CHARS);
    assert!(r.args[1].ends_with('…'));

    let each = "y".repeat(MAX_ARG_CHARS - 1);
    let many: Vec<String> = (0..16).map(|_| each.clone()).collect();
    let r = redact_argv(&many, HOME);
    let total: usize = r.args.iter().map(|a| a.chars().count()).sum();
    assert!(total <= MAX_TOTAL_CHARS);
    assert_eq!(r.args.len() + r.args_omitted, 16);
    assert!(r.args_omitted > 0);
}

#[test]
fn home_paths_in_arguments() {
    assert_eq!(
        out(&["cat", "/home/me/a", "/home/bob/b"]),
        ["cat", "~/a", "/home/[user]/b"]
    );
}

#[test]
fn argv_with_no_words_is_fine() {
    assert_eq!(out(&[]), Vec::<String>::new());
    assert_eq!(out(&[""]), [""]);
    assert_eq!(out(&["sudo"]), ["sudo"]);
}

/// Shapes the rules do not cover. The test fails when one starts being hidden:
/// move it to a table above in the same change.
const KNOWN_MISSES: &[(&[&str], &str)] = &[
    (&["mysql", "-p", "SECRETSEP"], "SECRETSEP"),
    (&["app", "--pw", "SECRETPW"], "SECRETPW"),
    (&["psql", "postgres://h/db", "SECRETPOS"], "SECRETPOS"),
    // A positional password has no flag to find it by.
    (&["smbclient", "//h/s", "SECRETSMB"], "SECRETSMB"),
    // A quoted flag name and an abbreviated long option are not matched.
    (&["curl", "-'u'", "me:SECRETQ"], "SECRETQ"),
    (&["curl", "--use", "me:SECRETABB"], "SECRETABB"),
    // A separator word between the flag and its value.
    (&["sshpass", "-p", ";", "SECRETSEMI"], "SECRETSEMI"),
    // openssl enc takes the password after `-k`.
    (&["openssl", "enc", "-k", "SECRETK"], "SECRETK"),
    // A password on stdin, in a file, or behind an expansion: no flag, no word.
    (
        &["sh", "-c", "echo SECRETSUDO | sudo -S true"],
        "SECRETSUDO",
    ),
    (&["htpasswd", "-b", "f", "u", "SECRETHT"], "SECRETHT"),
    (&["sh", "-c", "chpasswd <<< 'u:SECRETCH'"], "SECRETCH"),
    (&["sh", "-c", "mysql${IFS}-pSECRETIFS"], "SECRETIFS"),
    // Abbreviated long options are not matched.
    (&["app", "--passw=SECRETPASSW"], "SECRETPASSW"),
    (&["app", "--pas=SECRETPAS"], "SECRETPAS"),
    // Credentials of programs that connect, outside the OD6 table.
    (&["curl", "-x", "u:SECRETPX@proxy:3128", "x"], "SECRETPX"),
    (&["mongosh", "-u", "u", "-p", "SECRETMG"], "SECRETMG"),
    (&["lftp", "-u", "u,SECRETLF", "h"], "SECRETLF"),
    (&["vault", "login", "SECRETVL"], "SECRETVL"),
    (
        &["skopeo", "copy", "--src-creds", "u:SECRETSK", "a", "b"],
        "SECRETSK",
    ),
    (&["redis-cli", "-h", "h", "AUTH", "SECRETRA"], "SECRETRA"),
    // A password inside a statement, or a flag of a program that does not connect.
    (
        &["psql", "-c", "ALTER ROLE u PASSWORD 'SECRETPG'"],
        "SECRETPG",
    ),
    (
        &["mysql", "-e", "CREATE USER u IDENTIFIED BY 'SECRETMY'"],
        "SECRETMY",
    ),
    (&["zip", "-P", "SECRETZIP", "a.zip", "f"], "SECRETZIP"),
    (&["7z", "a", "-pSECRET7Z", "a.7z", "f"], "SECRET7Z"),
    (
        &[
            "nmcli", "dev", "wifi", "connect", "s", "password", "SECRETNM",
        ],
        "SECRETNM",
    ),
    (&["mysqladmin", "password", "SECRETMA"], "SECRETMA"),
    (&["ldappasswd", "-s", "SECRETLP", "uid=u"], "SECRETLP"),
    (
        &["npm", "config", "set", "//r/:_authToken", "SECRETNPM"],
        "SECRETNPM",
    ),
    // A program name held in a shell variable.
    (&["sh", "-c", "m=mysql; $m -pSECRETVAR"], "SECRETVAR"),
    // A line continuation inside a flag name: flags are matched on the raw text.
    (&["sh", "-c", "sshpass -\\\np SECRETLC ssh h"], "SECRETLC"),
    (&["sh", "-c", "app --pass\\\nword SECRETLW"], "SECRETLW"),
    // A JSON body escaped twice inside two double-quoted shell layers.
    (
        &[
            "bash",
            "-lc",
            "bash -lc \"curl -d \\\"{\\\\\\\"password\\\\\\\": \\\\\\\"SECRETJS\\\\\\\"}\\\" x\"",
        ],
        "SECRETJS",
    ),
];

#[test]
fn known_misses_still_miss_so_the_list_cannot_go_stale() {
    let fixed: Vec<_> = KNOWN_MISSES
        .iter()
        .filter(|(argv, canary)| !out(argv).join(" ").contains(canary))
        .map(|(argv, _)| argv)
        .collect();
    assert!(fixed.is_empty(), "now redacted, move them: {fixed:?}");
    eprintln!(
        "redact_argv corpus: {} known misses listed",
        KNOWN_MISSES.len()
    );
}

#[test]
fn a_stray_quote_in_one_element_does_not_swallow_the_others() {
    must_hide(&[
        &["echo", "don't", "--password", "S3cret"],
        &["curl", "\"", "-u", "me:S3cret", "x"],
        &["curl", "it's", "-u", "me:S3cret", "x"],
        &["app", "'", "--token=S3cret", "'"],
    ]);
}

#[test]
fn empty_elements_are_kept_and_harmless() {
    // `--password` with an empty last element once indexed past the text.
    assert_eq!(out(&["--password", ""]), ["--password", ""]);
    assert_eq!(out(&["", "", "--password"]), ["", "", "--password"]);
    assert_eq!(out(&["--token", "", "x"]), ["--token", "", "x"]);
    assert_eq!(out(&["sh", "-c", ""]), ["sh", "-c", ""]);
    assert_eq!(out(&["curl", "-u", ""]), ["curl", "-u", ""]);
    assert_eq!(out(&["mysql", "-p", ""]), ["mysql", "-p", ""]);
}

#[test]
fn a_failed_stage_withholds_the_arguments() {
    let argv: Vec<String> = ["curl", "-u", "me:S3cret"].map(String::from).to_vec();
    let failed = try_redact_argv_with(&argv, HOME, DepthBudget::new(), Some(1));
    assert_eq!(failed.as_ref().err(), Some(&RedactError::StepBudget));
    let r = fail_closed(&argv, failed);
    assert!(r.args.is_empty());
    assert_eq!(r.withheld, ["args:redactionFailed"]);
    assert_eq!(r.args_omitted, 3);
}

#[test]
fn work_is_bounded_by_the_step_counter() {
    // A few adversarial shapes (the full fuzz and property tests are C06-1c).
    for unit in [
        "curl ",
        "sh -c ",
        "sudo ",
        "mysql -p ",
        "'a' ",
        "; ",
        "$( ",
        "env -S ",
        "-/sh ",
        "ssh h ",
        "bash -o ",
    ] {
        let argv = vec![unit.repeat(MAX_INPUT_BYTES_PER_ARG / unit.len()); MAX_ARGS];
        let (r, steps) = try_redact_argv(&argv, HOME).expect("within the work budget");
        let examined = MAX_ARGS * (MAX_INPUT_BYTES_PER_ARG + 1);
        // Well under the limit: the counter sees every loop, so a loop it does
        // not see (or one that is quadratic) cannot hide behind the cap.
        let limit = STEP_LIMIT_BASE + STEP_LIMIT_PER_BYTE * examined;
        assert!(steps * 2 < limit, "{unit:?}: {steps} steps of {limit}");
        assert!(r.args.len() <= MAX_ARGS);
        assert!(r.args.iter().all(|a| a.chars().count() <= MAX_ARG_CHARS));
        assert!(r.args.iter().map(|a| a.chars().count()).sum::<usize>() <= MAX_TOTAL_CHARS);
    }
    let two_mib = "a b ".repeat(2 * 1024 * 1024 / 4);
    let r = run(&[&two_mib]);
    assert!(r.args_truncated && r.args[0].chars().count() <= MAX_ARG_CHARS);
    let many: Vec<String> = (0..100_000).map(|i| format!("--token=v{i}")).collect();
    let r = redact_argv(&many, HOME);
    assert_eq!(
        (r.args.len(), r.args_omitted),
        (MAX_ARGS, 100_000 - MAX_ARGS)
    );
}

#[test]
fn deep_but_legitimate_nesting_stays_well_under_the_budget() {
    // Five wrappers, two nested shell strings and a rescanned element: deep, but
    // under every cap, so the fail-closed path is not the normal one.
    let inner = "ionice -c3 mysql -pS3cret 'a b'";
    let level1 = format!("sh -c {}", sh_quote(inner));
    let level2 = format!("bash -c \"{}\"", level1.replace('"', "\\\""));
    let argv: Vec<String> = ["sudo", "nice", "timeout", "5", "env", "sh", "-c", &level2]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (r, steps) = try_redact_argv(&argv, HOME).expect("within budget");
    assert!(!r.args.join(" ").contains(CANARY));
    let examined: usize = argv.iter().map(String::len).sum::<usize>() + argv.len();
    let limit = STEP_LIMIT_BASE + STEP_LIMIT_PER_BYTE * examined;
    assert!(steps * 2 < limit, "{steps} steps of {limit}");
}

#[test]
fn corpus_coverage_count() {
    // Run the table tests on this thread and count their rows.
    wrappers_reach_the_program_row();
    unlisted_programs_shapes_reach_the_row();
    shell_strings_with_full_option_parsing();
    nested_shells_and_wrappers();
    separators_each_with_a_secret_in_the_second_command();
    separated_values_and_names();
    bodies_lists_and_token_shapes();
    header_rule_is_scoped_across_argv_words();
    generic_dash_p_and_other_uncovered_shapes_survive();
    every_row_fallback_needs_no_table_word_and_no_program();
    real_nesting_never_leaks_a_table_secret();
    control_whitespace_runs_become_one_space();
    a_stray_quote_in_one_element_does_not_swallow_the_others();
    let (hidden, survive) = COVERAGE.with(|c| c.get());
    eprintln!(
        "redact_argv corpus: {hidden} hidden / {survive} survive / {} known misses",
        KNOWN_MISSES.len()
    );
    assert!(hidden >= 150 && survive >= 25, "{hidden} / {survive}");
}
