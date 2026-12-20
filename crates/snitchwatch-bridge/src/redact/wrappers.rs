//! Stage 3, wrappers: the fixed per-wrapper option table, `NAME=value` words and
//! the command strings that `su -c`, `runuser -c`, `ssh HOST STRING...` and
//! `env -S STRING` carry. The walk finds the program the argv really runs.
//!
//! Unknown options are taken as flags without a value. The table is only an
//! accelerator: stage 6 applies from every table word wherever it sits.

use super::depth::DepthBudget;
use super::shell::basename;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plain,
    /// `su`, `runuser`: no program unless `runuser -u USER`.
    Login,
    /// `ssh [options] HOST [COMMAND...]`.
    Ssh,
}

struct Wrapper {
    name: &'static str,
    kind: Kind,
    /// Short options that take a value (attached or the next word).
    short: &'static str,
    /// Long options that take a value (`--opt value`; `--opt=value` is one word).
    long: &'static [&'static str],
    /// Short option and long options whose value is a command string.
    cmd_short: Option<char>,
    cmd_long: &'static [&'static str],
    /// Positional words before the program (`timeout 5s`, `chrt 10`).
    positional: usize,
}

const NONE: &[&str] = &[];
const fn w(
    name: &'static str,
    short: &'static str,
    long: &'static [&'static str],
    positional: usize,
) -> Wrapper {
    Wrapper {
        name,
        kind: Kind::Plain,
        short,
        long,
        cmd_short: None,
        cmd_long: NONE,
        positional,
    }
}

const WRAPPERS: &[Wrapper] = &[
    w(
        "sudo",
        "ugphCDRTUrt",
        &[
            "--user",
            "--group",
            "--host",
            "--prompt",
            "--close-from",
            "--chdir",
            "--chroot",
            "--command-timeout",
            "--other-user",
            "--role",
            "--type",
        ],
        0,
    ),
    w("doas", "uC", NONE, 0),
    Wrapper {
        cmd_short: Some('S'),
        cmd_long: &["--split-string"],
        ..w("env", "uCa", &["--unset", "--chdir", "--argv0"], 0)
    },
    w("nice", "n", &["--adjustment"], 0),
    w("timeout", "ks", &["--kill-after", "--signal"], 1),
    w("flatpak-spawn", "", NONE, 0),
    w("nohup", "", NONE, 0),
    w("setsid", "", NONE, 0),
    w("stdbuf", "ioe", &["--input", "--output", "--error"], 0),
    w(
        "ionice",
        "cnpPu",
        &["--class", "--classdata", "--pid", "--pgid", "--uid"],
        0,
    ),
    w(
        "chrt",
        "",
        &["--sched-runtime", "--sched-deadline", "--sched-period"],
        1,
    ),
    w("taskset", "", NONE, 1),
    w(
        "xargs",
        "aEILnPsd",
        &[
            "--arg-file",
            "--delimiter",
            "--eof",
            "--max-lines",
            "--max-args",
            "--max-procs",
            "--max-chars",
            "--process-slot-var",
        ],
        0,
    ),
    w(
        "systemd-run",
        "puEHM",
        &[
            "--unit",
            "--property",
            "--description",
            "--slice",
            "--setenv",
            "--uid",
            "--gid",
            "--host",
            "--machine",
            "--working-directory",
            "--service-type",
            "--nice",
            "--timer-property",
            "--on-active",
            "--on-boot",
            "--on-startup",
            "--on-unit-active",
            "--on-unit-inactive",
            "--on-calendar",
            "--on-clock-change",
            "--on-timezone-change",
        ],
        0,
    ),
    w("pkexec", "u", &["--user"], 0),
    Wrapper {
        kind: Kind::Login,
        cmd_short: Some('c'),
        cmd_long: &["--command"],
        ..w("su", "sgGw", &["--shell", "--group", "--supp-group"], 0)
    },
    Wrapper {
        kind: Kind::Login,
        cmd_short: Some('c'),
        cmd_long: &["--command"],
        ..w(
            "runuser",
            "ugGs",
            &["--user", "--group", "--supp-group", "--shell"],
            0,
        )
    },
    Wrapper {
        kind: Kind::Ssh,
        ..w("ssh", "BbcDEeFIiJLlmOoPpQRSWw", NONE, 0)
    },
];

pub(super) fn is_wrapper(name: &str) -> bool {
    find(name).is_some()
}

fn find(name: &str) -> Option<&'static Wrapper> {
    WRAPPERS.iter().find(|w| w.name == name)
}

/// A command string found in a wrapper's words: the word index and how many
/// characters of the word come before the string (an attached `-S'cmd'`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CommandString {
    pub word: usize,
    pub offset: usize,
}

/// What the walk over the wrappers found.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Walk {
    /// Index of the program word, when one was found.
    pub program: Option<usize>,
    /// The structure is known and there is no program to find (`su USER`).
    pub no_program: bool,
    /// The wrapper cap was hit at this wrapper word: it and everything after
    /// it is scanned with every row.
    pub cap_hit: Option<usize>,
    pub commands: Vec<CommandString>,
    /// Words of `commands` that `env -S` splits: GNU env puts the arguments
    /// that follow the string after the split words, so `env -S 'curl -u' me:pw`
    /// runs `curl -u me:pw`.
    pub split: Vec<usize>,
    /// `ssh HOST WORD WORD...`: the words after the host (two or more). They are
    /// one command string, joined by spaces, and not words on their own.
    pub remote: Option<std::ops::Range<usize>>,
    /// Each wrapper entered: its word and the budget after it. A shell word
    /// further on recurses with the budget its position has really spent.
    pub entered: Vec<(usize, DepthBudget)>,
    /// `NAME=value` words that came before the program.
    pub assignments: Vec<usize>,
    /// The budget after the wrappers that were entered.
    pub budget: DepthBudget,
    /// Index where the walk stopped: the program word, or the first word after
    /// the last wrapper's options. The every-row fallback starts here, so a
    /// wrapper's own option values (`ssh -p 22`) are never touched by it.
    pub end: usize,
}

/// `NAME=value`: a name of letters, digits and `_` that does not start with a digit.
pub(super) fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(n, _)| {
        n.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// Walk `names` (the unquoted words of one command, with no separator word in
/// it) through the wrappers: skip their options and values, `NAME=value`
/// words and positionals, and report the program word.
pub(super) fn walk(names: &[String], mut budget: DepthBudget) -> Walk {
    let mut out = Walk::default();
    let mut i = 0;
    loop {
        while i < names.len() && is_assignment(&names[i]) {
            out.assignments.push(i);
            i += 1;
        }
        let Some(word) = names.get(i) else { break };
        let Some(wrapper) = find(basename(word)) else {
            out.program = Some(i);
            break;
        };
        match budget.enter_wrapper() {
            Ok(child) => {
                budget = child;
                out.entered.push((i, child));
            }
            Err(_) => {
                out.cap_hit = Some(i);
                break;
            }
        }
        let (next, no_program) = skip_options(wrapper, names, i + 1, &mut out);
        i = next;
        if no_program {
            out.no_program = true;
            break;
        }
    }
    out.budget = budget;
    out.end = i.min(names.len());
    out
}

/// The words after the `ssh` host: one command string when there is one word,
/// a joined one when there are several (the remote shell joins them with
/// spaces). Returns where they start.
fn ssh_remote(names: &[String], from: usize, out: &mut Walk) -> usize {
    let from = from.min(names.len());
    match names.len() - from {
        0 => {}
        1 => out.commands.push(CommandString {
            word: from,
            offset: 0,
        }),
        _ => out.remote = Some(from..names.len()),
    }
    from
}

/// Skip one wrapper's options. Returns the index of the first word after them
/// and whether the wrapper has no program (`su`).
fn skip_options(w: &Wrapper, names: &[String], from: usize, out: &mut Walk) -> (usize, bool) {
    let before = out.commands.len();
    let found = skip_options_inner(w, names, from, out);
    if w.name == "env" {
        let words: Vec<usize> = out.commands[before..].iter().map(|c| c.word).collect();
        out.split.extend(words);
    }
    found
}

fn skip_options_inner(w: &Wrapper, names: &[String], from: usize, out: &mut Walk) -> (usize, bool) {
    let mut j = from;
    let mut user_flag = false;
    while j < names.len() {
        let word = names[j].as_str();
        if word == "--" {
            j += 1;
            // `ssh -- HOST COMMAND...`: the host comes first, as without `--`.
            if w.kind == Kind::Ssh && j < names.len() {
                return (ssh_remote(names, j + 1, out), false);
            }
            break;
        }
        if let Some(long) = word.strip_prefix("--") {
            let (key, attached) = match long.split_once('=') {
                Some((k, _)) => (k, true),
                None => (long, false),
            };
            let key = format!("--{key}");
            user_flag |= key == "--user" && w.kind == Kind::Login;
            if w.cmd_long.contains(&key.as_str()) {
                if attached {
                    let offset = key.len() + 1;
                    out.commands.push(CommandString { word: j, offset });
                    j += 1;
                } else if j + 1 < names.len() {
                    out.commands.push(CommandString {
                        word: j + 1,
                        offset: 0,
                    });
                    j += 2;
                } else {
                    j += 1;
                }
            } else {
                j += if !attached && w.long.contains(&key.as_str()) {
                    2
                } else {
                    1
                };
            }
            continue;
        }
        if word.len() > 1 && word.starts_with('-') && !word.starts_with("-=") {
            // A short cluster: the first option that takes a value ends it. The
            // value is the rest of the word, or the next word when nothing is left.
            let mut step = 1;
            for (k, ch) in word.char_indices().skip(1) {
                let is_cmd = w.cmd_short == Some(ch);
                if is_cmd || w.short.contains(ch) {
                    user_flag |= ch == 'u' && w.kind == Kind::Login;
                    let rest = k + ch.len_utf8();
                    let attached = rest < word.len();
                    if is_cmd {
                        match (attached, j + 1 < names.len()) {
                            (true, _) => out.commands.push(CommandString {
                                word: j,
                                offset: rest,
                            }),
                            (false, true) => out.commands.push(CommandString {
                                word: j + 1,
                                offset: 0,
                            }),
                            _ => {}
                        }
                    }
                    step = if attached { 1 } else { 2 };
                    break;
                }
            }
            j += step;
            continue;
        }
        // The first plain word.
        match w.kind {
            Kind::Login if !user_flag => {
                // `su USER`: the user, then maybe more options.
                j += 1;
                continue;
            }
            Kind::Ssh => return (ssh_remote(names, j + 1, out), false),
            _ => break,
        }
    }
    let program_follows = match w.kind {
        Kind::Login => user_flag,
        _ => true,
    };
    if !program_follows {
        return (j, true);
    }
    (j.saturating_add(w.positional).min(names.len()), false)
}
