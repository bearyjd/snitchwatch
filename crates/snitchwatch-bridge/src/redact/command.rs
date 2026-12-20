//! Stage 3 walk: shell strings, wrapper command strings, leftover elements with
//! whitespace, the every-row fallback and the nesting caps (`DepthBudget`).
//! Stage 6 rows themselves are in `programs.rs`.

use super::depth::DepthBudget;
use super::hazards::is_ws;
use super::names::is_sensitive_name;
use super::programs::{self, flag_start, header_name_before_colon, is_separator};
use super::shell::{self, basename, split_commands_with, split_redirects, string_range, unquote};
use super::spans::Scan;
use super::split::{
    ansi_split, env_split, inner_range, plain_split, plain_split_spaced, quote_split,
    shell_plain_split,
};
use super::uncertain;
use super::wrappers;
use super::{stages, RedactError};
use std::ops::Range;

/// The scan, the element ranges and which elements hold a command string.
pub(super) struct Ctx<'a, 'b> {
    pub s: &'b mut Scan<'a>,
    pub segs: &'b [Range<usize>],
    pub cmd_elem: Vec<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Top,
    /// A leftover element rescanned as an argv: never the every-row fallback.
    Rescan,
}

/// How a command string is split into words.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Grammar {
    Shell,
    /// The words of `ssh HOST WORD...`: the `\n` that joins argv elements is a space.
    Ssh,
    /// `env -S`: its own splitting, no separators and no redirections.
    Env,
}

fn shift(words: Vec<Range<usize>>, by: usize) -> Vec<Range<usize>> {
    words
        .into_iter()
        .map(|r| r.start + by..r.end + by)
        .collect()
}

fn names_of(s: &mut Scan, words: &[Range<usize>]) -> Result<Vec<String>, RedactError> {
    let mut names = Vec::with_capacity(words.len());
    for w in words {
        s.tick(w.len() + 1)?;
        names.push(unquote(&s.text[w.clone()]));
    }
    Ok(names)
}

fn has_quote_or_backslash(text: &str) -> bool {
    text.bytes().any(|b| matches!(b, b'\'' | b'"' | b'\\'))
}

fn has_escaped_quote(text: &str) -> bool {
    text.contains("\\\"") || text.contains("\\'")
}

/// Stages 3 to 8 on one argv (a word list): the leaf per-word rules, then each
/// separator-free command.
pub(super) fn process_argv(
    c: &mut Ctx,
    words: &[Range<usize>],
    budget: DepthBudget,
    mode: Mode,
) -> Result<(), RedactError> {
    c.s.tick(words.len() + 1)?;
    stages::scan_words(c.s, words)?;
    let names = names_of(c.s, words)?;
    let mut start = 0;
    for j in 0..=words.len() {
        if j == words.len() || is_separator(&c.s.text[words[j].clone()]) {
            if j > start {
                command(c, &words[start..j], &names[start..j], budget, mode)?;
            }
            start = j + 1;
        }
    }
    Ok(())
}

fn command(
    c: &mut Ctx,
    words: &[Range<usize>],
    names: &[String],
    budget: DepthBudget,
    mode: Mode,
) -> Result<(), RedactError> {
    let any_table = programs::rows_pass(c.s, words, names, false)?;
    let text = c.s.text;
    for (w, name) in words.iter().zip(names) {
        if uncertain::word_uncertain(name) {
            c.s.flag_uncertain(w.start);
        }
    }

    // A sensitive header name that ends its element hides the following words
    // of this command (`echo Authorization: Bearer tok`).
    for (j, w) in words.iter().enumerate() {
        if header_name_before_colon(&text[w.clone()]).is_some_and(is_sensitive_name) {
            for n in &words[j + 1..] {
                c.s.secret(n.start, n.end);
            }
            break;
        }
    }

    // Wrappers: their options, and the command strings they carry.
    let walk = wrappers::walk(names, budget);
    // `env NAME=value ...`: a sensitive assignment is one argument, so the whole
    // element is the value, spaces included.
    for &j in &walk.assignments {
        let w = &words[j];
        let sensitive = names[j]
            .split_once('=')
            .is_some_and(|(name, _)| is_sensitive_name(name));
        if let (true, Some(eq)) = (sensitive, text[w.clone()].find('=')) {
            c.s.secret(w.start + eq + 1, w.end);
        }
    }

    let mut consumed = vec![false; words.len()];
    // Shell strings, wherever a shell word is. A shell word further along a
    // wrapper chain recurses with the budget its position has spent.
    let mut index: Option<shell::StringIndex> = None;
    for (j, name) in names.iter().enumerate() {
        let shell = basename(name);
        // A login shell's argv[0] has a leading dash (`su -l u -c CMD`).
        let shell = if j == 0 {
            shell.trim_start_matches('-')
        } else {
            shell
        };
        if shell::is_shell(shell) {
            let index = index.get_or_insert_with(|| shell::StringIndex::new(names.len()));
            let before = index.visited;
            let found = index.find(shell == "fish", names, j + 1);
            c.s.tick(index.visited - before + 1)?;
            if let Some(idx) = found {
                if !std::mem::replace(&mut consumed[idx], true) {
                    let here = walk
                        .entered
                        .iter()
                        .rev()
                        .find(|(at, _)| *at < j)
                        .map_or(budget, |(_, b)| *b);
                    let w = &words[idx];
                    // fish `--command=STRING`: the string starts after the `=`.
                    let attached = shell == "fish"
                        && names[idx].starts_with(ATTACHED_COMMAND)
                        && !idx.checked_sub(1).is_some_and(|p| takes_string(&names[p]));
                    if !attached {
                        shell_string(c, string_range(text, w.clone()), here, Grammar::Shell, &[])?;
                    } else if let Some(from) =
                        attached_start(c, w, &names[idx], ATTACHED_COMMAND.len())?
                    {
                        let r = string_range(text, from..w.end);
                        shell_string(c, r, here, Grammar::Shell, &[])?;
                    } else {
                        mark_command(c, w);
                        free_text(c, w.clone())?;
                    }
                }
            }
        }
    }
    for cs in &walk.commands {
        if !std::mem::replace(&mut consumed[cs.word], true) {
            let w = &words[cs.word];
            // Only the last string takes the trailing words: each one taking
            // them all would be quadratic in the number of strings.
            let env = walk.split.contains(&cs.word);
            let extra = if walk.split.last() == Some(&cs.word) {
                &words[cs.word + 1..]
            } else {
                &[]
            };
            // The trailing words are scanned with the string: not again as leftovers.
            consumed
                .iter_mut()
                .skip(cs.word + 1)
                .take(extra.len())
                .for_each(|done| *done = true);
            let grammar = if env { Grammar::Env } else { Grammar::Shell };
            if cs.offset == 0 {
                shell_string(
                    c,
                    string_range(text, w.clone()),
                    walk.budget,
                    grammar,
                    extra,
                )?;
            } else if let Some(from) = attached_start(c, w, &names[cs.word], cs.offset)? {
                let r = string_range(text, from..w.end);
                shell_string(c, r, walk.budget, grammar, extra)?;
            } else {
                // Quotes before the string move it: the offset is in unquoted
                // text. Scan the whole word with every row instead.
                mark_command(c, w);
                free_text(c, w.clone())?;
            }
        }
    }
    // `ssh HOST WORD WORD...`: the remote shell gets the words joined by spaces.
    if let Some(r) = &walk.remote {
        let joined = words[r.start].start..words[r.end - 1].end;
        for k in r.clone() {
            consumed[k] = true;
        }
        shell_string(c, joined, walk.budget, Grammar::Ssh, &[])?;
    }
    // Leftover elements with whitespace are rescanned as an argv.
    for (j, w) in words.iter().enumerate() {
        if !consumed[j] && text.as_bytes()[w.clone()].iter().any(|&b| is_ws(b)) {
            // Several options in one element after a table program
            // (`env -S mysql '-uroot -pS3cret'`): the row of that program
            // does not reach into the rescan, so fail closed.
            if any_table && uncertain::words_in_one_element(&names[j]) {
                c.s.flag_uncertain(w.start);
            }
            rescan(c, w.clone(), budget)?;
        }
    }
    // Every-row: a cap hit (the over-deep words only), or no table word and no
    // program that can be identified (the first word left starts with `-` or
    // there is none).
    if let Some(at) = walk.cap_hit {
        programs::rows_pass(c.s, &words[at..], &names[at..], true)?;
        // The over-deep string is free text: an element with whitespace holds
        // words of its own (`x -pS3cret`, `cd /;mysql -pS3cret`).
        for w in &words[at..] {
            if text.as_bytes()[w.clone()].iter().any(|&b| is_ws(b)) {
                free_text(c, w.clone())?;
            }
        }
    } else if mode == Mode::Top && !any_table && !walk.no_program {
        let unidentified = walk.program.is_none_or(|p| {
            names[p].trim_start_matches(['\'', '"']).starts_with('-')
                && !(p == 0 && shell::is_shell(basename(&names[p]).trim_start_matches('-')))
        });
        if unidentified {
            programs::rows_pass(c.s, &words[walk.end..], &names[walk.end..], true)?;
        }
    }
    Ok(())
}

/// fish: `--command=STRING`.
const ATTACHED_COMMAND: &str = "--command=";

/// A word that takes the next word as the command string (`-c`, `--command`).
fn takes_string(word: &str) -> bool {
    word == "--command" || (word.starts_with('-') && !word.starts_with("--") && word.ends_with('c'))
}

/// Where an attached command string (`-Scurl ...`, `--command=...`) starts in
/// the raw text. `offset` counts bytes of the unquoted word, so it is trusted
/// only when the raw word, quotes removed, has the same prefix. `None`: a quote
/// or an escape sits in front of the string.
fn attached_start(
    c: &mut Ctx,
    w: &Range<usize>,
    name: &str,
    offset: usize,
) -> Result<Option<usize>, RedactError> {
    c.s.tick(offset + 1)?;
    let fs = flag_start(c.s.text, w);
    let raw = fs
        .checked_add(offset)
        .filter(|&end| end <= w.end)
        .and_then(|end| c.s.text.get(fs..end).map(|raw| (end, raw)));
    Ok(raw
        .filter(|(_, raw)| name.get(..offset) == Some(unquote(raw).as_str()))
        .map(|(end, _)| end))
}

/// Mark every element the range touches (a joined `ssh` command spans several).
fn mark_command(c: &mut Ctx, r: &Range<usize>) {
    let first = c
        .segs
        .partition_point(|s| s.start <= r.start)
        .saturating_sub(1);
    for (i, seg) in c.segs.iter().enumerate().skip(first) {
        if i > first && seg.start >= r.end {
            break;
        }
        if let Some(flag) = c.cmd_elem.get_mut(i) {
            *flag = true;
        }
    }
}

/// A command string: split into commands, each one argv through stage 3 again.
/// Redirections are taken out of each command first (they are not arguments).
/// `extra` are the argv words that follow an `env -S` string: literal arguments
/// of the split string, read with `env`'s own grammar as well as the shell's.
/// A splitter failure or any quote or backslash adds the plain split, scanned
/// as free text (every row on a failure): the union is hidden (M2).
fn shell_string(
    c: &mut Ctx,
    r: Range<usize>,
    budget: DepthBudget,
    grammar: Grammar,
    extra: &[Range<usize>],
) -> Result<(), RedactError> {
    let text = c.s.text;
    c.s.tick(r.len() + 1)?;
    if grammar != Grammar::Env && uncertain::text_uncertain(&text[r.clone()]) {
        // Expansion can determine which program receives even unlabelled
        // arguments. Hide the command range before trying to infer any roles.
        mark_command(c, &r);
        c.s.secret(r.start, r.end);
        return Ok(());
    }
    let Ok(child) = budget.enter_shell() else {
        return free_text(c, r);
    };
    mark_command(c, &r);
    if grammar == Grammar::Env {
        // GNU env splits the string itself: separators and `<` `>` are ordinary
        // characters, and the trailing argv words are literal arguments.
        let mut words = env_split(text, r.clone());
        // A standalone `;` or `|` is a literal argument to env, not a separator.
        words.retain(|w| !is_separator(&text[w.clone()]));
        words.extend_from_slice(extra);
        process_argv(c, &words, child, Mode::Top)?;
    }
    // The shell reading too (union): what a shell would make of the same text.
    let joins = (grammar == Grammar::Ssh).then_some(c.segs);
    let parsed = split_commands_with(text, r.clone(), joins);
    for cmd in &parsed.commands {
        let (kept, redirects) = split_redirects(text, cmd);
        stages::scan_words(c.s, &redirects)?;
        process_argv(c, &kept, child, Mode::Top)?;
    }
    scan_ansi(c, &r, true)?;
    if !parsed.balanced || has_quote_or_backslash(&text[r.clone()]) {
        // Two plain passes, both reported: whitespace only (a value that holds
        // `;` or `&` stays whole), and with the command separators cut out (a
        // `;curl` glued to a word inside two stray apostrophes). An escaped
        // quote (`\"`) means another layer of quoting sits around this string:
        // its words are split one layer too shallow, and the depth caps count
        // one layer too few. Read it as free text, every row.
        let every = !parsed.balanced || has_escaped_quote(&text[r.clone()]);
        scan_whitespace(c, &r, every)?;
        scan_cut(c, &r, every)?;
    }
    Ok(())
}

/// The plain whitespace split of a range, scanned: the line continuations in it
/// both removed and read as whitespace.
fn scan_whitespace(c: &mut Ctx, r: &Range<usize>, every: bool) -> Result<(), RedactError> {
    let text = c.s.text;
    let plain = shift(plain_split(&text[r.clone()]), r.start);
    scan_plain(c, &plain, every)?;
    let t = &text[r.clone()];
    if t.contains("\\\n") || t.contains("\\\r\n") {
        let spaced = shift(plain_split_spaced(t), r.start);
        scan_plain(c, &spaced, every)?;
    }
    Ok(())
}

/// Stages 4, 5, 7, 8, 9 and the table rows over words that were not parsed.
fn scan_plain(c: &mut Ctx, words: &[Range<usize>], every: bool) -> Result<(), RedactError> {
    stages::scan_words(c.s, words)?;
    let names = names_of(c.s, words)?;
    programs::rows_pass(c.s, words, &names, every)?;
    Ok(())
}

/// An ANSI-C string (`$'a\nb'`) is not decoded: its escapes may be the space or
/// newline between two words, or inside one. A command string that is one, or
/// holds one, is scanned once more with every escape cut out and every row on.
fn scan_ansi(c: &mut Ctx, r: &Range<usize>, preceded: bool) -> Result<(), RedactError> {
    let text = c.s.text;
    let opened = preceded && text.as_bytes()[..r.start].ends_with(b"$'");
    if !opened && !text[r.clone()].contains("$'") {
        return Ok(());
    }
    c.s.tick(r.len() + 1)?;
    let words = shift(ansi_split(&text[r.clone()]), r.start);
    scan_plain(c, &words, true)
}

/// Fail closed: from the first place the parser was not certain (see
/// `uncertain.rs`) to the end of the argv, the text is free text with every
/// row. It runs once, over the whole remaining text, never per trigger.
pub(super) fn gate(c: &mut Ctx) -> Result<(), RedactError> {
    let Some(from) = c.s.uncertain_from() else {
        return Ok(());
    };
    let r = from..c.s.text.len();
    free_text(c, r.clone())?;
    scan_cut(c, &r, true)
}

/// A cap was hit: the string is scanned as free text with every row and is not
/// parsed any deeper.
fn free_text(c: &mut Ctx, r: Range<usize>) -> Result<(), RedactError> {
    c.s.tick(r.len() + 1)?;
    let text = c.s.text;
    scan_ansi(c, &r, false)?;
    let quoted = shift(quote_split(&text[r.clone()]).words, r.start);
    scan_plain(c, &quoted, true)?;
    if has_quote_or_backslash(&text[r.clone()]) {
        scan_whitespace(c, &r, true)?;
    }
    Ok(())
}

/// A leftover element with whitespace: split with quotes in mind and rescanned
/// as an argv, using the rescan counter. Never the every-row fallback.
fn rescan(c: &mut Ctx, mut r: Range<usize>, budget: DepthBudget) -> Result<(), RedactError> {
    let Ok(child) = budget.enter_rescan() else {
        return free_text(c, r);
    };
    let text = c.s.text;
    let words = loop {
        c.s.tick(r.len() + 1)?;
        let words = shift(quote_split(&text[r.clone()]).words, r.start);
        if words.len() == 1 && words[0] == r {
            // One quoted word: look inside its quotes, or stop.
            let inner = inner_range(text, r.clone());
            if inner == r || inner.is_empty() {
                // Whitespace only inside quotes in the middle of the word.
                scan_whitespace(c, &r, false)?;
                return scan_cut(c, &r, false);
            }
            r = inner;
            continue;
        }
        break words;
    };
    // A redirection is not an argument here either (`watch 'curl -u >out me:pw'`).
    let (kept, redirects) = split_redirects(text, &words);
    stages::scan_words(c.s, &redirects)?;
    process_argv(c, &kept, child, Mode::Rescan)?;
    if has_quote_or_backslash(&text[r.clone()]) {
        scan_whitespace(c, &r, false)?;
    }
    // A separator glued to a word (`true;mysql -p...`) hides the table word
    // from the split above: cut it out and scan again, still without the
    // every-row fallback.
    scan_cut(c, &r, false)
}

/// The plain split with the command separators cut out, scanned as words.
/// Nothing to cut when the text holds none of those bytes.
fn scan_cut(c: &mut Ctx, r: &Range<usize>, every: bool) -> Result<(), RedactError> {
    let cuts = |b: &u8| matches!(b, b';' | b'|' | b'&' | b'(' | b')' | b'`' | b'<' | b'>');
    if !c.s.text.as_bytes()[r.clone()].iter().any(cuts) {
        return Ok(());
    }
    let cut = shift(shell_plain_split(&c.s.text[r.clone()]), r.start);
    scan_plain(c, &cut, every)
}
