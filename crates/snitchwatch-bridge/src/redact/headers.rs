//! Stage 8, whole-line rules: the header rule, the `"name": value` scanner and
//! the spaced `name = value` rule. All are literal scanners (no regex, no JSON parser), and both look at the
//! text before any split, because their values contain spaces.

use super::brackets;
use super::hazards::is_ws;
use super::names::{is_sensitive_json_key, is_sensitive_name};
use super::programs::is_separator;
use super::spans::Scan;
use super::stages::value_end;
use super::RedactError;

/// A byte that can be part of a name (flag, key, header name).
pub(super) fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

/// A byte of an HTTP field name (RFC 9110 token characters, minus `&` and `'`
/// which also delimit text around a name).
fn is_header_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

/// Header rule: a sensitive name directly before `:` (spaces and tabs may sit
/// between them) hides everything after the colon to the end of the line
/// (scheme word and spaces included), so
/// `Authorization: Basic dXNlcjpTM2NyZXQ=` is hidden whole. The value is never
/// cut at a quote: a quote inside it (`Cookie: a="b"; sid=x`) must not end the
/// hiding early, so a closing quote that ends the line goes too. The
/// sensitive-name rules already cover `Authorization`, `Proxy-Authorization`,
/// `Cookie`, `Set-Cookie` and `X-Api-Key`.
pub(super) fn header_rule(s: &mut Scan) -> Result<(), RedactError> {
    let n = s.bytes.len();
    s.tick(n)?;
    // Colons inside a value that is already hidden are skipped, so a line of
    // `Authorization: ` repeated stays linear.
    let mut skip_until = 0;
    for colon in 0..n {
        if s.bytes[colon] != b':' || colon < skip_until {
            continue;
        }
        let mut name_end = colon;
        while name_end > 0 && matches!(s.bytes[name_end - 1], b' ' | b'\t') {
            name_end -= 1;
        }
        let mut start = name_end;
        while start > 0 && is_header_byte(s.bytes[start - 1]) {
            start -= 1;
        }
        s.tick(colon - start)?;
        if start == name_end || !is_sensitive_name(&s.text[start..name_end]) {
            continue;
        }
        // `scheme://token:pw@host` is URL userinfo (stage 4), not a header.
        if url_userinfo(s, start, colon)? {
            continue;
        }
        let mut value = colon + 1;
        while value < n && matches!(s.bytes[value], b' ' | b'\t') {
            value += 1;
        }
        let mut end = value;
        loop {
            while end < n && !matches!(s.bytes[end], b'\n' | b'\r') {
                end += 1;
            }
            // A line break inside one argv element is a space in the output:
            // the value goes on after it.
            if !s.is_soft_break(end) {
                break;
            }
            end += 1;
        }
        s.tick(end - value)?;
        let end = extend_scheme_in(s, value, end);
        s.secret(value, end);
        skip_until = end;
    }
    Ok(())
}

/// Longest stretch after a colon that is looked through for the `@` of a
/// scheme-relative URL's userinfo.
const MAX_USERINFO_BYTES: usize = 128;

/// Is the sensitive name at `start..colon` the user of a URL: right after
/// `scheme://`, or after a scheme-relative `//` with an `@` in the same word?
fn url_userinfo(s: &mut Scan, start: usize, colon: usize) -> Result<bool, RedactError> {
    let b = s.bytes;
    if start >= 3 && &b[start - 3..start] == b"://" {
        return Ok(true);
    }
    if start < 2 || &b[start - 2..start] != b"//" {
        return Ok(false);
    }
    let word = b[colon + 1..]
        .iter()
        .take(MAX_USERINFO_BYTES)
        .take_while(|&&c| !is_ws(c))
        .count();
    s.tick(word)?;
    Ok(b[colon + 1..colon + 1 + word].contains(&b'@'))
}

/// Literal scanner for `"name": value`, `'name': value` and the escaped form
/// `\"name\":\"v\"` inside a shell string, anywhere in the line. The value is a
/// string, a number, a bare token, or a whole array or object. A key may hold
/// `\uXXXX` escapes.
pub(super) fn json_rule(s: &mut Scan) -> Result<(), RedactError> {
    let n = s.bytes.len();
    s.tick(n)?;
    let mut skip_until = 0;
    let mut line = LineEnd::default();
    for colon in 0..n {
        // `:` and the fat arrow `=>` (Ruby, Perl, PHP) separate a key from its value.
        let sep = match s.bytes[colon] {
            b':' => 1,
            b'=' if s.bytes.get(colon + 1) == Some(&b'>') => 2,
            _ => continue,
        };
        if colon < skip_until {
            continue;
        }
        let mut k = colon;
        while k > 0 && is_ws(s.bytes[k - 1]) {
            k -= 1;
        }
        let esc = k >= 2 && s.bytes[k - 1] == b'"' && s.bytes[k - 2] == b'\\';
        let q = if esc {
            b'"'
        } else if k >= 1 && matches!(s.bytes[k - 1], b'"' | b'\'') {
            s.bytes[k - 1]
        } else {
            continue;
        };
        let close = if esc { 2 } else { 1 };
        let name_end = k - close;
        let name_start = if esc {
            let mut st = name_end;
            while st > 0 && is_name_byte(s.bytes[st - 1]) {
                st -= 1;
            }
            st
        } else {
            // A plain quoted key may hold spaces and `\u0077` escapes: take all of
            // it, up to its opening quote (at most MAX_KEY_BYTES back).
            let floor = name_end.saturating_sub(MAX_KEY_BYTES);
            let mut st = name_end;
            while st > floor && s.bytes[st - 1] != q && !matches!(s.bytes[st - 1], b'\n' | b'\r') {
                st -= 1;
            }
            st
        };
        s.tick(colon - name_start)?;
        let opened = name_start >= close
            && s.bytes[name_start - 1] == q
            && (!esc || s.bytes[name_start - 2] == b'\\');
        if name_start == name_end
            || !opened
            || !is_sensitive_json_key(&s.text[name_start..name_end])
        {
            continue;
        }
        let mut v = colon + sep;
        while v < n && is_ws(s.bytes[v]) {
            v += 1;
        }
        let before = line.visited();
        let (mut end, open) = json_value_end(s.bytes, v, &mut line);
        // A value still open at a line break inside one element is not cut
        // there (a pretty-printed body): hide to the end of the element.
        if let Some(element_end) = s.element_end(end).filter(|_| open) {
            end = end.max(element_end);
        }
        s.tick(line.visited() - before)?;
        s.tick(end - v)?;
        s.secret(v, end);
        skip_until = end;
    }
    Ok(())
}

/// Longest quoted JSON key the scanner looks back over.
const MAX_KEY_BYTES: usize = 256;

/// Spaced assignment, `password = value` or `password= value` (a libpq
/// connection string, an ini line). The unspaced form is stage 7. The name is
/// a run of name bytes before the `=` (spaces and tabs may sit between); the
/// value is a quoted string or runs to whitespace or `;`.
pub(super) fn spaced_assignment_rule(s: &mut Scan) -> Result<(), RedactError> {
    let n = s.bytes.len();
    s.tick(n)?;
    let blank = |b: u8| matches!(b, b' ' | b'\t');
    let mut skip_until = 0;
    for eq in 0..n {
        if s.bytes[eq] != b'=' || eq < skip_until {
            continue;
        }
        let spaced_before = eq > 0 && blank(s.bytes[eq - 1]);
        // `=>` (Ruby, Perl, PHP) is one separator.
        let after = eq + 1 + usize::from(s.bytes.get(eq + 1) == Some(&b'>'));
        let spaced_after = after < n && (blank(s.bytes[after]) || s.is_soft_break(after));
        if !spaced_before && !spaced_after {
            continue;
        }
        let mut name_end = eq;
        while name_end > 0 && blank(s.bytes[name_end - 1]) {
            name_end -= 1;
        }
        // `token[0] = x`, `user[password] = x`: groups after a name are looked at.
        let (start, hit) = if name_end > 0 && s.bytes[name_end - 1] == b']' {
            match brackets::backward(s, name_end)? {
                Some(found) => found,
                None => continue,
            }
        } else {
            let mut start = name_end;
            while start > 0 && is_name_byte(s.bytes[start - 1]) {
                start -= 1;
            }
            (
                start,
                start < name_end && is_sensitive_name(&s.text[start..name_end]),
            )
        };
        s.tick(eq - start)?;
        if start == name_end || !hit {
            continue;
        }
        let mut v = after;
        while v < n && (blank(s.bytes[v]) || s.is_soft_break(v)) {
            v += 1;
        }
        // `==` is a comparison, and a value on the next line is not this one's.
        if v >= n || matches!(s.bytes[v], b'=' | b'\n' | b'\r') {
            continue;
        }
        // Escaped spaces, quoted runs (glued ones too: `"blue"violet`) and
        // braces stay inside the value.
        let end = value_end(s.bytes, v, n, false, false, false);
        let end = extend_scheme_in(s, v, end);
        s.tick(end - v)?;
        s.secret(v, end);
        skip_until = end;
    }
    Ok(())
}

/// End (exclusive) of the quoted string that opens at `v`, looking at no byte
/// at or past `limit`. A backslash escapes the next byte in either kind of
/// quote (Go `%q`, Rust `{:?}`, logfmt and libpq all write `\"` and `\'`), so
/// `"ab\"cd"` is one string. A string that never closes runs to `limit`.
pub(super) fn quoted_end(bytes: &[u8], v: usize, limit: usize) -> usize {
    quoted_end_closed(bytes, v, limit).0
}

/// [`quoted_end`], and whether the closing quote was found.
fn quoted_end_closed(bytes: &[u8], v: usize, limit: usize) -> (usize, bool) {
    let q = bytes[v];
    let mut i = v + 1;
    while i < limit {
        match bytes[i] {
            b'\\' => i += 2,
            b if b == q => return (i + 1, true),
            _ => i += 1,
        }
    }
    (limit, false)
}

/// End (exclusive) of the quoted string that opens at `v`, never past the end
/// of the line: a string that never closes runs to the line break (hidden
/// whole: fail closed). Same escapes as [`quoted_end`].
pub(super) fn quoted_end_in_line(bytes: &[u8], v: usize) -> usize {
    let q = bytes[v];
    let mut i = v + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'\n' | b'\r' => return i,
            b if b == q => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

/// Auth scheme words. A credential after one is a second word.
const AUTH_SCHEMES: [&str; 7] = [
    "bearer",
    "basic",
    "digest",
    "token",
    "negotiate",
    "ntlm",
    "aws4-hmac-sha256",
];

/// How many wrapper bytes open `word` when it is only an auth scheme word.
fn scheme_lead(word: &[u8]) -> Option<usize> {
    let lead = word
        .iter()
        .take_while(|c| matches!(c, b'[' | b'(' | b'{' | b'\'' | b'"'))
        .count();
    let trail = word[lead..]
        .iter()
        .rev()
        .take_while(|c| matches!(c, b']' | b')' | b'}' | b'\'' | b'"'))
        .count();
    let core = &word[lead..word.len() - trail];
    AUTH_SCHEMES
        .iter()
        .any(|s| core.eq_ignore_ascii_case(s.as_bytes()))
        .then_some(lead)
}

/// [`extend_scheme`] over a scan: an auth scheme that ends an argv element
/// (`--auth Bearer tok` is three elements) reaches the credential in the next
/// element, unless that one is empty or a command separator.
pub(super) fn extend_scheme_in(s: &Scan, v: usize, end: usize) -> usize {
    let extended = extend_scheme(s.bytes, v, end);
    let core = s.bytes[v..end]
        .iter()
        .rposition(|b| !matches!(b, b' ' | b'\t'))
        .map_or(0, |p| p + 1);
    if extended != end || scheme_lead(&s.bytes[v..v + core]).is_none() {
        return extended;
    }
    match s.next_element(end) {
        Some(next) if !next.is_empty() && !is_separator(&s.text[next.clone()]) => next.end,
        _ => extended,
    }
}

/// `bytes[v..end]` is a sensitive value. When it is only an auth scheme word
/// (`Authorization=Bearer tok`), possibly wrapped (`[Bearer`, `"Bearer"`), the
/// credential is the next word on the same line: return the end of that word
/// (escapes and quoted runs stay inside it, as in the value scanner), else
/// `end`. After a wrapped scheme the closing wrappers of the list stay visible
/// (`[Bearer tok]`).
pub(super) fn extend_scheme(bytes: &[u8], v: usize, end: usize) -> usize {
    let Some(lead) = scheme_lead(&bytes[v..end]) else {
        return end;
    };
    let mut next = end;
    while next < bytes.len() && matches!(bytes[next], b' ' | b'\t') {
        next += 1;
    }
    if next == end || next >= bytes.len() || matches!(bytes[next], b'\n' | b'\r') {
        return end;
    }
    let mut e = next;
    while e < bytes.len() && !is_ws(bytes[e]) {
        match bytes[e] {
            b'\\' if matches!(bytes.get(e + 1), Some(b'\n' | b'\r')) => e += 1,
            b'\\' => e = (e + 2).min(bytes.len()),
            b'\'' | b'"' => e = quoted_end_in_line(bytes, e),
            _ => e += 1,
        }
    }
    if lead > 0 {
        while e > next && matches!(bytes[e - 1], b']' | b')' | b'}') {
            e -= 1;
        }
    }
    e.max(next)
}

/// The end of the line that holds a position, found once per line.
///
/// The scan result is kept while later positions stay on the same line, so a
/// line of n short values costs n bytes, not n^2/16 (review round 2, HIGH).
/// `visited` counts every byte looked at, so the caller can charge it.
#[derive(Default)]
pub(super) struct LineEnd {
    from: usize,
    end: usize,
    visited: usize,
}

impl LineEnd {
    /// End (exclusive) of the line holding `v`: the next `\n` or `\r`, or the
    /// end of `bytes`. `v` must not go backwards across lines.
    pub(super) fn end(&mut self, bytes: &[u8], v: usize) -> usize {
        if self.end > 0 && v >= self.from && v <= self.end {
            return self.end;
        }
        let tail = bytes.get(v..).unwrap_or_default();
        let len = tail
            .iter()
            .position(|&b| matches!(b, b'\n' | b'\r'))
            .unwrap_or(tail.len());
        self.visited += len.max(1);
        self.from = v;
        self.end = v + len;
        self.end
    }

    pub(super) fn visited(&self) -> usize {
        self.visited
    }
}

/// End of the JSON value that starts at `v` (equal to `v` when there is none),
/// and whether it is still open where the line ends. A string, array or object
/// ends at its matching close and never runs past the end of the line.
fn json_value_end(bytes: &[u8], v: usize, line: &mut LineEnd) -> (usize, bool) {
    let n = bytes.len();
    if v >= n {
        return (v, false);
    }
    let line_end = line.end(bytes, v);
    match bytes[v] {
        b'"' | b'\'' => {
            let (end, closed) = quoted_end_closed(bytes, v, line_end);
            return (end, !closed);
        }
        b'[' | b'{' => return bracket_end(bytes, v, line_end),
        _ => {}
    }
    if bytes[v] == b'\\' && bytes.get(v + 1) == Some(&b'"') {
        // `\"..."` inside a shell string: an inner `\\\"` (a backslash before
        // the pair) is an escaped quote of the value, not its end.
        let mut i = v + 2;
        while i + 1 < line_end {
            if bytes[i] == b'\\' && bytes[i + 1] == b'"' && bytes[i - 1] != b'\\' {
                return (i + 2, false);
            }
            i += 1;
        }
        return (line_end, true);
    }
    let mut i = v;
    while i < n && !matches!(bytes[i], b',' | b'}' | b']') && !is_ws(bytes[i]) {
        i += 1;
    }
    (i, false)
}

/// End of the array or object that opens at `v`: the matching close, found
/// with an integer depth counter that skips quoted strings and escapes, and
/// whether it was found. An unbalanced value runs to `limit` (hidden whole:
/// fail closed).
fn bracket_end(bytes: &[u8], v: usize, limit: usize) -> (usize, bool) {
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = v;
    while i < limit {
        let b = bytes[i];
        match (quote, b) {
            (_, b'\\') => i += 1,
            (Some(q), b) if b == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'[' | b'{') => depth += 1,
            (None, b']' | b'}') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return (i + 1, false);
                }
            }
            _ => {}
        }
        i += 1;
    }
    (limit, true)
}
