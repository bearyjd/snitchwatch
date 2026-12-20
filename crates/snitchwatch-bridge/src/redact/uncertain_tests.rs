//! The fail-closed triggers, one by one (PR #498, round 11). The predicates
//! are checked directly, and each trigger has a row that leaks if the
//! trigger is removed (the precise parser alone does not find the secret).

use super::argv_tests::run;
use super::uncertain::{quotes_uncertain, text_uncertain, word_uncertain, words_in_one_element};

const CANARY: &str = "S3cret";

#[test]
fn text_with_substitution_or_here_doc_is_uncertain() {
    for t in [
        "a $(b) c",
        "a `b` c",
        "<(b)",
        ">(b)",
        "cat <<EOF",
        "${IFS}",
        "$((1+2))",
    ] {
        assert!(text_uncertain(t), "{t:?}");
    }
    for t in ["a b c", "a $b c", "a < b", "a > b", "a (b)", "$", "a<b"] {
        assert!(!text_uncertain(t), "{t:?}");
    }
}

#[test]
fn an_unclosed_quote_is_uncertain_and_a_pair_is_not() {
    for t in ["'", "\"", "it's", "a \"b", "'a' 'b"] {
        assert!(quotes_uncertain(t), "{t:?}");
    }
    for t in ["", "a b", "'a b'", "\"a b\"", "'a'\"b\"", "a\\'b'c'"] {
        assert!(!quotes_uncertain(t), "{t:?}");
    }
}

#[test]
fn words_the_parser_cannot_place_are_uncertain() {
    for w in [
        "eval",
        "/usr/bin/eval",
        "$m",
        "$_x",
        "-esshpass",
        "-ecurl",
        "-e/usr/bin/mysql",
        "-essh",
        "-esudo",
        "--rsh=bash -c x",
        "--command=sh",
        "--opt=ssh host",
        "SHELL=/bin/bash",
    ] {
        assert!(word_uncertain(w), "{w:?}");
    }
    for w in [
        "-bash",
        "-sh",
        "-ssh",
        "-p",
        "-pS3cret",
        "--name=mysql",
        "$1",
        "$",
        "$(x",
        "evaluate",
        "x=y",
        "--name=app",
        "-e",
        "-evil",
        "mysql",
        "bash",
        "-",
    ] {
        assert!(!word_uncertain(w), "{w:?}");
    }
}

#[test]
fn an_element_with_several_words_is_uncertain() {
    assert!(words_in_one_element("a b"));
    assert!(words_in_one_element("a\tb"));
    assert!(!words_in_one_element("ab"));
    assert!(!words_in_one_element(""));
}

/// Rows whose secret only the gate finds: the unknown program has no row of
/// its own, and `-p` is a port to everyone but `sshpass`.
#[test]
fn each_trigger_alone_hides_a_secret_the_parser_does_not_find() {
    let rows: &[(&str, &[&str])] = &[
        ("command substitution", &["app", "$(date)", "-p", CANARY]),
        ("backtick", &["app", "`date`", "-p", CANARY]),
        ("process substitution in", &["app", "<(date)", "-p", CANARY]),
        ("process substitution out", &["app", ">(cat)", "-p", CANARY]),
        ("here-doc", &["app", "<<EOF", "-p", CANARY]),
        ("parameter expansion", &["app", "${X}", "-p", CANARY]),
        ("unclosed quote", &["app", "'", "-p", CANARY]),
        ("eval", &["eval", "-p", CANARY]),
        (
            "a separator glued to an attached flag, in free text",
            &["app", "$(x)", "true;-pS3cret"],
        ),
        ("variable as a word", &["app", "$m", "-p", CANARY]),
        ("glued program", &["app", "-esshpass", "-p", CANARY]),
        ("glued wrapper", &["app", "-esudo", "-p", CANARY]),
        (
            "shell after an equals sign",
            &["app", "--x=bash -c y", "-p", CANARY],
        ),
        (
            "a value option before the flag letter",
            &["sshpass", "-dp", CANARY, "ssh", "h"],
        ),
        (
            "several words in one element",
            &["env", "-S", "docker", "login -u me -p S3cret"],
        ),
    ];
    for (what, argv) in rows {
        let r = run(argv);
        let got = r.args.join(" ");
        assert!(!got.contains(CANARY), "{what}: {argv:?} -> {got:?}");
        assert!(
            r.args.len() == argv.len() && r.withheld.is_empty(),
            "{what}"
        );
    }
}

/// The gate is not a blanket rule: a command with nothing it cannot place
/// keeps a port.
#[test]
fn a_command_with_nothing_uncertain_keeps_its_port() {
    assert_eq!(
        run(&["app", "-p", "8080", "--name=mysql"]).args,
        ["app", "-p", "8080", "--name=mysql"]
    );
    assert_eq!(
        run(&["sh", "-c", "nc -p 8080 host"]).args,
        ["sh", "-c", "nc -p 8080 host"]
    );
}
