//! `redact_argv`: the canary property test (spec test 2) and the fuzz and
//! robustness tests (spec test 3: no panic, a step counter instead of wall
//! time, every cap respected).

use super::argv::{fail_closed, try_redact_argv_with};
use super::argv_tests::HOME;
use super::bounds::{
    MAX_ARGS, MAX_ARG_CHARS, MAX_INPUT_BYTES_PER_ARG, MAX_TOTAL_CHARS, STEP_LIMIT_BASE,
    STEP_LIMIT_PER_BYTE,
};
use super::{redact_argv, try_redact_argv, DepthBudget, RedactError, Redacted};
use proptest::prelude::*;

/// Sensitive positions the rules cover; `{C}` is the canary.
const COVERED: &[&[&str]] = &[
    &["mysql", "-p{C}"],
    &["mysqldump", "-uroot", "-p{C}", "db"],
    &["curl", "-u", "me:{C}", "https://x"],
    &["curl", "--user=me:{C}", "https://x"],
    &["redis-cli", "-a", "{C}"],
    &["sshpass", "-p", "{C}", "ssh", "h"],
    &["ldapsearch", "-w", "{C}"],
    &["docker", "login", "-p", "{C}"],
    &["smbclient", "-U", "me%{C}", "//h/s"],
    &["openssl", "x509", "-passin", "pass:{C}"],
    &["wget", "--password", "{C}", "x"],
    &["app", "--token={C}"],
    &["app", "--password", "{C}"],
    &["app", "API_KEY={C}"],
    &["curl", "-H", "Authorization: Bearer {C}", "x"],
    &["curl", "https://u:{C}@h/x"],
    &["psql", "host=h password={C} dbname=d"],
    &["curl", "-d", "{\"password\":\"{C}\"}", "x"],
    &["curl", "-d", "a=1&secret={C}", "x"],
    &["app", "https://h/?token={C}"],
];

/// Positions the rules do not cover: they must survive unchanged.
const UNCOVERED: &[&[&str]] = &[
    &["app", "--verbose", "/usr/bin/x", "hello"],
    &["ssh", "-p", "22", "host"],
    &["ls", "-p", "/tmp"],
    &["mysql", "-p"],
    &["mysql", "-P", "3306", "-h", "db"],
    &["curl", "-u", "me", "https://x"],
    &["docker", "run", "-p", "80:80", "img"],
    &["scp", "-P", "22", "a", "h:b"],
    &["app", "--keyboard", "--passive", "--author", "me"],
    &["echo", "hello world"],
];

/// Wrapper prefixes that leave the program row reachable.
const PREFIXES: &[&[&str]] = &[
    &[],
    &["sudo"],
    &["sudo", "-u", "root"],
    &["env", "A=b"],
    &["nice", "-n", "5"],
    &["timeout", "5"],
    &["nohup"],
    &["stdbuf", "-oL"],
    &["ionice", "-c3"],
    &["strace", "-f"],
    &["firejail"],
    &["sudo", "env", "A=b", "nice", "-n", "5"],
];

fn quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_/.:=@%+,-".contains(c));
    if plain {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// Place the words in a context: directly, or inside a shell string.
fn wrap(prefix: &[&str], words: &[String], shell: usize) -> Vec<String> {
    let mut argv: Vec<String> = prefix.iter().map(|s| s.to_string()).collect();
    match shell {
        0 => argv.extend(words.iter().cloned()),
        mode => {
            argv.push(if mode == 1 { "sh" } else { "bash" }.into());
            argv.push(if mode == 1 { "-c" } else { "-lc" }.into());
            argv.push(words.iter().map(|w| quote(w)).collect::<Vec<_>>().join(" "));
        }
    }
    argv
}

fn contexts() -> impl Strategy<Value = (usize, usize)> {
    (0..PREFIXES.len(), 0usize..3)
}

proptest! {
    #[test]
    fn a_canary_in_a_covered_position_never_survives(
        t in 0..COVERED.len(),
        (p, shell) in contexts(),
        canary in "[A-Za-z][A-Za-z0-9]{7,15}",
    ) {
        let words: Vec<String> = COVERED[t].iter().map(|w| w.replace("{C}", &canary)).collect();
        let argv = wrap(PREFIXES[p], &words, shell);
        let r = redact_argv(&argv, HOME);
        prop_assert!(!r.args.join("\n").contains(&canary), "{:?} -> {:?}", argv, r.args);
        prop_assert_eq!(r.args.len(), argv.len());
    }

    #[test]
    fn uncovered_positions_survive_unchanged(
        t in 0..UNCOVERED.len(),
        (p, shell) in contexts(),
    ) {
        let words: Vec<String> = UNCOVERED[t].iter().map(|w| w.to_string()).collect();
        let argv = wrap(PREFIXES[p], &words, shell);
        prop_assert_eq!(redact_argv(&argv, HOME).args, argv);
    }
}

/// Pieces that steer the fuzzer through the parsers.
const SOUP: &[&str] = &[
    "sh",
    "bash",
    "fish",
    "-c",
    "-lc",
    "-o",
    "-eo",
    "--",
    "'",
    "\"",
    "\\",
    "$(",
    "$'",
    "`",
    ";",
    "&&",
    "|",
    "(",
    ")",
    "\n",
    "\t",
    " ",
    "mysql",
    "curl",
    "-u",
    "-p",
    "-pX",
    "sudo",
    "ssh",
    "env",
    "-S",
    "su",
    "timeout",
    "xargs",
    "docker",
    "login",
    "Authorization:",
    "password=",
    "x:y",
    "%",
    "--password",
    "ghp_aBcDeFgHiJkLmNoPqRsT",
    "\u{200b}",
    "\u{1b}[",
    "/home/me/a",
    "é",
];

fn soup() -> impl Strategy<Value = String> {
    proptest::collection::vec(proptest::sample::select(SOUP), 0..40).prop_map(|v| v.concat())
}

/// Every cap and the work bound hold for this input.
fn assert_bounded(argv: &[String]) -> Redacted {
    let (r, steps) =
        try_redact_argv(argv, HOME).unwrap_or_else(|e| panic!("{e} for {} arguments", argv.len()));
    let kept = argv.len().min(MAX_ARGS);
    let examined: usize = argv[..kept]
        .iter()
        .map(|a| a.len().min(MAX_INPUT_BYTES_PER_ARG))
        .sum::<usize>()
        + kept;
    assert!(
        steps <= STEP_LIMIT_BASE + STEP_LIMIT_PER_BYTE * examined,
        "{steps} steps for {examined} examined bytes"
    );
    assert!(r.args.len() <= MAX_ARGS);
    assert!(r.args.iter().all(|a| a.chars().count() <= MAX_ARG_CHARS));
    assert!(r.args.iter().map(|a| a.chars().count()).sum::<usize>() <= MAX_TOTAL_CHARS);
    assert_eq!(r.args.len() + r.args_omitted, argv.len());
    assert!(r
        .args
        .iter()
        .all(|a| !a.contains(['\n', '\r', '\t', '\u{200b}', '\u{1b}'])));
    r
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn soup_never_fails_or_exceeds_a_cap(argv in proptest::collection::vec(soup(), 0..8)) {
        assert_bounded(&argv);
    }

    #[test]
    fn arbitrary_text_never_fails_or_exceeds_a_cap(
        argv in proptest::collection::vec(any::<String>(), 0..6),
    ) {
        assert_bounded(&argv);
    }

    #[test]
    fn arbitrary_bytes_never_fail_or_exceed_a_cap(
        raw in proptest::collection::vec(proptest::collection::vec(any::<u8>(), 0..300), 0..6),
    ) {
        let argv: Vec<String> =
            raw.iter().map(|b| String::from_utf8_lossy(b).into_owned()).collect();
        assert_bounded(&argv);
    }
}

#[test]
fn one_two_mib_argument() {
    for unit in [
        "a b ",
        "sh -c '",
        "x=1 mysql -pX ",
        "$(",
        "\\'\"",
        "curl -u a:b; ",
        "'",
    ] {
        let arg = unit.repeat(2 * 1024 * 1024 / unit.len());
        let r = assert_bounded(&[arg]);
        assert!(r.args_truncated, "{unit:?}");
    }
}

#[test]
fn a_hundred_thousand_arguments() {
    let argv: Vec<String> = (0..100_000).map(|i| format!("--token=v{i}")).collect();
    let r = assert_bounded(&argv);
    assert_eq!(
        (r.args.len(), r.args_omitted),
        (MAX_ARGS, 100_000 - MAX_ARGS)
    );
    assert!(r.args.iter().all(|a| a == "--token=[redacted]"));
}

#[test]
fn quadratic_shapes_stay_within_the_step_bound() {
    let unit_args = |unit: &str| vec![unit.repeat(MAX_INPUT_BYTES_PER_ARG / unit.len()); 64];
    for unit in [
        "curl ",
        "sh -c ",
        "sudo ",
        "mysql -p ",
        "'a' ",
        "-u a:b ",
        "; ",
        "$( ",
        "env -S ",
    ] {
        assert_bounded(&unit_args(unit));
    }
    let words: Vec<String> = (0..64).map(|_| "curl".to_string()).collect();
    assert_bounded(&words);
}

#[test]
fn deep_but_legitimate_nesting_stays_well_under_the_budget() {
    // Four wrappers, three shell strings, two rescans: the deepest shape the
    // caps allow without hitting one, so the fail-closed path is not the norm.
    let inner = "ionice -c3 mysql -pS3cret 'a b'";
    let level1 = format!("sh -c {}", quote(inner));
    let level2 = format!("bash -c \"{}\"", level1.replace('"', "\\\""));
    let argv: Vec<String> = ["sudo", "nice", "timeout", "5", "env", "sh", "-c", &level2]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (r, steps) = try_redact_argv(&argv, HOME).expect("within budget");
    assert!(!r.args.join(" ").contains("S3cret"));
    let examined: usize = argv.iter().map(String::len).sum::<usize>() + argv.len();
    let limit = STEP_LIMIT_BASE + STEP_LIMIT_PER_BYTE * examined;
    assert!(steps * 2 < limit, "{steps} steps of {limit}");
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
    // The largest real input still succeeds.
    assert!(redact_argv(&["x".repeat(2 * 1024 * 1024)], HOME)
        .withheld
        .is_empty());
}
