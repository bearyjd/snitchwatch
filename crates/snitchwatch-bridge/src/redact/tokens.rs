//! Stage 9: token shapes, the hex rule and the entropy rule (OD4). They read
//! only runs of characters, so they run once over the whole text, not per word.
//! Runs are maximal (no sliding windows), which keeps the work linear.

use super::spans::{Kind, Scan};
use super::RedactError;

/// Prefixes of known secret tokens, and the shortest tail that counts.
const PREFIXES: [&str; 7] = [
    "ghp_",
    "gho_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "sk-",
];
const MIN_TAIL: usize = 8;
const MIN_ENTROPY_RUN: usize = 24;
const MIN_HEX_RUN: usize = 32;
const MIN_ENTROPY_BITS: f64 = 4.0;

pub(super) fn scan(s: &mut Scan) -> Result<(), RedactError> {
    let n = s.bytes.len();
    s.tick(3 * n)?;
    prefix_tokens(s);
    runs(s, is_hex, MIN_HEX_RUN, false);
    runs(s, is_entropy_byte, MIN_ENTROPY_RUN, true);
    Ok(())
}

fn is_tail(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}
fn is_hex(b: u8) -> bool {
    b.is_ascii_hexdigit()
}
fn is_entropy_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'_' | b'=' | b'-')
}

fn prefix_tokens(s: &mut Scan) {
    let b = s.bytes;
    let n = b.len();
    let mut i = 0;
    while i < n {
        let starts_token =
            b[i].is_ascii_alphanumeric() && (i == 0 || !b[i - 1].is_ascii_alphanumeric());
        match starts_token.then(|| token_len(b, i)).flatten() {
            Some(len) => {
                s.secret(i, i + len);
                i += len;
            }
            None => i += 1,
        }
    }
}

/// Length of a secret-shaped token that starts at `i`, if there is one.
fn token_len(b: &[u8], i: usize) -> Option<usize> {
    let rest = &b[i..];
    for p in PREFIXES {
        if rest.starts_with(p.as_bytes()) {
            let tail = rest[p.len()..].iter().take_while(|&&c| is_tail(c)).count();
            return (tail >= MIN_TAIL).then_some(p.len() + tail);
        }
    }
    if rest.starts_with(b"AKIA") {
        let tail = rest[4..]
            .iter()
            .take_while(|&&c| c.is_ascii_uppercase() || c.is_ascii_digit())
            .count();
        return (tail >= 16).then_some(4 + tail);
    }
    if rest.starts_with(b"eyJ") && (i == 0 || !(is_tail(b[i - 1]) || b[i - 1] == b'.')) {
        return jwt_len(rest);
    }
    None
}

/// `eyJ...` `.` segment `.` segment (the signature may be empty).
fn jwt_len(rest: &[u8]) -> Option<usize> {
    let seg = |from: usize| rest[from..].iter().take_while(|&&c| is_tail(c)).count();
    let a = seg(0);
    (rest.get(a) == Some(&b'.')).then_some(())?;
    let b = seg(a + 1);
    (b > 0 && rest.get(a + 1 + b) == Some(&b'.')).then_some(())?;
    let c = seg(a + b + 2);
    Some(a + b + 2 + c)
}

/// Mark every maximal run of `class` bytes that is at least `min` long (and,
/// when `entropy` is set, at least 4.0 bits per character).
fn runs(s: &mut Scan, class: fn(u8) -> bool, min: usize, entropy: bool) {
    let b = s.bytes;
    let n = b.len();
    let mut i = 0;
    while i < n {
        if !class(b[i]) {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < n && class(b[j]) {
            j += 1;
        }
        if j - i >= min && (!entropy || bits_per_char(&b[i..j]) >= MIN_ENTROPY_BITS - 1e-9) {
            s.mark(i, j, Kind::Looks);
        }
        i = j;
    }
}

/// Shannon entropy of an ASCII run, in bits per character.
fn bits_per_char(run: &[u8]) -> f64 {
    let mut counts = [0u32; 128];
    for &c in run {
        counts[usize::from(c & 0x7f)] += 1;
    }
    let len = run.len() as f64;
    counts
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = f64::from(c) / len;
            -p * p.log2()
        })
        .sum()
}
