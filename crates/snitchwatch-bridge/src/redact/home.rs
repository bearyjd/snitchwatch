//! Stage 10: home paths. Pure: the caller passes the owner's home directory.
//!
//! A path at or under the owner's home (whole components; `/home/u` and
//! `/var/home/u` are the same directory) becomes `~/...`. Any other
//! `/home/<x>`, `/var/home/<x>`, `/var/roothome` or `/root` (repeated `/` and `.` components skipped) becomes `/home/[user]/...`, a shape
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
/// `/home` would turn everyone's paths into `~/...`, and so would `/var/home`,
/// the parent of every home on an atomic desktop), display-safe, no
/// whitespace other than a plain space, no quotes, and at most
/// [`MAX_PATH_CHARS`]. A trailing `/` is ignored.
pub(crate) fn usable_owner_home(home: Option<&str>) -> Option<&str> {
    let raw = home?;
    // Reject by byte length first: a character is at most 4 bytes. The caps
    // apply to the value as given, before a trailing `/` run is trimmed.
    if raw.len() > MAX_PATH_CHARS * 4 || raw.chars().count() > MAX_PATH_CHARS {
        return None;
    }
    let home = raw.trim_end_matches('/');
    let ok_char = |c: char| {
        !c.is_control()
            && !is_display_hazard(c)
            && (c == ' ' || !c.is_whitespace())
            && !matches!(c, '\'' | '"')
    };
    let rest = home.strip_prefix('/')?;
    let components_ok = rest
        .split('/')
        .all(|c| !c.is_empty() && c != "." && c != "..");
    (rest.split('/').count() >= 2
        && rest != "var/home"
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
    // The colon of `scheme://` is not a path start: the path begins after the
    // slashes.
    if p == b':' && b[i..].starts_with(b"//") && scheme_before(b, i - 1) {
        return false;
    }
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
            | b'&'
    ) {
        return true;
    }
    if p == b'/' {
        return i >= 3 && b[i - 2] == b'/' && b[i - 3] == b':';
    }
    if i >= 16 && b[i - 16..i].eq_ignore_ascii_case(b"file://localhost") {
        return true;
    }
    p.is_ascii_alphabetic() && i >= 2 && b[i - 2] == b'-' && (i == 2 || !is_user_byte(b[i - 3]))
}

/// Does a URI scheme end right before the `:` at `colon`? A letter, then
/// letters, digits, `+`, `-` or `.`, not glued to a path (`/usr/bin://home` is a
/// path list, not a URI).
fn scheme_before(b: &[u8], colon: usize) -> bool {
    let mut start = colon;
    while start > 0
        && (b[start - 1].is_ascii_alphanumeric() || matches!(b[start - 1], b'+' | b'-' | b'.'))
    {
        start -= 1;
    }
    start < colon && b[start].is_ascii_alphabetic() && (start == 0 || b[start - 1] != b'/')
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
    let homes: Vec<Vec<&str>> = owner
        .into_iter()
        .chain(alt.as_deref())
        .map(|h| h[1..].split('/').collect())
        .collect();
    let mut work = 0;
    let mut quote = OpenQuote::default();
    for i in 0..n {
        quote.step(b, i);
        if b[i] != b'/' {
            continue;
        }
        if !path_start(b, i) {
            // Inside a longer path only the shapes that cannot be a plain
            // directory name count: after a `..` component, and the ostree
            // `/var/home` and `/var/roothome` spellings.
            if inside_path_home(b, i) {
                if let Some(end) = shape_end(b, i, false) {
                    s.mark(i, end, Kind::Home(OTHER));
                }
            }
            s.tick(1)?;
            continue;
        }
        let quoted = quote.holds_path_start();
        if let Some(end) = homes
            .iter()
            .find_map(|h| match_components(b, i, h, &mut work, quoted))
        {
            s.mark(i, end, Kind::Home(OWNER));
        } else if let Some(end) = shape_end(b, i, quoted) {
            s.mark(i, end, Kind::Home(OTHER));
        }
        // Failed matches cost too: charge them as they happen.
        s.tick(std::mem::take(&mut work))?;
    }
    Ok(())
}

/// The quote that is open at the current byte, if any. A quote opens when it
/// does not follow a word byte (`don't` opens nothing; `a"/home/x` neither) and
/// an unescaped quote of the same kind closes it.
#[derive(Default)]
struct OpenQuote {
    quote: Option<u8>,
    /// Whitespace has been seen since the quote opened.
    spaced: bool,
}

impl OpenQuote {
    /// Account for the byte at `i`; call for every `i` in order.
    fn step(&mut self, b: &[u8], i: usize) {
        let c = b[i];
        if self.quote.is_some() && c.is_ascii_whitespace() {
            self.spaced = true;
        }
        if !matches!(c, b'\'' | b'"') || (i >= 1 && b[i - 1] == b'\\') {
            return;
        }
        match self.quote {
            Some(q) if q == c => self.quote = None,
            Some(_) => {}
            None => {
                let after_word = i >= 1
                    && (b[i - 1].is_ascii_alphanumeric()
                        || matches!(
                            b[i - 1],
                            b'/' | b'.' | b'_' | b'-' | b'\'' | b'"' | b')' | b']'
                        ));
                if !after_word {
                    self.quote = Some(c);
                    self.spaced = false;
                }
            }
        }
    }

    /// Is the path starting at `i` in the first word of an open quote
    /// (`"/home/Alex Smith"`, `"--path=/home/Ada Lovelace/x"`)? A path after
    /// whitespace inside the quote is one word of a longer text.
    fn holds_path_start(&self) -> bool {
        self.quote.is_some() && !self.spaced
    }
}

/// A `/` inside a path that starts another account's home: right after a `..`
/// component (`/usr/lib/../../home/bob`) or at `/var/home/` or `/var/roothome`
/// (`/sysroot/ostree/deploy/default/var/home/bob`).
fn inside_path_home(b: &[u8], i: usize) -> bool {
    let dotdot = b[..i].ends_with(b"..") && (i == 2 || !is_user_byte(b[i - 3]));
    dotdot || b[i..].starts_with(b"/var/home/") || b[i..].starts_with(b"/var/roothome")
}

/// Step over the separators at `pos`: repeated `/` and `.` components
/// (`/home//u`, `/home/./u`). `None` when `pos` is not at a `/`.
fn skip_separators(b: &[u8], mut pos: usize) -> Option<usize> {
    if b.get(pos) != Some(&b'/') {
        return None;
    }
    loop {
        while b.get(pos) == Some(&b'/') {
            pos += 1;
        }
        if b.get(pos) == Some(&b'.') && b.get(pos + 1).is_none_or(|&c| c == b'/') {
            pos += 1;
            continue;
        }
        return Some(pos);
    }
}

/// Does the path at `i` hold exactly these components, then end on a component
/// boundary? Returns where the match ends.
fn match_components(
    b: &[u8],
    i: usize,
    comps: &[&str],
    work: &mut usize,
    quoted: bool,
) -> Option<usize> {
    let mut pos = i;
    for comp in comps {
        let from = pos;
        let next = skip_separators(b, pos);
        *work += 1 + next.unwrap_or(pos).saturating_sub(from);
        pos = next?;
        if !b[pos..].starts_with(comp.as_bytes()) {
            return None;
        }
        pos += comp.len();
    }
    b.get(pos)
        .is_none_or(|&c| ends_component(c, quoted))
        .then_some(pos)
}

/// A byte that cannot continue a directory name that ends here: whitespace, a
/// separator, a quote or a bracket. (`+` and `@` can, so `/srv/u+old` is a
/// different directory from `/srv/u`.)
///
/// Inside a quoted path only a separator, a quote, a line break or tab, and
/// the URL delimiters end the name: a space, a comma, a semicolon or a bracket
/// continue it (`"/home/Alex Smith"`, `"/home/Alex,Smith"`).
fn ends_component(c: u8, quoted: bool) -> bool {
    if quoted {
        return matches!(
            c,
            b'/' | b'\''
                | b'"'
                | b':'
                | b'='
                | b'&'
                | b'?'
                | b'#'
                | b'\n'
                | b'\r'
                | b'\t'
                | 0x0b
                | 0x0c
        );
    }
    c.is_ascii_whitespace()
        || c == 0x0b
        || matches!(
            c,
            b'/' | b'\''
                | b'"'
                | b':'
                | b','
                | b';'
                | b'('
                | b')'
                | b'['
                | b']'
                | b'{'
                | b'}'
                | b'<'
                | b'>'
                | b'|'
                | b'&'
                | b'?'
                | b'#'
        )
}

/// The next non-empty component at `pos` (a `/`): its end.
fn user_component_end(b: &[u8], pos: usize) -> Option<(usize, usize)> {
    let start = skip_separators(b, pos)?;
    let len = b[start..].iter().take_while(|&&c| is_user_byte(c)).count();
    (len > 0).then_some((start, start + len))
}

/// End of the `/home/<x>`, `/var/home/<x>`, `/var/roothome` or `/root` prefix
/// at `i`, if any, with repeated `/` and `.` components skipped.
fn shape_end(b: &[u8], i: usize, quoted: bool) -> Option<usize> {
    let (start, end) = user_component_end(b, i)?;
    // A name that goes on (`/root+backup`) is another directory.
    let whole = |e: usize| {
        b.get(e)
            .is_none_or(|&c| ends_component(c, quoted) || c == b'=')
    };
    // The user component runs to the end of the path component, whatever its bytes.
    let user = |from: usize| {
        user_component_end(b, from).map(|(_, mut e)| {
            while e < b.len() && !ends_component(b[e], quoted) && b[e] != b'=' {
                // A backslash-escaped space or tab belongs to the name.
                e += if b[e] == b'\\' && matches!(b.get(e + 1), Some(b' ' | b'\t')) {
                    2
                } else {
                    1
                };
            }
            e
        })
    };
    match &b[start..end] {
        b"home" => user(end),
        b"root" => whole(end).then_some(end),
        b"var" => {
            let (s2, e2) = user_component_end(b, end)?;
            match &b[s2..e2] {
                b"home" => user(e2),
                b"roothome" => whole(e2).then_some(e2),
                _ => None,
            }
        }
        _ => None,
    }
}
