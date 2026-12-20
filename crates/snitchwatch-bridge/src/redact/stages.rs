//! Per-word rules: stage 4 (URL credentials, query values), stage 5 (flag
//! values, separated form), stage 7 (assignments, option lists, pairs) and the
//! form-body part of stage 8. Each works on a word's range of the canonical
//! text and reports spans; nothing is rewritten here.

use super::hazards::is_ws;
use super::headers::{is_name_byte, quoted_end};
use super::names::{is_sensitive_encoded, is_sensitive_name};
use super::spans::Scan;
use super::split::inner_range;
use super::RedactError;
use std::ops::Range;

/// Run every per-word rule over `words`.
pub(super) fn scan_words(s: &mut Scan, words: &[Range<usize>]) -> Result<(), RedactError> {
    let mut prev: Option<Range<usize>> = None;
    for (i, word) in words.iter().enumerate() {
        let inner = inner_range(s.text, word.clone());
        s.tick(inner.len() + 1)?;
        let prev_text = prev.as_ref().map(|p| &s.text[p.clone()]);
        let list_mode = matches!(prev_text, Some("-o" | "--options" | "--opt"));
        url_rules(s, &inner)?;
        assignments(s, &inner, list_mode)?;
        if let Some(next) = words.get(i + 1) {
            separated_flag(s, &inner, next);
        }
        prev = Some(inner);
    }
    Ok(())
}

/// Stage 4: the userinfo of `scheme://user[:pass]@host` and the values of
/// sensitive query (or fragment) parameters.
fn url_rules(s: &mut Scan, r: &Range<usize>) -> Result<(), RedactError> {
    let b = s.bytes;
    let mut i = r.start;
    while i + 3 <= r.end {
        let scheme_before = i > r.start
            && (b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b'+' | b'-' | b'.'));
        if &b[i..i + 3] != b"://" || !scheme_before {
            i += 1;
            continue;
        }
        let auth = i + 3;
        let mut end = auth;
        while end < r.end && !matches!(b[end], b'/' | b'?' | b'#' | b'"') && !is_ws(b[end]) {
            end += 1;
        }
        s.tick(end - auth)?;
        if let Some(at) = b[auth..end].iter().rposition(|&c| c == b'@') {
            s.secret(auth, auth + at);
        }
        i = end.max(i + 3);
    }
    let Some(q) = b[r.clone()].iter().position(|&c| c == b'?' || c == b'#') else {
        return Ok(());
    };
    let mut seg = r.start + q + 1;
    while seg <= r.end {
        let mut end = seg;
        while end < r.end && !matches!(b[end], b'&' | b';' | b'#') {
            end += 1;
        }
        s.tick(end - seg + 1)?;
        let name_len = b[seg..end]
            .iter()
            .take_while(|&&c| is_pct_name_byte(c))
            .count();
        if name_len > 0
            && seg + name_len < end
            && b[seg + name_len] == b'='
            && is_sensitive_encoded(&s.text[seg..seg + name_len])
        {
            s.secret(seg + name_len + 1, end);
        }
        seg = end + 1;
    }
    Ok(())
}

/// Stage 5, separated form: `--name value` and `-name value` (a dash and two or
/// more name characters) hide the next word whole, quotes included.
fn separated_flag(s: &mut Scan, flag: &Range<usize>, next: &Range<usize>) {
    // In the plain split a quote can stay attached to the flag word.
    let t = s.text[flag.clone()].trim_matches(['\'', '"']);
    if t.starts_with('-') && t.len() > 2 && t.bytes().all(is_name_byte) && is_sensitive_name(t) {
        s.secret(next.start, next.end);
    }
}

/// Stage 7 and the form-body rule of stage 8: `name=value` pairs anywhere in a
/// word. A name starts at the word start or after whitespace, `;`, `,`, `&`,
/// `=`, a quote or a bracket. A quoted value runs to its closing quote; an
/// unquoted one to whitespace or `;` (also `&` in a form body, also `,` in a
/// `-o` list). A word holding both `=` and `&` is a form body, which covers
/// every `-d` and `--data*` value that can hold a pair.
fn assignments(s: &mut Scan, r: &Range<usize>, list: bool) -> Result<(), RedactError> {
    let b = s.bytes;
    let slice = &b[r.clone()];
    let form = slice.contains(&b'=') && slice.contains(&b'&');
    let mut i = r.start;
    while i < r.end {
        if !is_pct_name_byte(b[i]) || !name_boundary(b, r.start, i) {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < r.end && is_pct_name_byte(b[j]) {
            j += 1;
        }
        s.tick(j - i)?;
        if j < r.end && b[j] == b'=' && is_sensitive_encoded(&s.text[i..j]) {
            let flag = b[i] == b'-';
            let end = value_end(b, j + 1, r.end, form && !flag, list && !flag, flag);
            s.tick(end - j)?;
            if end > j + 1 {
                s.secret(j + 1, end);
                i = end;
                continue;
            }
        }
        i = j;
    }
    Ok(())
}

fn name_boundary(b: &[u8], start: usize, i: usize) -> bool {
    i == start
        || is_ws(b[i - 1])
        || matches!(
            b[i - 1],
            b';' | b',' | b'&' | b'=' | b'\'' | b'"' | b'(' | b'[' | b'{'
        )
}

/// A name byte, or the `%` of a percent-escape (`%74oken` is `token`).
fn is_pct_name_byte(b: u8) -> bool {
    is_name_byte(b) || b == b'%'
}

/// End of the value that starts at `v`. A quoted value runs to its closing
/// quote (a backslash escapes the next byte). An unquoted value of a flag
/// (`--password=a;b`) runs to the end of the word; any other runs to
/// whitespace or `;` (also `&` in a form body, `,` in a `-o` list).
fn value_end(b: &[u8], v: usize, end: usize, form: bool, list: bool, flag: bool) -> usize {
    if v >= end {
        return v;
    }
    if matches!(b[v], b'\'' | b'"') {
        return quoted_end(b, v, end);
    }
    if flag {
        return end;
    }
    let mut j = v;
    while j < end
        && !is_ws(b[j])
        && b[j] != b';'
        && !(form && b[j] == b'&')
        && !(list && b[j] == b',')
    {
        j += 1;
    }
    j
}
