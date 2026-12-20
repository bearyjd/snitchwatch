//! Unit tests for the stage 3 pieces: shell option parsing, the command
//! splitter, quote removal and the wrapper walk.

use super::depth::DepthBudget;
use super::shell::{command_string_index, split_commands, string_range, unquote};
use super::wrappers::{walk, CommandString};

fn v(words: &[&str]) -> Vec<String> {
    words.iter().map(|s| s.to_string()).collect()
}

#[test]
fn shell_command_string_position() {
    let idx = |shell: &str, args: &[&str]| command_string_index(shell, &v(args));
    for (shell, args, want) in [
        ("bash", &["-c", "X"][..], Some(1)),
        ("bash", &["-lc", "X"], Some(1)),
        ("sh", &["-ec", "X"], Some(1)),
        // `-c` takes no argument of its own: the first operand is the string.
        ("bash", &["-c", "-e", "X"], Some(2)),
        ("bash", &["-c", "--", "X"], Some(2)),
        ("sh", &["-c", "-e", "X"], Some(2)),
        // `-o`, `-O`, `+o`, `+O`, `--rcfile`, `--init-file` take the next word.
        ("bash", &["-o", "pipefail", "-c", "X"], Some(3)),
        ("bash", &["-O", "extglob", "-c", "X"], Some(3)),
        ("bash", &["+o", "history", "-c", "X"], Some(3)),
        ("bash", &["+O", "extglob", "-c", "X"], Some(3)),
        ("bash", &["--rcfile", "F", "-c", "X"], Some(3)),
        ("bash", &["--init-file", "F", "-c", "X"], Some(3)),
        // A cluster ending in `o` or `O` takes the next word (#485).
        ("bash", &["-eo", "pipefail", "-c", "X"], Some(3)),
        ("bash", &["-eO", "extglob", "-c", "X"], Some(3)),
        ("bash", &["-co", "pipefail", "X"], Some(2)),
        // `fish -c` takes an argument, even one that looks like an option (#485).
        ("fish", &["-c", "-x"], Some(1)),
        ("fish", &["-c", "X"], Some(1)),
        ("fish", &["-ic", "X"], Some(1)),
        ("fish", &["-c"], None),
        // No `c` means no command string; so does a missing operand.
        ("bash", &["script.sh", "-c"], None),
        ("bash", &["-e", "script.sh"], None),
        ("bash", &["-c"], None),
        ("bash", &["--", "-c", "X"], None),
        ("bash", &["--norc", "-c", "X", "a0"], Some(2)),
    ] {
        assert_eq!(idx(shell, args), want, "{shell} {args:?}");
    }
}

fn commands(text: &str) -> (Vec<Vec<&str>>, bool) {
    let c = split_commands(text, 0..text.len());
    let words = c
        .commands
        .iter()
        .map(|cmd| cmd.iter().map(|r| &text[r.clone()]).collect())
        .collect();
    (words, c.balanced)
}

#[test]
fn the_splitter_groups_quotes_and_splits_on_separators() {
    assert_eq!(
        commands("cd /tmp; curl -u 'a b':c && x | y"),
        (
            vec![
                vec!["cd", "/tmp"],
                vec!["curl", "-u", "'a b':c"],
                vec!["x"],
                vec!["y"]
            ],
            true
        )
    );
    assert_eq!(commands("a\nb").0, [vec!["a"], vec!["b"]]);
    assert_eq!(commands("echo $(mysql -pX) `ls`").0.len(), 3);
    assert_eq!(commands("(a)(b)").0, [vec!["a"], vec!["b"]]);
    // A quoted or escaped separator is part of the word.
    assert_eq!(
        commands("a '; b' \"; c\" d\\;e").0,
        [vec!["a", "'; b'", "\"; c\"", "d\\;e"]]
    );
    // ANSI-C quotes keep an escaped quote inside.
    assert_eq!(
        commands("a $'b\\'c; d' e").0,
        [vec!["a", "$'b\\'c; d'", "e"]]
    );
    // An unclosed quote runs to the end and is reported.
    assert_eq!(commands("a 'b c; d"), (vec![vec!["a", "'b c; d"]], false));
    assert_eq!(commands("a \"b"), (vec![vec!["a", "\"b"]], false));
    assert_eq!(commands(""), (vec![], true));
    assert_eq!(commands(";;"), (vec![], true));
}

#[test]
fn quote_removal_and_single_segment_strings() {
    assert_eq!(unquote("'a b'c\"d e\"\\ f"), "a bcd e f");
    assert_eq!(unquote("$'a\\'b'"), "a'b");
    assert_eq!(unquote("a\\"), "a\\");
    let r = |t: &str| {
        let w = string_range(t, 0..t.len());
        t[w].to_string()
    };
    assert_eq!(r("'a b'"), "a b");
    assert_eq!(r("\"a 'b' c\""), "a 'b' c");
    assert_eq!(r("$'a b'"), "a b");
    assert_eq!(r("'a'\\''b'"), "'a'\\''b'");
    assert_eq!(r("plain"), "plain");
}

#[test]
fn the_wrapper_walk_finds_the_program() {
    let go = |words: &[&str]| walk(&v(words), DepthBudget::new());
    let w = go(&[
        "sudo", "-u", "x", "env", "A=b", "nice", "-n", "5", "mysql", "-pX",
    ]);
    assert_eq!((w.program, w.end, w.cap_hit), (Some(8), 8, None));
    let w = go(&["timeout", "-k", "1", "5", "curl"]);
    assert_eq!(w.program, Some(4));
    let w = go(&[
        "ionice", "-c3", "chrt", "10", "taskset", "0x3", "xargs", "-n1", "x",
    ]);
    assert_eq!(w.program, Some(8));
    // The fifth wrapper hits the cap, at its own word.
    let w = go(&["sudo", "sudo", "sudo", "sudo", "sudo", "x"]);
    assert_eq!((w.cap_hit, w.program), (Some(4), None));
    // `su` and `runuser` carry command strings; with `-u` they run a program.
    let w = go(&["su", "-c", "X", "root"]);
    assert!(w.no_program);
    assert_eq!(w.commands, [CommandString { word: 2, offset: 0 }]);
    let w = go(&["su", "-lc", "X"]);
    assert_eq!(w.commands, [CommandString { word: 2, offset: 0 }]);
    let w = go(&["su", "--command=X"]);
    assert_eq!(
        w.commands,
        [CommandString {
            word: 1,
            offset: 10
        }]
    );
    let w = go(&["runuser", "-u", "x", "--", "mysql"]);
    assert_eq!((w.program, w.no_program), (Some(4), false));
    // ssh: options, the host, then one word is a command string, and several
    // are one joined string.
    let w = go(&["ssh", "-p", "22", "-i", "k", "h", "mysql", "-pX"]);
    assert_eq!(w.program, Some(6));
    assert!(w.commands.is_empty());
    assert_eq!(w.remote, Some(6..8));
    let w = go(&["ssh", "--", "h", "mysql", "-pX"]);
    assert_eq!((w.program, w.remote), (Some(3), Some(3..5)));
    let w = go(&["ssh", "h", "mysql -pX"]);
    assert_eq!(w.commands, [CommandString { word: 2, offset: 0 }]);
    assert_eq!(w.remote, None);
    assert_eq!(go(&["ssh", "-p", "22", "h"]).program, None);
    // env -S: separate and attached forms.
    assert_eq!(
        go(&["env", "-S", "X"]).commands,
        [CommandString { word: 2, offset: 0 }]
    );
    assert_eq!(
        go(&["env", "-SX"]).commands,
        [CommandString { word: 1, offset: 2 }]
    );
    assert_eq!(
        go(&["env", "--split-string=X"]).commands,
        [CommandString {
            word: 1,
            offset: 15
        }]
    );
    // `sudo -p` takes a prompt; `ssh -c` a cipher; `taskset -c` is a flag.
    assert_eq!(go(&["sudo", "-p", "prompt", "ls"]).program, Some(3));
    assert!(go(&["ssh", "-c", "aes", "h", "ls"]).commands.len() == 1);
    assert_eq!(go(&["taskset", "-c", "0-3", "ls"]).program, Some(3));
    assert_eq!(go(&["sudo", "--", "-x"]).program, Some(2));
}
