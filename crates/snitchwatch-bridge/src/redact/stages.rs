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
    // The last `@` of the word, for a password that holds `/`, `?` or `#`.
    let word_at = b[r.clone()]
        .iter()
        .rposition(|&c| c == b'@')
        .map(|p| r.start + p);
    s.tick(r.len())?;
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
        } else if let Some(at) = word_at.filter(|&at| at > end && has_password_colon(b, auth, end))
        {
            // `user:p/ss@host`: the password holds an unescaped `/`, `?` or
            // `#`. Hide through the last `@` of the word (over-hiding is
            // preferred); `https://example.org/a@b` has no `:`, so it stays.
            s.secret(auth, at);
            end = at;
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
        // The name is everything before the first `=` (`token[]`, `a%5B0%5D`).
        let name_len = b[seg..end].iter().position(|&c| c == b'=').unwrap_or(0);
        if name_len > 0 && is_sensitive_encoded(&s.text[seg..seg + name_len]) {
            s.secret(seg + name_len + 1, end);
        }
        seg = end + 1;
    }
    Ok(())
}

/// Is there a `user:password` pair (not `host:port`) in `b[auth..end]`? An IPv6
/// host in brackets is skipped first.
fn has_password_colon(b: &[u8], auth: usize, end: usize) -> bool {
    let mut from = auth;
    if b.get(auth) == Some(&b'[') {
        from = b[auth..end]
            .iter()
            .position(|&c| c == b']')
            .map_or(end, |p| auth + p + 1);
    }
    b[from..end]
        .iter()
        .position(|&c| c == b':')
        .is_some_and(|p| !b[from + p + 1..end].iter().all(u8::is_ascii_digit))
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
            // `name=>value` (Ruby, Perl, PHP) is one separator.
            let v = if b.get(j + 1) == Some(&b'>') && j + 1 < r.end {
                j + 2
            } else {
                j + 1
            };
            let end = value_end(b, v, r.end, form && !flag, list && !flag, flag);
            s.tick(end - j)?;
            if end > v {
                s.secret(v, end);
                i = end;
                continue;
            }
        }
        i = j;
    }
    Ok(())
}

fn name_boundary(b: &[u8], start: usize, i: usize) -> bool {
    // Any byte that cannot continue a name starts one (`$password=`,
    // `:password=`, `/password=`): over-hiding is preferred.
    i == start || !is_pct_name_byte(b[i - 1])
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
    // An attached flag value is the whole word: `--password="a b"tail`.
    if flag {
        return end;
    }
    if matches!(b[v], b'\'' | b'"') {
        return quoted_end(b, v, end);
    }
    // An ODBC braced value (`PWD={a;b}`) runs to its closing brace.
    if b[v] == b'{' {
        return b[v..end]
            .iter()
            .position(|&c| c == b'}')
            .map_or(end, |p| v + p + 1);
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
