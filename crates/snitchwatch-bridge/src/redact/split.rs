//! Word splitters over the hazard-stripped text. Both return byte ranges into
//! the text, with the quote characters kept inside the word.

use super::hazards::is_ws;
use super::shell::{continuation_len, is_clobber, is_fd_prefix};
use std::ops::Range;

/// The quote-aware split. It never fails: a quote that is never closed runs to
/// the end of the text and `balanced` is false (issue #485, M2).
#[derive(Debug, PartialEq, Eq)]
pub struct QuoteSplit {
    pub words: Vec<Range<usize>>,
    pub balanced: bool,
}

/// Split on space and control whitespace. Single and double quotes group (a
/// quote in the middle of a word groups too, so `password='a b'` is one word);
/// a backslash escapes the next byte (inside quotes too). No expansion.
pub fn quote_split(text: &str) -> QuoteSplit {
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut words = Vec::new();
    let mut start: Option<usize> = None;
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < n {
        let b = bytes[i];
        match quote {
            Some(q) => {
                // libpq and logfmt write `\'` inside single quotes too, and
                // `quoted_end` honours it: the two must agree on where a value ends.
                if b == b'\\' {
                    i = (i + 2).min(n);
                    continue;
                }
                if b == q {
                    quote = None;
                }
            }
            None if is_ws(b) => {
                if let Some(s) = start.take() {
                    words.push(s..i);
                }
            }
            None => {
                // A line continuation is removed: it starts and ends no word.
                let skip = continuation_len(bytes, i);
                if skip > 0 {
                    i += skip;
                    continue;
                }
                start.get_or_insert(i);
                if b == b'\\' {
                    i = (i + 2).min(n);
                    continue;
                }
                if b == b'\'' || b == b'"' {
                    quote = Some(b);
                }
            }
        }
        i += 1;
    }
    if let Some(s) = start {
        words.push(s..n);
    }
    QuoteSplit {
        words,
        balanced: quote.is_none(),
    }
}

/// Split on space and control whitespace only, ignoring quotes entirely. A line
/// continuation is removed text: it neither starts nor ends a word.
pub fn plain_split(text: &str) -> Vec<Range<usize>> {
    split_ws(text, false)
}

/// [`plain_split`], reading a line continuation as whitespace instead. Both
/// readings are scanned: a continuation can sit between two words or inside one.
pub fn plain_split_spaced(text: &str) -> Vec<Range<usize>> {
    split_ws(text, true)
}

fn split_ws(text: &str, cont_is_space: bool) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut words = Vec::new();
    let mut start: Option<usize> = None;
    let mut i = 0;
    while i < bytes.len() {
        let skip = continuation_len(bytes, i);
        if skip > 0 && !cont_is_space {
            i += skip;
            continue;
        }
        if is_ws(bytes[i]) || skip > 0 {
            if let Some(s) = start.take() {
                words.push(s..i);
            }
        } else {
            start.get_or_insert(i);
        }
        i += skip.max(1);
    }
    if let Some(s) = start {
        words.push(s..bytes.len());
    }
    words
}

/// Split the text of an ANSI-C string (`$'a\nb'`) with every backslash escape
/// (`\n`, `\t`, `\x20`, `\040`, `\u0020`) cut out as a break and the command
/// separators too: the escapes are not decoded, so any of them may be the
/// whitespace or newline between two words. The result is scanned with every row.
pub fn ansi_split(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut words = Vec::new();
    let mut start: Option<usize> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let skip = if b == b'\\' {
            // The escape letter (a whole character), then what it takes: the
            // digits of `\x20`, `\040`, `\u0020`, or the control character of `\cX`.
            let after = &text[i + 1..];
            let letter = after.chars().next().map_or(0, char::len_utf8);
            let tail = &text[(i + 1 + letter).min(text.len())..];
            let taken = match after.as_bytes().first() {
                Some(b'c') => tail.chars().next().map_or(0, char::len_utf8),
                Some(b'x') => tail
                    .bytes()
                    .take(2)
                    .take_while(u8::is_ascii_hexdigit)
                    .count(),
                Some(b'u') => tail
                    .bytes()
                    .take(4)
                    .take_while(u8::is_ascii_hexdigit)
                    .count(),
                Some(b'U') => tail
                    .bytes()
                    .take(8)
                    .take_while(u8::is_ascii_hexdigit)
                    .count(),
                Some(b'0'..=b'7') => tail
                    .bytes()
                    .take(2)
                    .take_while(|d| (b'0'..=b'7').contains(d))
                    .count(),
                _ => 0,
            };
            1 + letter + taken
        } else if is_ws(b) || matches!(b, b';' | b'|' | b'&' | b'(' | b')' | b'`') {
            1
        } else {
            0
        };
        if skip > 0 {
            if let Some(s) = start.take() {
                words.push(s..i);
            }
            i += skip;
        } else {
            start.get_or_insert(i);
            i += 1;
        }
    }
    if let Some(s) = start {
        words.push(s..bytes.len());
    }
    words
}

/// Split an `env -S` string the way GNU `env` does: white space and `\_` end a
/// word, single and double quotes group (a backslash escapes inside them), a
/// backslash escapes the next byte. There are no command separators and no
/// redirections: `a;b`, `c&d` and `>x` are words.
pub fn env_split(text: &str, r: Range<usize>) -> Vec<Range<usize>> {
    let b = text.as_bytes();
    let n = r.end.min(b.len());
    let mut words = Vec::new();
    let mut start: Option<usize> = None;
    let mut i = r.start;
    while i < n {
        match b[i] {
            b'\\' if b.get(i + 1) == Some(&b'_') => {
                if let Some(s) = start.take() {
                    words.push(s..i);
                }
                i += 2;
            }
            b'\\' => {
                start.get_or_insert(i);
                i = (i + 2).min(n);
            }
            q @ (b'\'' | b'"') => {
                start.get_or_insert(i);
                let mut j = i + 1;
                while j < n && b[j] != q {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                i = (j + 1).min(n);
            }
            c if is_ws(c) => {
                if let Some(s) = start.take() {
                    words.push(s..i);
                }
                i += 1;
            }
            _ => {
                start.get_or_insert(i);
                i += 1;
            }
        }
    }
    if let Some(s) = start {
        words.push(s..n);
    }
    words
}

/// [`plain_split`] for a shell command string: the bytes that end a command
/// (`; | & ( ) `` ` ``) are cut out as words of their own, so a separator glued to a
/// word (`don't;curl`, `x&&mysql`, `$(mysql`) cannot hide the program that
/// follows it. A redirection's `&` (`2>&1`, `&>f`) stays inside its word.
pub fn shell_plain_split(text: &str) -> Vec<Range<usize>> {
    use super::shell::{is_redirect_amp, starts_redirect};
    let bytes = text.as_bytes();
    let mut words = Vec::new();
    let mut start: Option<usize> = None;
    for (i, &b) in bytes.iter().enumerate() {
        // `>|` is a redirection. A redirection starts a word of its own
        // (`curl>out`), after its file descriptor (`2>out`, `{fd}>out`).
        let clobber = is_clobber(bytes, i);
        if matches!(b, b'<' | b'>' | b'&') && starts_redirect(bytes, i, start.map(|s| &bytes[s..i]))
        {
            if let Some(s) = start.filter(|&s| !is_fd_prefix(&bytes[s..i])) {
                words.push(s..i);
                start = None;
            }
            start.get_or_insert(i);
            continue;
        }
        let cut = !clobber
            && (matches!(b, b';' | b'|' | b'(' | b')' | b'`')
                || (b == b'&' && !is_redirect_amp(bytes, i)));
        if is_ws(b) || cut {
            if let Some(s) = start.take() {
                words.push(s..i);
            }
            if cut {
                words.push(i..i + 1);
            }
        } else {
            start.get_or_insert(i);
        }
    }
    if let Some(s) = start {
        words.push(s..bytes.len());
    }
    words
}

/// The word without one matching outer quote pair (or just a leading quote
/// that never closes), so a value does not swallow its closing quote.
pub fn inner_range(text: &str, word: Range<usize>) -> Range<usize> {
    let bytes = text.as_bytes();
    let (mut s, mut e) = (word.start, word.end);
    if s < e && matches!(bytes[s], b'\'' | b'"') {
        let q = bytes[s];
        s += 1;
        if e > s && bytes[e - 1] == q {
            e -= 1;
        }
    }
    s..e
}
