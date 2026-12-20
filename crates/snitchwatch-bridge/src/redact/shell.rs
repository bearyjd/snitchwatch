//! Stage 3, shell strings: which words are shells, where the command string is
//! in their arguments, the minimal quote-aware command splitter (no expansion)
//! and quote removal for matching program and flag names.

use super::hazards::is_ws;
use std::ops::Range;

/// The last path component (`/usr/bin/mysql` is `mysql`), after dropping the
/// opening punctuation a plain split leaves on a word (`"$(mysql`).
pub(super) fn basename(word: &str) -> &str {
    let w = word.trim_start_matches(['"', '\'', '$', '(', '`', '{', '\\']);
    let w = w.trim_end_matches(['"', '\'', ')', '`', '}', '\\']);
    w.rsplit('/').next().unwrap_or(w)
}

pub(super) fn is_shell(name: &str) -> bool {
    matches!(name, "sh" | "bash" | "dash" | "zsh" | "ksh" | "fish")
}

/// Length of a line continuation at `i` (`\` then LF, or CR LF), else 0. The
/// shell removes it: it neither starts nor ends a word (`me:\<LF>pw` is one word).
pub(crate) fn continuation_len(b: &[u8], i: usize) -> usize {
    if b.get(i) != Some(&b'\\') {
        return 0;
    }
    match (b.get(i + 1), b.get(i + 2)) {
        (Some(b'\n'), _) => 2,
        (Some(b'\r'), Some(b'\n')) => 3,
        _ => 0,
    }
}

/// A `|` that follows an unescaped `>`: the clobber operator `>|`.
pub(crate) fn is_clobber(b: &[u8], i: usize) -> bool {
    if b.get(i) != Some(&b'|') || i == 0 || b[i - 1] != b'>' {
        return false;
    }
    let escapes = b[..i - 1].iter().rev().take_while(|&&c| c == b'\\').count();
    escapes % 2 == 0
}

/// The file descriptor in front of a redirection operator: digits (`2>out`) or
/// a bash variable name in braces (`{fd}>out`).
pub(super) fn is_fd_prefix(w: &[u8]) -> bool {
    w.iter().all(u8::is_ascii_digit)
        || (w.len() > 2
            && w[0] == b'{'
            && w[w.len() - 1] == b'}'
            && w[1..w.len() - 1]
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || *c == b'_'))
}

/// Index (into `args`, the unquoted words after the shell) of the command
/// string, or `None` when the options hold no `c`. `-c` takes no argument of
/// its own (`bash -c -e 'cmd'`), except for `fish`, where it does; `-o`, `-O`,
/// `+o`, `+O` (also a cluster ending in `o` or `O`, `-eo pipefail`),
/// `--rcfile` and `--init-file` take the next word; `--` ends the options.
#[cfg(test)]
pub(super) fn command_string_index(shell: &str, args: &[String]) -> Option<usize> {
    StringIndex::new(args.len()).find(shell == "fish", args, 0)
}

/// What one option word does to the scan.
enum Step {
    /// The scan ends here: the command string index, if any.
    Done(Option<usize>),
    /// Continue at this word, with `-c` seen or not.
    Next(usize, bool),
}

/// [`command_string_index`] for every shell word of one command, memoised: the
/// option run that starts after one shell word is mostly the run that starts
/// after the next (`-/sh -/sh -/sh ...`), so each state `(word, c seen)` is
/// worked out once and the whole command costs linear time, not quadratic.
pub(super) struct StringIndex {
    memo: [Vec<[Option<Option<usize>>; 2]>; 2],
    /// States worked out so far (the work counter).
    pub visited: usize,
}

impl StringIndex {
    pub fn new(len: usize) -> Self {
        Self {
            memo: [vec![[None; 2]; len + 1], vec![[None; 2]; len + 1]],
            visited: 0,
        }
    }

    /// The command string index for a shell whose arguments start at `from`.
    pub fn find(&mut self, fish: bool, args: &[String], from: usize) -> Option<usize> {
        let table = usize::from(fish);
        let mut path: Vec<(usize, bool)> = Vec::new();
        let (mut j, mut has_c) = (from, false);
        let found = loop {
            if let Some(known) = self.memo[table][j.min(args.len())][usize::from(has_c)] {
                break known;
            }
            path.push((j, has_c));
            self.visited += 1;
            match Self::step(fish, args, j, has_c) {
                Step::Done(found) => break found,
                Step::Next(n, c) => (j, has_c) = (n, c),
            }
        };
        for (j, c) in path {
            self.memo[table][j.min(args.len())][usize::from(c)] = Some(found);
        }
        found
    }

    fn step(fish: bool, args: &[String], j: usize, has_c: bool) -> Step {
        let done = |k: usize, c: bool| Step::Done(c.then_some(k).filter(|&k| k < args.len()));
        let Some(w) = args.get(j).map(String::as_str) else {
            return done(j, has_c);
        };
        if w == "--" || w == "-" {
            return done(j + 1, has_c);
        }
        // fish: `--command STRING` is `-c STRING`, `--command=STRING` is attached.
        if fish && w == "--command" {
            return done(j + 1, true);
        }
        if fish && w.starts_with("--command=") {
            return done(j, true);
        }
        if w.starts_with("--") {
            let skip = if matches!(w, "--rcfile" | "--init-file") {
                2
            } else {
                1
            };
            return Step::Next(j + skip, has_c);
        }
        if w.len() > 1 && (w.starts_with('-') || w.starts_with('+')) {
            let cluster = &w[1..];
            let next = j + if cluster.ends_with(['o', 'O']) { 2 } else { 1 };
            if cluster.contains('c') {
                // `fish -c` takes the next word, even one that looks like an
                // option, as the string.
                if fish && cluster.ends_with('c') {
                    return done(next, true);
                }
                return Step::Next(next, true);
            }
            return Step::Next(next, has_c);
        }
        done(j, has_c)
    }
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
#[cfg(test)]
pub(super) fn split_commands(text: &str, r: Range<usize>) -> Commands {
    split_commands_with(text, r, None)
}

/// [`split_commands`], optionally reading the newline after each of `joins` (the
/// element ranges) as a space: the joined words of `ssh HOST WORD...` are
/// separated by the `\n` that joins argv elements, and the remote shell sees a
/// space there. A newline inside an element still ends the command.
pub(super) fn split_commands_with(
    text: &str,
    r: Range<usize>,
    joins: Option<&[Range<usize>]>,
) -> Commands {
    let b = text.as_bytes();
    let n = r.end;
    let mut out = Commands {
        commands: Vec::new(),
        balanced: true,
    };
    let (mut cur, mut start): (Vec<Range<usize>>, Option<usize>) = (Vec::new(), None);
    // Open command substitutions: the words of the command around them, which
    // go on after the closing `)` (`curl $(hostname) -u me:pw`).
    let mut frames: Vec<Frame> = Vec::new();
    let is_join = |at: usize| joins.is_some_and(|j| j.binary_search_by_key(&at, |g| g.end).is_ok());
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
                let len = continuation_len(b, i);
                if len > 0 && i + len <= n && !is_join(i + len - 1) {
                    i += len;
                } else {
                    start.get_or_insert(i);
                    i = (i + 2).min(n);
                }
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
                frames.push(Frame::open(std::mem::take(&mut cur), false));
                i += 2;
            }
            b'`' => {
                end_word(&mut cur, &mut start, i);
                if frames.last().is_some_and(|f| f.tick) {
                    close_frame(&mut frames, &mut out, &mut cur);
                } else {
                    frames.push(Frame::open(std::mem::take(&mut cur), true));
                }
                i += 1;
            }
            b')' if frames.last().is_some_and(|f| !f.tick && f.parens == 0) => {
                end_word(&mut cur, &mut start, i);
                close_frame(&mut frames, &mut out, &mut cur);
                i += 1;
            }
            b'(' | b')' => {
                if let Some(f) = frames.last_mut() {
                    f.parens = if c == b'(' {
                        f.parens + 1
                    } else {
                        f.parens.saturating_sub(1)
                    };
                }
                end_word(&mut cur, &mut start, i);
                end_command(&mut out, &mut cur);
                i += 1;
            }
            b'\n' if is_join(i) => {
                end_word(&mut cur, &mut start, i);
                i += 1;
            }
            // `>|` (clobber) is a redirection, not a pipe.
            b'|' if is_clobber(b, i) => {
                start.get_or_insert(i);
                i += 1;
            }
            // A redirection starts its own word (`curl>out`, `mysql<in`), so the
            // program word in front of it stays a program word. Digits before it
            // are its file descriptor (`2>out`).
            b'<' | b'>' | b'&' if starts_redirect(b, i, start.map(|s| &b[s..i])) => {
                if start.is_some_and(|s| !is_fd_prefix(&b[s..i])) {
                    end_word(&mut cur, &mut start, i);
                }
                start.get_or_insert(i);
                i += 1;
            }
            b'&' if is_redirect_amp(b, i) => {
                start.get_or_insert(i);
                i += 1;
            }
            b'\n' | b';' | b'|' | b'&' => {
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
    // A substitution that never closes: the command around it is complete.
    while let Some(f) = frames.pop() {
        cur = f.outer;
        end_command(&mut out, &mut cur);
    }
    out
}

/// A command substitution that is open: `$(...)` or a backtick pair.
struct Frame {
    outer: Vec<Range<usize>>,
    tick: bool,
    /// `(` seen inside it and not yet closed (a subshell in the substitution).
    parens: usize,
}

impl Frame {
    fn open(outer: Vec<Range<usize>>, tick: bool) -> Self {
        Self {
            outer,
            tick,
            parens: 0,
        }
    }
}

/// The substitution on top ends: its commands are complete, and the words of
/// the command around it continue.
fn close_frame(frames: &mut Vec<Frame>, out: &mut Commands, cur: &mut Vec<Range<usize>>) {
    end_command(out, cur);
    if let Some(f) = frames.pop() {
        *cur = f.outer;
    }
}

/// A `<`, `>` or the `&` of `&>` at `i` that begins a redirection operator, not
/// one that continues it (`>>`, `>&`, `&>`). `word` is the word so far.
pub(super) fn starts_redirect(b: &[u8], i: usize, word: Option<&[u8]>) -> bool {
    if word.is_some_and(|w| matches!(w.last(), Some(b'<' | b'>' | b'&'))) {
        return false;
    }
    match b[i] {
        b'&' => b.get(i + 1) == Some(&b'>'),
        _ => true,
    }
}

/// An `&` that is part of a redirection (`2>&1`, `>&2`, `<&3`, `&>file`,
/// `&>>file`), not a command separator.
pub(super) fn is_redirect_amp(b: &[u8], i: usize) -> bool {
    (i > 0 && matches!(b[i - 1], b'>' | b'<')) || b.get(i + 1) == Some(&b'>')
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
            b'\\' if continuation_len(b, i) > 0 => i += continuation_len(b, i),
            b'\\' if i + 1 < b.len() => {
                out.push(b[i + 1]);
                i += 2;
            }
            b'\'' | b'"' | b'$' if b[i] != b'$' || b.get(i + 1) == Some(&b'\'') => {
                let ansi = b[i] == b'$';
                let (q, mut j) = if ansi { (b'\'', i + 2) } else { (b[i], i + 1) };
                let escapes = q == b'"' || ansi;
                while j < b.len() && b[j] != q {
                    if q == b'"' && continuation_len(b, j) > 0 {
                        j += continuation_len(b, j);
                        continue;
                    }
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

/// Take the redirections out of one command's words: the operator word and,
/// when it has no operand attached (`>`, `2>>`, `<<<`), the word after it. The
/// shell removes them before the program sees its arguments, so a flag value is
/// never one (`curl -u >out me:pw` runs `curl -u me:pw`). A quoted or escaped
/// `>` is an ordinary word. Returns the words that stay and the ones taken out.
pub(super) fn split_redirects(
    text: &str,
    words: &[Range<usize>],
) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let (mut kept, mut redirects) = (Vec::with_capacity(words.len()), Vec::new());
    let mut operand_next = false;
    for w in words {
        if std::mem::take(&mut operand_next) {
            redirects.push(w.clone());
            continue;
        }
        match redirect_operand_missing(&text[w.clone()]) {
            Some(missing) => {
                operand_next = missing;
                redirects.push(w.clone());
            }
            None => kept.push(w.clone()),
        }
    }
    (kept, redirects)
}

/// `Some(true)` for a redirection operator alone (the operand is the next word),
/// `Some(false)` for one with its operand attached, `None` for any other word.
fn redirect_operand_missing(word: &str) -> Option<bool> {
    let mut w = word.trim_start_matches(|c: char| c.is_ascii_digit());
    if let Some(close) = w.find('}').filter(|_| w.starts_with('{')) {
        if is_fd_prefix(&w.as_bytes()[..=close]) {
            w = &w[close + 1..];
        }
    }
    if !(w.starts_with(['<', '>']) || w.starts_with("&>")) {
        return None;
    }
    // `<<-` is the whole operator: its delimiter is the next word.
    if w == "<<-" {
        return Some(true);
    }
    let rest = w.trim_start_matches(['<', '>', '&', '|']);
    Some(rest.is_empty())
}
