//! Review round 9 of PR #498: every row here failed before its fix.

use super::argv_tests::run;

const CANARY: &str = "S3cret";

fn leaks(argvs: &[Vec<String>]) -> Vec<String> {
    argvs
        .iter()
        .filter_map(|argv| {
            let strs: Vec<&str> = argv.iter().map(String::as_str).collect();
            let r = run(&strs);
            (r.args.join(" ").contains(CANARY) || r.args.len() != argv.len())
                .then(|| format!("{argv:?}\n   got {:?}", r.args))
        })
        .collect()
}

fn must_hide(rows: &[&[&str]]) {
    let owned: Vec<Vec<String>> = rows
        .iter()
        .map(|r| r.iter().map(|s| s.to_string()).collect())
        .collect();
    let bad = leaks(&owned);
    assert!(bad.is_empty(), "{} leaked:\n{}", bad.len(), bad.join("\n"));
}

/// One command string in every context that carries one.
fn contexts(cmd: &str) -> Vec<Vec<String>> {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect();
    vec![
        v(&["sh", "-c", cmd]),
        v(&["su", "-c", cmd]),
        v(&["ssh", "h", cmd]),
        v(&["watch", cmd]),
    ]
}

fn must_hide_in_contexts(cmds: &[&str]) {
    let all: Vec<Vec<String>> = cmds.iter().flat_map(|c| contexts(c)).collect();
    let bad = leaks(&all);
    assert!(bad.is_empty(), "{} leaked:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn a_line_continuation_is_removed_text() {
    must_hide_in_contexts(&[
        "curl -u \\\n me:S3cret x",
        "curl --user \\\n me:S3cret x",
        "sshpass -p \\\n S3cret ssh h",
        "redis-cli -a \\\n S3cret",
        "ldapsearch -w \\\n S3cret",
        "smbclient -U \\\n me%S3cret //h/s",
        "docker login -p \\\n S3cret",
        "wget --password \\\n S3cret x",
        "app --password \\\n S3cret",
        "app --token \\\n S3cret",
        // Glued: the continuation neither starts nor ends a word.
        "curl -u me:\\\nS3cret x",
        "cu\\\nrl -u me:S3cret x",
        "curl -u \\\r\n me:S3cret x",
        "cu\\\r\nrl -u me:S3cret x",
        "curl -u \"me:\\\nS3cret\" x",
        // A quote that never closes: only the plain readings are left.
        "echo ' curl --user\\\nme:S3cret x",
        "echo ' curl --user=me:\\\nS3cret x",
    ]);
}

#[test]
fn an_ansi_c_string_is_not_decoded_so_its_escapes_are_breaks() {
    must_hide(&[
        &[
            "bash",
            "-c",
            "sh -c $'cd /tmp\\ncurl -u me:S3cret https://x'",
        ],
        &["ssh", "h", "bash -c $'cd /tmp\\nmysql -pS3cret'"],
        &["bash", "-c", "sh -c $'mysql\\t-pS3cret'"],
        &["bash", "-c", "sh -c $'mysql\\x20-pS3cret'"],
        &["bash", "-c", "sh -c $'mysql\\040-pS3cret'"],
        &["bash", "-c", "sh -c $'mysql\\u0020-pS3cret'"],
        &["bash", "-c", "sh -c $'mysql\\cJ-pS3cret'"],
        &["bash", "-c", "sh -c $'mysql\\cI-pS3cret'"],
        &["bash", "-c", "sh -c $'mysql -u root\\n-pS3cret'"],
        &["bash", "-c", "sh -c $'cd /tmp\\rcurl -u me:S3cret x'"],
        // The command string is itself the ANSI-C word.
        &["bash", "-c", "$'cd /tmp\\ncurl -u me:S3cret x'"],
    ]);
}

#[test]
fn ansi_c_escapes_before_multibyte_text_never_split_a_character() {
    for cmd in [
        "sh -c $'x\\\u{e9}\\c\u{e9} y -pS3cret'",
        "sh -c $'\\\u{1f600}\\x\u{e9}'",
    ] {
        let got = run(&["bash", "-c", cmd]).args.join(" ");
        assert!(!got.contains(CANARY), "{got}");
    }
}

#[test]
fn mysql_clusters_stop_only_at_letters_every_program_agrees_take_a_value() {
    must_hide(&[
        &["mysql", "-rpS3cret"],
        &["mysql", "-wpS3cret"],
        &["mysql", "-TpS3cret"],
        &["mysql", "-NrpS3cret"],
        &["mysqldump", "-epS3cret", "db"],
        &["mariadb", "-rpS3cret"],
        &["mysqladmin", "-rpS3cret", "status"],
    ]);
    let kept = run(&["mysql", "-uroot", "-e", "select 1", "db"]).args;
    assert_eq!(kept, ["mysql", "-uroot", "-e", "select 1", "db"]);
}

#[test]
fn the_mysql_family_names_are_all_rows() {
    must_hide(&[
        &["mariadb-dump", "-pS3cret", "db"],
        &["mariadb-admin", "-pS3cret", "status"],
        &["mysqlimport", "-pS3cret", "db", "f"],
        &["mysqlcheck", "-pS3cret", "db"],
        &["mysqlshow", "-pS3cret"],
        &["mysqlsh", "-pS3cret"],
        &["mysqlbinlog", "-pS3cret", "log"],
        &["mariadb-check", "-pS3cret", "db"],
        &["mariadb-show", "-pS3cret"],
        &["mariadb-binlog", "-pS3cret", "log"],
        &["mysqlslap", "-pS3cret"],
        &["mariadb-slap", "-pS3cret"],
        &["mariadb-import", "-pS3cret", "db"],
    ]);
}

#[test]
fn env_split_string_has_its_own_grammar() {
    must_hide(&[
        &["env", "-S", "sshpass -p preS3cret&postS3cret ssh host"],
        &["env", "-S", "mysql -pa;S3cret"],
        &["env", "-S", "mysql -pa|S3cret"],
        &["env", "-S", "sshpass -p", ">S3cret"],
        &["env", "-S", "redis-cli -a >S3cret"],
        &["env", "-S", "mysql ; -pS3cret"],
        &["env", "-S", "redis-cli x ; y -a S3cret"],
        &["env", "-S", "redis-cli x | y -a S3cret"],
        &["env", "-S", "curl --user\\_me:S3cret x"],
        &["env", "--split-string=redis-cli -a >S3cret"],
    ]);
}

#[test]
fn env_split_trailing_words_are_not_scanned_twice() {
    let u = "watch 'sh -c \"curl -u a:b \\\"x y\\\" ; d\"'";
    let mut argv = vec!["env", "-S", u];
    argv.extend(std::iter::repeat_n(u, 16));
    let owned: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
    let r = super::redact_argv(&owned, None);
    assert!(
        r.withheld.is_empty() && r.args.len() == owned.len(),
        "withheld {:?}",
        r.withheld
    );
}

#[test]
fn leftovers_and_fish_attached_strings_drop_redirections() {
    must_hide(&[
        &["watch", "curl -u >out me:S3cret"],
        &["watch", "curl -u 2>/dev/null me:S3cret"],
        &["fish", "--command=sh -c 'curl -u >out me:S3cret'"],
        &[
            "fish",
            "--command=curl -u me:S3cret https://example.test/mysql",
        ],
        &["sh", "-c", "curl -u {fd}>/dev/null me:S3cret"],
        &["sh", "-c", "curl -u {fd}> /dev/null me:S3cret"],
        &["sh", "-c", "redis-cli -a <<- EOF S3cret\nEOF"],
    ]);
}

#[test]
fn a_command_substitution_does_not_end_the_command_around_it() {
    must_hide(&[
        &[
            "sh",
            "-c",
            "curl $(hostname) https://example.test -u user:S3cret",
        ],
        &[
            "sh",
            "-c",
            "curl `hostname` https://example.test -u user:S3cret",
        ],
        &["sh", "-c", "curl $(echo $(id)) -u user:S3cret x"],
        &["sh", "-c", "curl $(cd /; ls) -u user:S3cret x"],
    ]);
}

#[test]
fn an_escaped_gt_before_a_pipe_is_not_a_clobber() {
    must_hide(&[&["sh", "-c", "echo \\>|mysql -pS3cret"]]);
}

#[test]
fn line_breaks_inside_one_plain_element_are_spaces_to_every_rule() {
    must_hide(&[
        &["app", "password=\nS3cret"],
        &["app", "password =\nS3cret"],
        &["app", "Authorization:opaque\nS3cret"],
        &["app", "--auth", "Bearer ", "S3cret"],
    ]);
}

#[test]
fn a_json_string_ending_in_an_escaped_backslash_is_closed() {
    let got = run(&[
        "curl",
        "-d",
        "{\"token\":\"foo\\\\\",\"label\":\"visible\"}",
    ])
    .args;
    assert!(got[2].contains("\"label\":\"visible\""), "{got:?}");
    assert!(!got[2].contains("foo"), "{got:?}");
}
