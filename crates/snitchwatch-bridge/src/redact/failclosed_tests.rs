//! Fail-closed corpus (PR #498, review round 11). Every shape that earlier
//! reviews found leaking is a seed; each seed is mutated by the shell shapes
//! the parser cannot model with certainty. The secret must never appear:
//! over-redaction is allowed, under-redaction is not.

use super::argv_tests::run;

const CANARY: &str = "S3cret";

/// Commands with the canary in the position a table row or a rule finds it.
const SEEDS: &[&str] = &[
    "sshpass -p S3cret ssh h",
    "sshpass -pS3cret ssh h",
    "mysql -uroot -pS3cret db",
    "curl -u me:S3cret https://x",
    "curl -H 'Authorization: Bearer S3cret' https://x",
    "redis-cli -a S3cret ping",
    "ldapsearch -w S3cret -x",
    "smbclient //h/s -U me%S3cret",
    "wget --password S3cret https://x",
    "openssl enc -passin pass:S3cret",
    "docker login -u me -p S3cret",
    "app --password=S3cret",
    "env DB_PASSWORD=S3cret app",
    "curl -sSu me:S3cret x",
    "curl -oout -u me:S3cret x",
    "sshpass -vp S3cret ssh h",
    "ldapsearch -xwS3cret",
    "smbclient -NU me%S3cret //h/s",
    "mysql -vpS3cret",
    "redis-cli -ca S3cret",
];

/// Argv shapes built around one command string.
fn shapes(seed: &str) -> Vec<Vec<String>> {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let words: Vec<&str> = seed.split(' ').collect();
    let mut out = vec![
        v(&["sh", "-c", seed]),
        v(&["bash", "-lc", seed]),
        v(&["sh", "-c", &format!("true; {seed}")]),
        v(&["sh", "-c", &format!("{seed} >$(mktemp)")]),
        v(&["sh", "-c", &format!("{seed} 2>$(echo /dev/null)")]),
        v(&["sh", "-c", &format!("echo $(date) && {seed}")]),
        v(&["sh", "-c", &format!("echo `date`; {seed}")]),
        v(&["sh", "-c", &format!("cat <(echo x); {seed}")]),
        v(&["sh", "-c", &format!("({seed}) | tee >(cat)")]),
        v(&["sh", "-c", &format!("{seed} <<EOF\nbody\nEOF")]),
        v(&["sh", "-c", &format!("echo 'unbalanced; {seed}")]),
        v(&["sh", "-c", &format!("echo \"it's\" {seed}")]),
        v(&["sh", "-c", &format!("eval '{seed}'")]),
        v(&["sh", "-c", &format!("sh -c \"{seed}\"")]),
        v(&["sh", "-c", &format!("sudo -u x nice -n 5 {seed}")]),
        v(&["sh", "-c", &format!("sh -c 'sh -c \"sh -c {seed}\"'")]),
        v(&["env", "-S", &format!("{seed};true")]),
        v(&["env", "-S", &format!("sh -c '{seed}'; true")]),
        v(&["env", "-S", &format!("{seed} | cat")]),
        v(&["rsync", &format!("-e{}", words[0]), &words[1..].join(" ")]),
        v(&["su", "-c", seed, "me"]),
        v(&["ssh", "host", seed]),
        v(&["ssh", "host", &format!("true;{seed}")]),
        v(&["ssh", "host", "true", ";", seed]),
        v(&["watch", seed]),
        v(&["watch", "-n", "5", &format!("{seed} $(true)")]),
        v(&["xargs", "-I", "{}", "sh", "-c", seed]),
        v(&["timeout", "5", "sh", "-c", &format!("{seed}; true")]),
        v(&["nice", "-n", "5", "bash", "-c", &format!("{seed}&")]),
        v(&["unknownwrap", "--exec", seed]),
        v(&["unknownwrap", "--exec", &format!("$(true) {seed}")]),
    ];
    for lead in [
        &["strace", "-o", "/tmp/curl"][..],
        &["firejail", "--"],
        &["podman", "exec", "c"],
        &["nsenter", "-t", "1", "--"],
        &["unshare", "-m"],
        &["chroot", "/r"],
        &["distrobox-enter", "--"],
    ] {
        let mut a = v(lead);
        a.extend(words.iter().map(|s| s.to_string()));
        out.push(a);
        let mut b = v(lead);
        b.extend(v(&["sh", "-c", seed]));
        out.push(b);
    }
    out.push(v(&["script", "-c", seed]));
    out.push(v(&["env", "-S", seed]));
    out.push(v(&["env", "-S", words[0], &words[1..].join(" ")]));
    out.push(v(&["sh", "-c", &format!("{seed}\n\nls")]));
    out.push(v(&["sh", "-c", &format!("a=$((1+2)); {seed}")]));
    out.push(v(&["sh", "-c", &format!("{seed} &")]));
    out.push(v(&["sh", "-c", &format!("{{ {seed}; }}")]));
    out.push(v(&["sh", "-c", &format!("if true; then {seed}; fi")]));
    out.push(v(&["sh", "-c", &format!("for i in 1; do {seed}; done")]));
    // The seed as plain argv words, and behind wrappers with separators.
    out.push(words.iter().map(|s| s.to_string()).collect());
    let mut wrapped = v(&["sudo", "-E"]);
    wrapped.extend(words.iter().map(|s| s.to_string()));
    out.push(wrapped);
    let mut split = v(&["true", ";"]);
    split.extend(words.iter().map(|s| s.to_string()));
    out.push(split);
    out
}

#[test]
fn mutated_seeds_never_show_the_secret() {
    let mut leaked = Vec::new();
    let mut total = 0;
    for seed in SEEDS {
        for argv in shapes(seed) {
            total += 1;
            let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
            let r = run(&refs);
            let got = r.args.join(" ");
            // A failed run shows nothing too: it must not count as hiding.
            if got.contains(CANARY) || r.args.len() != argv.len() || !r.withheld.is_empty() {
                leaked.push(format!("{argv:?}\n   got {got:?}"));
            }
        }
    }
    assert!(
        leaked.is_empty(),
        "{} of {total} leaked:\n{}",
        leaked.len(),
        leaked.join("\n")
    );
}

/// The shapes named by review rounds 6 to 10 as leaking, spelled out.
#[test]
fn the_reported_leaking_shapes_stay_hidden() {
    let rows: &[&[&str]] = &[
        &["rsync", "-esshpass", "-p", "S3cret", "src", "h:dst"],
        &["rsync", "-esshpass -p S3cret", "src", "h:dst"],
        &["sh", "-c", "sshpass -p S3cret ssh h >$(mktemp)"],
        &["sh", "-c", "mysql -pS3cret 2>$(echo /dev/null)"],
        &["env", "-S", "curl -u me:S3cret;true", "x"],
        &["env", "-S", "sshpass -p S3cret ssh h;echo", "x"],
        // A program name held in a shell variable.
        &["sh", "-c", "m=mysql; $m -pS3cret"],
    ];
    for argv in rows {
        let r = run(argv);
        let got = r.args.join(" ");
        assert!(!got.contains(CANARY), "{argv:?} -> {got:?}");
        assert!(
            r.args.len() == argv.len() && r.withheld.is_empty(),
            "{argv:?}"
        );
    }
}

/// The gate runs once over the whole remaining text, so input made of
/// triggers (every word fires one) costs a few passes, not one per trigger.
#[test]
fn input_made_of_triggers_stays_within_the_step_budget() {
    use super::try_redact_argv;
    for unit in [
        "$(x) ",
        "`x` ",
        "' ",
        "-esshpass ",
        "$m ",
        "eval ",
        "<<x ",
        "-oumask ",
    ] {
        let one = unit.repeat(16 * 1024 / unit.len());
        let argv = vec![one; 64];
        let (_, steps) = try_redact_argv(&argv, Some("/home/me")).expect("within the budget");
        let examined = 64 * (16 * 1024 + 1);
        let limit = 4096 + 64 * examined;
        // The same margin as `work_is_bounded_by_the_step_counter`; the worst
        // unit here (`$(x) `) costs 0.49 of the limit, 0.34 of it before the gate.
        assert!(steps * 2 < limit, "{unit:?}: {steps} steps of {limit}");
    }
}

#[test]
fn ambiguous_shell_text_is_hidden_with_its_positional_value() {
    let r = run(&["sh", "-c", ">$(printf f) demo:pw", "script-name"]);
    assert_eq!(r.args, ["sh", "-c", "[redacted]", "script-name"]);
    assert!(r.withheld.is_empty());
    assert_eq!(r.redactions, 1);
}

#[test]
fn recognized_expansion_syntax_hides_the_command_range() {
    for command in ["chpasswd <<< 'u:S3cret'", "mysql${IFS}-pS3cret"] {
        assert_eq!(run(&["sh", "-c", command]).args, ["sh", "-c", "[redacted]"]);
    }
    assert_eq!(
        run(&["ssh", "host", "echo", "$(date)"]).args,
        ["ssh", "host", "[redacted]", "[redacted]"],
    );
    assert_eq!(
        run(&["sh", "-c", "printf abc", "script-name"]).args,
        ["sh", "-c", "printf abc", "script-name"],
    );
}
