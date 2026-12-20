//! Stage 8, whole-line rules: the header rule and the `"name": value` scanner.
//! Both are literal scanners (no regex, no JSON parser), and both look at the
//! text before any split, because their values contain spaces.

use super::hazards::is_ws;
use super::names::is_sensitive_name;
use super::spans::Scan;
use super::RedactError;

/// A byte that can be part of a name (flag, key, header name).
pub(super) fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

/// Header rule: a sensitive name directly before `:` hides everything after the
/// colon to the end of the line (scheme word and spaces included), so
/// `Authorization: Basic dXNlcjpTM2NyZXQ=` is hidden whole. The value of a
/// header that started inside a quote stops before that quote's closer. The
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
        let mut start = colon;
        while start > 0 && is_name_byte(s.bytes[start - 1]) {
            start -= 1;
        }
        s.tick(colon - start)?;
        if start == colon || !is_sensitive_name(&s.text[start..colon]) {
            continue;
        }
        let mut value = colon + 1;
        while value < n && matches!(s.bytes[value], b' ' | b'\t') {
            value += 1;
        }
        let quote = start
            .checked_sub(1)
            .map(|q| s.bytes[q])
            .filter(|b| matches!(b, b'\'' | b'"'));
        let mut end = value;
        while end < n && !matches!(s.bytes[end], b'\n' | b'\r') && Some(s.bytes[end]) != quote {
            end += 1;
        }
        s.tick(end - value)?;
        s.secret(value, end);
        skip_until = end;
    }
    Ok(())
}

/// Literal scanner for `"name": value` (and the escaped form `\"name\":\"v\"`
/// inside a shell string). The value is a string, a number or a bare token.
/// Only runs when the text holds a `{`.
pub(super) fn json_rule(s: &mut Scan) -> Result<(), RedactError> {
    let n = s.bytes.len();
    if !s.bytes.contains(&b'{') {
        return Ok(());
    }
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
        let close = if esc {
            2
        } else {
            usize::from(k >= 1 && s.bytes[k - 1] == b'"')
        };
        if close == 0 {
            continue;
        }
        let name_end = k - close;
        let mut name_start = name_end;
        while name_start > 0 && is_name_byte(s.bytes[name_start - 1]) {
            name_start -= 1;
        }
        s.tick(colon - name_start)?;
        let open = if esc { 2 } else { 1 };
        let opened = name_start >= open
            && s.bytes[name_start - 1] == b'"'
            && (!esc || s.bytes[name_start - 2] == b'\\');
        if name_start == name_end || !opened || !is_sensitive_name(&s.text[name_start..name_end]) {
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

/// End of the JSON value that starts at `v` (equal to `v` when there is none).
fn json_value_end(bytes: &[u8], v: usize) -> usize {
    let n = bytes.len();
    if v >= n {
        return v;
    }
    if bytes[v] == b'"' {
        let mut i = v + 1;
        while i < n {
            match bytes[i] {
                b'\\' => i += 2,
                b'"' => return i + 1,
                _ => i += 1,
            }
        }
        return n;
    }
    if bytes[v] == b'\\' && bytes.get(v + 1) == Some(&b'"') {
        let mut i = v + 2;
        while i + 1 < n {
            if bytes[i] == b'\\' && bytes[i + 1] == b'"' {
                return i + 2;
            }
            i += 1;
        }
        return n;
    }
    let mut i = v;
    while i < n && !matches!(bytes[i], b',' | b'}' | b']') && !is_ws(bytes[i]) {
        i += 1;
    }
    i
}
