//! Stage 10: home paths. Pure: the caller passes the owner's home directory.
//!
//! A path at or under the owner's home (whole components; `/home/u` and
//! `/var/home/u` are the same directory) becomes `~/...`. Any other
//! `/home/<x>`, `/var/home/<x>` or `/root` becomes `/home/[user]/...`, a shape
//! match with no account lookup. With no (or an unusable) owner home the shape
//! rule applies to every path, the owner's included.

use super::bounds::MAX_PATH_CHARS;
use super::spans::{Kind, Scan};
use super::RedactError;
use crate::translator::display::is_display_hazard;

const OWNER: &str = "~";
const OTHER: &str = "/home/[user]";

/// The owner home if it is safe to match on, else `None` (over-redact).
///
/// Absolute, no empty or dot components, at least two components (`/` and
/// `/home` would turn everyone's paths into `~/...`), display-safe, no
/// whitespace or quotes, and at most [`MAX_PATH_CHARS`]. A trailing `/` is
/// ignored.
pub(super) fn usable_owner_home(home: Option<&str>) -> Option<&str> {
    let home = home?.trim_end_matches('/');
    let ok_char = |c: char| {
        !c.is_control() && !is_display_hazard(c) && !c.is_whitespace() && !matches!(c, '\'' | '"')
    };
    let rest = home.strip_prefix('/')?;
    let components_ok = rest
        .split('/')
        .all(|c| !c.is_empty() && c != "." && c != "..");
    (rest.split('/').count() >= 2
        && components_ok
        && home.chars().count() <= MAX_PATH_CHARS
        && home.chars().all(ok_char))
    .then_some(home)
}

/// Continues a user name (so `/home/mean` is not `/home/me`).
fn is_user_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'$') || b >= 0x80
}

/// Can a path start here? After whitespace, a quote, `=`, `:`, `,`, `;` or a
/// bracket; after `file://`; or right after a short flag (`-I/home/x`).
fn path_start(b: &[u8], i: usize) -> bool {
    let Some(&p) = i.checked_sub(1).map(|j| &b[j]) else {
        return true;
    };
    if matches!(
        p,
        b' ' | b'\n'
            | b'\r'
            | b'\t'
            | 0x0b
            | 0x0c
            | b'\''
            | b'"'
            | b'='
            | b':'
            | b','
            | b';'
            | b'('
            | b'['
            | b'{'
            | b'<'
            | b'>'
            | b'|'
    ) {
        return true;
    }
    if p == b'/' {
        return i >= 3 && b[i - 2] == b'/' && b[i - 3] == b':';
    }
    p.is_ascii_alphabetic() && i >= 2 && b[i - 2] == b'-' && (i == 2 || !is_user_byte(b[i - 3]))
}

/// The same home under the other prefix (`/var/home/u` <-> `/home/u`).
fn alternate(home: &str) -> Option<String> {
    if let Some(r) = home.strip_prefix("/var/home/") {
        Some(format!("/home/{r}"))
    } else {
        home.strip_prefix("/home/")
            .map(|r| format!("/var/home/{r}"))
    }
}

pub(super) fn scan(s: &mut Scan, owner_home: Option<&str>) -> Result<(), RedactError> {
    let b = s.bytes;
    let n = b.len();
    s.tick(n)?;
    let owner = usable_owner_home(owner_home);
    let alt = owner.and_then(alternate);
    let homes: Vec<&str> = owner.into_iter().chain(alt.as_deref()).collect();
    for i in 0..n {
        if b[i] != b'/' || !path_start(b, i) {
            continue;
        }
        if let Some(h) = homes.iter().find(|h| component_prefix(b, i, h)) {
            s.mark(i, i + h.len(), Kind::Home(OWNER));
        } else if let Some(end) = shape_end(b, i) {
            s.mark(i, end, Kind::Home(OTHER));
        }
    }
    Ok(())
}

/// Does `home` start at `i` and end on a component boundary?
fn component_prefix(b: &[u8], i: usize, home: &str) -> bool {
    b[i..].starts_with(home.as_bytes()) && b.get(i + home.len()).is_none_or(|&c| !is_user_byte(c))
}

/// End of the `/home/<x>`, `/var/home/<x>` or `/root` prefix at `i`, if any.
fn shape_end(b: &[u8], i: usize) -> Option<usize> {
    let rest = &b[i..];
    let user_at = if rest.starts_with(b"/var/home/") {
        i + 10
    } else if rest.starts_with(b"/home/") {
        i + 6
    } else if rest.starts_with(b"/root") {
        let end = i + 5;
        return b.get(end).is_none_or(|&c| !is_user_byte(c)).then_some(end);
    } else {
        return None;
    };
    let len = b[user_at..]
        .iter()
        .take_while(|&&c| is_user_byte(c))
        .count();
    (len > 0).then_some(user_at + len)
}
