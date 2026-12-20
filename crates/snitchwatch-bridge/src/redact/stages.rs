//! Per-word rules: stage 4 (URL credentials, query values), stage 5 (flag
//! values, separated form), stage 7 (assignments, option lists, pairs) and the
//! form-body part of stage 8. Each works on a word's range of the canonical
//! text and reports spans; nothing is rewritten here.

use super::brackets::{self, is_pct_name_byte};
use super::hazards::is_ws;
use super::headers::{extend_scheme_in, is_name_byte, quoted_end, quoted_end_in_line};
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
            separated_flag(s, &inner, next)?;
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
    while i + 2 <= r.end {
        let rest = &b[i..r.end];
        // `://`, or `:\/\/` as JSON writes it.
        let sep = if rest.starts_with(b"://") {
            3
        } else if rest.starts_with(b":\\/\\/") {
            5
        } else {
            0
        };
        let scheme = sep > 0
            && i > r.start
            && (b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b'+' | b'-' | b'.'));
        // A scheme-relative `//user:pass@host` at the start of a word, of a
        // value, or after an opening or list delimiter.
        let relative = rest.starts_with(b"//")
            && (i == r.start
                || matches!(
                    b[i - 1],
                    b'=' | b'\'' | b'"' | b'(' | b'[' | b'{' | b'<' | b',' | b';' | b'|' | b'&'
                ));
        let auth = if scheme {
            i + sep
        } else if relative {
            i + 2
        } else {
            i += 1;
            continue;
        };
        let mut full_end = auth;
        while full_end < r.end && !is_authority_end(b, full_end) {
            full_end += 1;
        }
        s.tick(full_end - auth)?;
        // Another `scheme://` inside the run starts another URL (a list of
        // endpoints): this authority ends where its scheme starts.
        let mut end = scheme_start_in(b, auth, full_end).unwrap_or(full_end);
        if let Some(at) = b[auth..end].iter().rposition(|&c| c == b'@') {
            s.secret(auth, auth + at);
        } else if let Some(at) =
            word_at.filter(|&at| at > full_end && has_password_colon(b, auth, end))
        {
            // `user:p/ss@host`: the password holds an unescaped `/`, `?` or
            // `#`. Hide through the last `@` of the word (over-hiding is
            // preferred); `https://example.org/a@b` has no `:`, so it stays.
            s.secret(auth, at);
            end = at;
        }
        i = end.max(auth);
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

/// Does the authority end at `b[e]`? At `/`, `?`, `#`, a quote, whitespace, or
/// the `\` of a JSON-escaped `\/`.
fn is_authority_end(b: &[u8], e: usize) -> bool {
    matches!(b[e], b'/' | b'?' | b'#' | b'"')
        || is_ws(b[e])
        || (b[e] == b'\\' && b.get(e + 1) == Some(&b'/'))
}

/// Where a second `scheme://` starts inside the authority run `b[auth..end]`.
/// The run stops at the first `/`, so the separator can only sit at its very
/// end: the scheme is the letters, digits, `+`, `-` and `.` before the colon.
fn scheme_start_in(b: &[u8], auth: usize, end: usize) -> Option<usize> {
    let sep_follows = b[end..].starts_with(b"//") || b[end..].starts_with(b"\\/\\/");
    if end <= auth || b[end - 1] != b':' || !sep_follows {
        return None;
    }
    let colon = end - 1;
    let mut start = colon;
    while start > auth
        && (b[start - 1].is_ascii_alphanumeric() || matches!(b[start - 1], b'+' | b'-' | b'.'))
    {
        start -= 1;
    }
    // A scheme starts with a letter.
    while start < colon && !b[start].is_ascii_alphabetic() {
        start += 1;
    }
    (start < colon).then_some(start)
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

/// Bytes that wrap a word when an argv is written out as a list or a call:
/// brackets, braces, parentheses, commas, quotes and the backslash of an
/// escaped quote.
fn is_wrapper(c: char) -> bool {
    matches!(
        c,
        '[' | ']' | '(' | ')' | '{' | '}' | ',' | '\\' | '\'' | '"'
    )
}

/// Stage 5, separated form: `--name value` and `-name value` (a dash and two or
/// more name characters) hide the next word whole, quotes included. The flag
/// may be wrapped (`["--password", "x"]`, `cmd=[--token x]`) and so may the
/// value; the closing wrappers of the value stay.
fn separated_flag(
    s: &mut Scan,
    flag: &Range<usize>,
    next: &Range<usize>,
) -> Result<(), RedactError> {
    let t = s.text[flag.clone()].trim_matches(is_wrapper);
    // The flag is the run of name bytes at the end of the word: `cmd=[--token`.
    let from = t
        .char_indices()
        .rev()
        .find(|&(_, c)| !(c.is_ascii() && is_name_byte(c as u8)))
        .map_or(0, |(p, c)| p + c.len_utf8());
    let name = &t[from..];
    if name.starts_with('-') && name.len() > 2 && is_sensitive_name(name) {
        let value = &s.text[next.clone()];
        let b = s.bytes;
        // An empty argv element is an empty range, possibly at the very end.
        let hide_to = if matches!(b.get(next.start), Some(b'\'' | b'"')) {
            // A quoted value is hidden whole, whatever follows its quote, and
            // through its closing quote even when the word split cut it short
            // (`["--password","blue moon"]` splits on the comma and the space).
            let close = quoted_end_in_line(b, next.start);
            // `--auth "Bearer" tok`: the quoted word is only a scheme.
            extend_scheme_in(s, next.start, next.end.max(close))
        } else {
            // Closing wrappers stay visible (`hunter2)`, `hunter2]`).
            let trail = value.len() - value.trim_end_matches(is_wrapper).len();
            let end = if trail >= value.len() {
                next.end
            } else {
                next.end - trail
            };
            // `--auth Bearer tok`: the credential is the word after the scheme.
            extend_scheme_in(s, next.start, end)
        };
        s.tick(hide_to - next.start)?;
        s.secret(next.start, hide_to);
    }
    Ok(())
}

/// Words split on whitespace and on `,`, for the separated flag only: a list
/// written without spaces (`["--password","x"]`) puts the flag and its value in
/// one plain word.
pub(super) fn scan_listed_flags(s: &mut Scan, parts: &[Range<usize>]) -> Result<(), RedactError> {
    let text = s.text;
    // One argument at a time: a comma in one must not pair a flag with the
    // first word of another (an empty value is no word at all).
    for part in parts {
        if !text[part.clone()].contains(',') {
            continue;
        }
        s.tick(part.len())?;
        let mut words = Vec::new();
        let mut start: Option<usize> = None;
        for (i, &c) in text.as_bytes()[part.clone()].iter().enumerate() {
            let i = part.start + i;
            if is_ws(c) || c == b',' {
                if let Some(st) = start.take() {
                    words.push(st..i);
                }
            } else {
                start.get_or_insert(i);
            }
        }
        if let Some(st) = start {
            words.push(st..part.end);
        }
        for pair in words.windows(2) {
            separated_flag(s, &pair[0], &pair[1])?;
        }
    }
    Ok(())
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
        // `password[]=x`, `user[password]=x`: the name, or any `[...]` group
        // after it, may be the sensitive one.
        let name_end = j;
        let j = brackets::forward(s, j, r.end)?;
        if j < r.end
            && b[j] == b'='
            && (is_sensitive_encoded(&s.text[i..name_end])
                || brackets::groups_sensitive(s.text, name_end, j))
        {
            let flag = b[i] == b'-';
            // `name=>value` (Ruby, Perl, PHP) is one separator.
            let v = if b.get(j + 1) == Some(&b'>') && j + 1 < r.end {
                j + 2
            } else {
                j + 1
            };
            let mut end = value_end(b, v, r.end, form && !flag, list && !flag, flag);
            // `Authorization=Bearer tok`: the value ended at the scheme word.
            if end == r.end {
                end = extend_scheme_in(s, v, end);
            }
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

/// End of the value that starts at `v`. A quoted value runs to its closing
/// quote (a backslash escapes the next byte). An unquoted value of a flag
/// (`--password=a;b`) runs to the end of the word; any other runs to
/// whitespace or `;` (also `&` in a form body, `,` in a `-o` list).
pub(super) fn value_end(
    b: &[u8],
    v: usize,
    end: usize,
    form: bool,
    list: bool,
    flag: bool,
) -> usize {
    if v >= end {
        return v;
    }
    // An attached flag value is the whole word: `--password="a b"tail`.
    if flag {
        return end;
    }
    // An ODBC braced value (`PWD={a;b}`) runs to its closing brace.
    // A doubled `}}` is an escaped brace, not the end.
    if b[v] == b'{' {
        let mut j = v + 1;
        while j < end {
            if b[j] == b'}' {
                if j + 1 < end && b[j + 1] == b'}' {
                    j += 2;
                    continue;
                }
                return j + 1;
            }
            j += 1;
        }
        return end;
    }
    // Quoted runs, escapes and plain bytes can follow each other
    // (`'blue'violet`, `my\ secret`): the value ends at whitespace or `;`
    // outside all of them.
    let mut j = v;
    while j < end {
        match b[j] {
            b'\\' => j = (j + 2).min(end),
            b'\'' | b'"' => {
                j = quoted_end(b, j, end);
                // A closing quote followed by a delimiter ends the value
                // (`{password: "x", a: 1}`).
                if b.get(j)
                    .is_some_and(|c| matches!(c, b',' | b'}' | b']' | b')'))
                {
                    break;
                }
            }
            c if is_ws(c) || c == b';' || (form && c == b'&') || (list && c == b',') => break,
            _ => j += 1,
        }
    }
    j
}
