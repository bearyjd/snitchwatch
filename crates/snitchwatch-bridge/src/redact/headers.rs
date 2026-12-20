//! Stage 8, whole-line rules: the header rule, the `"name": value` scanner and
//! the spaced `name = value` rule. All are literal scanners (no regex, no JSON parser), and both look at the
//! text before any split, because their values contain spaces.

use super::hazards::is_ws;
use super::names::{is_sensitive_json_key, is_sensitive_name};
use super::spans::Scan;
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
        let mut value = colon + 1;
        while value < n && matches!(s.bytes[value], b' ' | b'\t') {
            value += 1;
        }
        let mut end = value;
        while end < n && !matches!(s.bytes[end], b'\n' | b'\r') {
            end += 1;
        }
        s.tick(end - value)?;
        s.secret(value, end);
        skip_until = end;
    }
    Ok(())
}

/// Literal scanner for `"name": value`, `'name': value` and the escaped form
/// `\"name\":\"v\"` inside a shell string, anywhere in the line. The value is a
/// string, a number, a bare token, or a whole array or object. A key may hold
/// `\uXXXX` escapes.
pub(super) fn json_rule(s: &mut Scan) -> Result<(), RedactError> {
    let n = s.bytes.len();
    s.tick(n)?;
    let mut skip_until = 0;
    for colon in 0..n {
        if s.bytes[colon] != b':' || colon < skip_until {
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
        // A plain double-quoted key may hold `\u0077` escapes.
        let key_byte = |b: u8| is_name_byte(b) || (!esc && q == b'"' && b == b'\\');
        let mut name_start = name_end;
        while name_start > 0 && key_byte(s.bytes[name_start - 1]) {
            name_start -= 1;
        }
        s.tick(colon - name_start)?;
        let open = close;
        let opened = name_start >= open
            && s.bytes[name_start - 1] == q
            && (!esc || s.bytes[name_start - 2] == b'\\');
        if name_start == name_end
            || !opened
            || !is_sensitive_json_key(&s.text[name_start..name_end])
        {
            continue;
        }
        let mut v = colon + 1;
        while v < n && is_ws(s.bytes[v]) {
            v += 1;
        }
        let end = json_value_end(s.bytes, v);
        s.tick(end - v)?;
        s.secret(v, end);
        skip_until = end;
    }
    Ok(())
}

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
        let spaced_after = eq + 1 < n && blank(s.bytes[eq + 1]);
        if !spaced_before && !spaced_after {
            continue;
        }
        let mut name_end = eq;
        while name_end > 0 && blank(s.bytes[name_end - 1]) {
            name_end -= 1;
        }
        let mut start = name_end;
        while start > 0 && is_name_byte(s.bytes[start - 1]) {
            start -= 1;
        }
        s.tick(eq - start)?;
        if start == name_end || !is_sensitive_name(&s.text[start..name_end]) {
            continue;
        }
        let mut v = eq + 1;
        while v < n && blank(s.bytes[v]) {
            v += 1;
        }
        // `==` is a comparison, and a value on the next line is not this one's.
        if v >= n || matches!(s.bytes[v], b'=' | b'\n' | b'\r') {
            continue;
        }
        let end = if matches!(s.bytes[v], b'\'' | b'"') {
            quoted_end(s.bytes, v, n)
        } else {
            let mut j = v;
            while j < n && !is_ws(s.bytes[j]) && s.bytes[j] != b';' {
                j += 1;
            }
            j
        };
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
    let q = bytes[v];
    let mut i = v + 1;
    while i < limit {
        match bytes[i] {
            b'\\' => i += 2,
            b if b == q => return i + 1,
            _ => i += 1,
        }
    }
    limit
}

/// End of the JSON value that starts at `v` (equal to `v` when there is none).
/// A string, array or object ends at its matching close and never runs past the
/// end of the line.
fn json_value_end(bytes: &[u8], v: usize) -> usize {
    let n = bytes.len();
    if v >= n {
        return v;
    }
    let line_end = bytes[v..]
        .iter()
        .position(|&b| matches!(b, b'\n' | b'\r'))
        .map_or(n, |p| v + p);
    match bytes[v] {
        b'"' | b'\'' => return quoted_end(bytes, v, line_end),
        b'[' | b'{' => return bracket_end(bytes, v, line_end),
        _ => {}
    }
    if bytes[v] == b'\\' && bytes.get(v + 1) == Some(&b'"') {
        let mut i = v + 2;
        while i + 1 < line_end {
            if bytes[i] == b'\\' && bytes[i + 1] == b'"' {
                return i + 2;
            }
            i += 1;
        }
        return line_end;
    }
    let mut i = v;
    while i < n && !matches!(bytes[i], b',' | b'}' | b']') && !is_ws(bytes[i]) {
        i += 1;
    }
    i
}

/// End of the array or object that opens at `v`: the matching close, found
/// with an integer depth counter that skips quoted strings and escapes. An
/// unbalanced value runs to `limit` (hidden whole: fail closed).
fn bracket_end(bytes: &[u8], v: usize, limit: usize) -> usize {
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
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    limit
}
