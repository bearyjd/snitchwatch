//! Bracket suffixes of a field name (`password[]`, `user[password]`,
//! `data[a][token]`), shared by the unspaced rule (stage 7, reads forward from
//! a name) and the spaced rule (stage 8, reads backward from the `=`). The
//! look is bounded by [`MAX_INDEX_BYTES`] for the whole chain, and charged.

use super::headers::is_name_byte;
use super::names::{is_sensitive_encoded, is_sensitive_name};
use super::spans::Scan;
use super::RedactError;

/// Longest chain of `[...]` groups after a field name that is looked through.
pub(super) const MAX_INDEX_BYTES: usize = 64;

/// A name byte, or the `%` of a percent-escape (`%74oken` is `token`).
pub(super) fn is_pct_name_byte(b: u8) -> bool {
    is_name_byte(b) || b == b'%'
}

/// Read the `[...]` groups that follow a name ending at `j` (exclusive), never
/// past `end`, and return where the chain ends. Looks at name bytes only,
/// charges every byte looked at, and stops at the first group that does not
/// close.
pub(super) fn forward(s: &mut Scan, j: usize, end: usize) -> Result<usize, RedactError> {
    let b = s.bytes;
    let mut j = j;
    let mut budget = MAX_INDEX_BYTES + 2;
    while j < end && b[j] == b'[' && budget > 0 {
        let reach = end.min(j + budget);
        let mut k = j + 1;
        while k < reach && is_pct_name_byte(b[k]) {
            k += 1;
        }
        s.tick(k - j)?;
        if k < reach && b[k] == b']' {
            budget -= k + 1 - j;
            j = k + 1;
        } else {
            break;
        }
    }
    Ok(j)
}

/// Is any component of the chain `text[from..to]` (`[a][b]`) a sensitive name?
pub(super) fn groups_sensitive(text: &str, from: usize, to: usize) -> bool {
    text[from..to]
        .split(['[', ']'])
        .any(|c| !c.is_empty() && is_sensitive_encoded(c))
}

/// Read the groups that end at `name_end` (exclusive; the byte before is `]`)
/// from the right, then the plain name before them. Returns the start of the
/// whole name and whether the name or any group is sensitive, or `None` when
/// there is no group or no name before the first one.
pub(super) fn backward(
    s: &mut Scan,
    name_end: usize,
) -> Result<Option<(usize, bool)>, RedactError> {
    let b = s.bytes;
    let mut p = name_end;
    let mut sensitive = false;
    let mut budget = MAX_INDEX_BYTES + 2;
    let mut groups = 0;
    while p > 0 && b[p - 1] == b']' && budget > 0 {
        let floor = p.saturating_sub(budget);
        let mut k = p - 1;
        while k > floor && is_name_byte(b[k - 1]) {
            k -= 1;
        }
        s.tick(p - k)?;
        if k > floor && b[k - 1] == b'[' {
            sensitive |= is_sensitive_name(&s.text[k..p - 1]);
            budget -= p - (k - 1);
            p = k - 1;
            groups += 1;
        } else {
            break;
        }
    }
    let mut start = p;
    while start > 0 && is_name_byte(b[start - 1]) {
        start -= 1;
    }
    s.tick(p - start)?;
    if groups == 0 || start == p {
        return Ok(None);
    }
    sensitive |= is_sensitive_name(&s.text[start..p]);
    Ok(Some((start, sensitive)))
}
