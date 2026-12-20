//! Stage 3, shell strings: which words are shells, where the command string is
//! in their arguments, the minimal quote-aware command splitter (no expansion)
//! and quote removal for matching program and flag names.

use super::hazards::is_ws;
use std::ops::Range;

/// The last path component (`/usr/bin/mysql` is `mysql`), after dropping the
/// opening punctuation a plain split leaves on a word (`"$(mysql`).
pub(super) fn basename(word: &str) -> &str {
    let w = word.trim_start_matches(['"', '\'', '$', '(', '`', '{', '\\']);
    let w = w.trim_end_matches(['"', '\'', ')', '`', '}']);
    w.rsplit('/').next().unwrap_or(w)
}

pub(super) fn is_shell(name: &str) -> bool {
    matches!(name, "sh" | "bash" | "dash" | "zsh" | "ksh" | "fish")
}

/// Index (into `args`, the unquoted words after the shell) of the command
/// string, or `None` when the options hold no `c`. `-c` takes no argument of
/// its own (`bash -c -e 'cmd'`), except for `fish`, where it does; `-o`, `-O`,
/// `+o`, `+O` (also a cluster ending in `o` or `O`, `-eo pipefail`),
/// `--rcfile` and `--init-file` take the next word; `--` ends the options.
pub(super) fn command_string_index(shell: &str, args: &[String]) -> Option<usize> {
    let fish = shell == "fish";
    let (mut has_c, mut pending, mut j) = (false, false, 0);
    while j < args.len() {
        if pending {
            return Some(j);
        }
        let w = args[j].as_str();
        if w == "--" || w == "-" {
            j += 1;
            break;
        }
        if w.starts_with("--") {
            j += if matches!(w, "--rcfile" | "--init-file") {
                2
            } else {
                1
            };
            continue;
        }
        if w.len() > 1 && (w.starts_with('-') || w.starts_with('+')) {
            let cluster = &w[1..];
            if cluster.contains('c') {
                has_c = true;
                pending = fish && cluster.ends_with('c');
            }
            j += if cluster.ends_with(['o', 'O']) { 2 } else { 1 };
            continue;
        }
        break;
    }
    (has_c || pending).then_some(j).filter(|&k| k < args.len())
}

/// Result of [`split_commands`]: one word list per command, ranges into the
/// text (quote characters stay inside the words).
pub(super) struct Commands {
    pub commands: Vec<Vec<Range<usize>>>,
    pub balanced: bool,
}

/// Split a command string into commands and words. Single quotes, double
/// quotes, `$'...'` and backslash group; nothing is expanded. `; | & && || \n
/// ( ) $(` and a backtick end the command. An unclosed quote runs to the end
/// and `balanced` is false.
pub(super) fn split_commands(text: &str, r: Range<usize>) -> Commands {
    let b = text.as_bytes();
    let n = r.end;
    let mut out = Commands {
        commands: Vec::new(),
        balanced: true,
    };
    let (mut cur, mut start): (Vec<Range<usize>>, Option<usize>) = (Vec::new(), None);
    let mut i = r.start;
    while i < n {
        let c = b[i];
        let end_word = |cur: &mut Vec<Range<usize>>, start: &mut Option<usize>, at: usize| {
            if let Some(s) = start.take() {
                cur.push(s..at);
            }
        };
        match c {
            b'\\' => {
                start.get_or_insert(i);
                i = (i + 2).min(n);
            }
            b'\'' | b'"' | b'$' if c != b'$' || b.get(i + 1) == Some(&b'\'') => {
                start.get_or_insert(i);
                let ansi = c == b'$';
                let (q, mut j) = if ansi { (b'\'', i + 2) } else { (c, i + 1) };
                let escapes = c != b'\'';
                while j < n && b[j] != q {
                    j += if b[j] == b'\\' && escapes { 2 } else { 1 };
                }
                if j >= n {
                    out.balanced = false;
                }
                i = (j + 1).min(n);
            }
            b'$' if b.get(i + 1) == Some(&b'(') => {
                end_word(&mut cur, &mut start, i);
                end_command(&mut out, &mut cur);
                i += 2;
            }
            b'\n' | b';' | b'|' | b'&' | b'(' | b')' | b'`' => {
                end_word(&mut cur, &mut start, i);
                end_command(&mut out, &mut cur);
                i += 1;
            }
            c if is_ws(c) => {
                end_word(&mut cur, &mut start, i);
                i += 1;
            }
            _ => {
                start.get_or_insert(i);
                i += 1;
            }
        }
    }
    if let Some(s) = start {
        cur.push(s..n);
    }
    end_command(&mut out, &mut cur);
    out
}

fn end_command(out: &mut Commands, cur: &mut Vec<Range<usize>>) {
    if !cur.is_empty() {
        out.commands.push(std::mem::take(cur));
    }
}

/// Shell quote removal, no expansion: `'a b'`, `"a b"`, `$'a b'` and a
/// backslash lose their quote characters.
pub(super) fn unquote(raw: &str) -> String {
    let b = raw.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' if i + 1 < b.len() => {
                out.push(b[i + 1]);
                i += 2;
            }
            b'\'' | b'"' | b'$' if b[i] != b'$' || b.get(i + 1) == Some(&b'\'') => {
                let ansi = b[i] == b'$';
                let (q, mut j) = if ansi { (b'\'', i + 2) } else { (b[i], i + 1) };
                let escapes = q == b'"' || ansi;
                while j < b.len() && b[j] != q {
                    if b[j] == b'\\' && escapes && j + 1 < b.len() {
                        j += 1;
                    }
                    out.push(b[j]);
                    j += 1;
                }
                i = j + 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The contents of a word that is exactly one quoted segment (`'a b'`, `"a b"`,
/// `$'a b'`): that is the real command string. Any other word (`'a'\''b'`)
/// is returned whole, quotes included: the splitter then sees what is there.
pub(super) fn string_range(text: &str, w: Range<usize>) -> Range<usize> {
    let b = text.as_bytes();
    let (open, q) = match (b.get(w.start), b.get(w.start + 1)) {
        (Some(b'$'), Some(b'\'')) => (2, b'\''),
        (Some(&c), _) if c == b'\'' || c == b'"' => (1, c),
        _ => return w,
    };
    let mut j = w.start + open;
    while j < w.end && b[j] != q {
        j += if b[j] == b'\\' && q != b'\'' || open == 2 && b[j] == b'\\' {
            2
        } else {
            1
        };
    }
    if j + 1 == w.end {
        w.start + open..j
    } else {
        w
    }
}
