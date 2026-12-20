//! Stage 3 walk: shell strings, wrapper command strings, leftover elements with
//! whitespace, the every-row fallback and the nesting caps (`DepthBudget`).
//! Stage 6 rows themselves are in `programs.rs`.

use super::depth::DepthBudget;
use super::hazards::is_ws;
use super::names::is_sensitive_name;
use super::programs::{self, flag_start, header_name_before_colon, is_separator};
use super::shell::{self, basename, split_commands, string_range, unquote};
use super::spans::Scan;
use super::split::{inner_range, plain_split, quote_split};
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

    let mut consumed = vec![false; words.len()];
    // Shell strings, wherever a shell word is.
    for (j, name) in names.iter().enumerate() {
        let shell = basename(name);
        if shell::is_shell(shell) {
            if let Some(k) = shell::command_string_index(shell, &names[j + 1..]) {
                let idx = j + 1 + k;
                if !std::mem::replace(&mut consumed[idx], true) {
                    shell_string(c, string_range(text, words[idx].clone()), budget)?;
                }
            }
        }
    }
    // Wrappers: their options, and the command strings they carry.
    let walk = wrappers::walk(names, budget);
    for cs in &walk.commands {
        if !std::mem::replace(&mut consumed[cs.word], true) {
            let w = &words[cs.word];
            let from = if cs.offset == 0 {
                w.start
            } else {
                (flag_start(text, w) + cs.offset).min(w.end)
            };
            shell_string(c, string_range(text, from..w.end), walk.budget)?;
        }
    }
    // Leftover elements with whitespace are rescanned as an argv.
    for (j, w) in words.iter().enumerate() {
        if !consumed[j] && text.as_bytes()[w.clone()].iter().any(|&b| is_ws(b)) {
            rescan(c, w.clone(), budget)?;
        }
    }
    // Every-row: a cap hit (the over-deep words only), or no table word and no
    // program that can be identified (the first word left starts with `-` or
    // there is none).
    if let Some(at) = walk.cap_hit {
        programs::rows_pass(c.s, &words[at..], &names[at..], true)?;
    } else if mode == Mode::Top && !any_table && !walk.no_program {
        let unidentified = walk
            .program
            .is_none_or(|p| names[p].trim_start_matches(['\'', '"']).starts_with('-'));
        if unidentified {
            programs::rows_pass(c.s, &words[walk.end..], &names[walk.end..], true)?;
        }
    }
    Ok(())
}

fn mark_command(c: &mut Ctx, r: &Range<usize>) {
    let i = c
        .segs
        .partition_point(|s| s.start <= r.start)
        .saturating_sub(1);
    if let Some(flag) = c.cmd_elem.get_mut(i) {
        *flag = true;
    }
}

/// A command string: split into commands, each one argv through stage 3 again.
/// A splitter failure or any quote or backslash adds the plain split, scanned
/// as free text (every row on a failure): the union is hidden (M2).
fn shell_string(c: &mut Ctx, r: Range<usize>, budget: DepthBudget) -> Result<(), RedactError> {
    let Ok(child) = budget.enter_shell() else {
        return free_text(c, r);
    };
    mark_command(c, &r);
    let text = c.s.text;
    c.s.tick(r.len() + 1)?;
    let parsed = split_commands(text, r.clone());
    for cmd in &parsed.commands {
        process_argv(c, cmd, child, Mode::Top)?;
    }
    if !parsed.balanced || has_quote_or_backslash(&text[r.clone()]) {
        let plain = shift(plain_split(&text[r.clone()]), r.start);
        scan_plain(c, &plain, !parsed.balanced)?;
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

/// A cap was hit: the string is scanned as free text with every row and is not
/// parsed any deeper.
fn free_text(c: &mut Ctx, r: Range<usize>) -> Result<(), RedactError> {
    c.s.tick(r.len() + 1)?;
    let text = c.s.text;
    let quoted = shift(quote_split(&text[r.clone()]).words, r.start);
    scan_plain(c, &quoted, true)?;
    if has_quote_or_backslash(&text[r.clone()]) {
        let plain = shift(plain_split(&text[r.clone()]), r.start);
        scan_plain(c, &plain, true)?;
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
                let plain = shift(plain_split(&text[r.clone()]), r.start);
                return scan_plain(c, &plain, false);
            }
            r = inner;
            continue;
        }
        break words;
    };
    process_argv(c, &words, child, Mode::Rescan)?;
    if has_quote_or_backslash(&text[r.clone()]) {
        let plain = shift(plain_split(&text[r.clone()]), r.start);
        scan_plain(c, &plain, false)?;
    }
    Ok(())
}
