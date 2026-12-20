//! Word splitters over the hazard-stripped text. Both return byte ranges into
//! the text, with the quote characters kept inside the word.

use super::hazards::is_ws;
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

/// Split on space and control whitespace only, ignoring quotes entirely.
pub fn plain_split(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut words = Vec::new();
    let mut start: Option<usize> = None;
    for (i, &b) in bytes.iter().enumerate() {
        if is_ws(b) {
            if let Some(s) = start.take() {
                words.push(s..i);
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
        // (`curl>out`), after its file descriptor digits (`2>out`).
        let clobber = b == b'|' && i > 0 && bytes[i - 1] == b'>';
        if matches!(b, b'<' | b'>' | b'&') && starts_redirect(bytes, i, start.map(|s| &bytes[s..i]))
        {
            if let Some(s) = start.filter(|&s| !bytes[s..i].iter().all(u8::is_ascii_digit)) {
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
