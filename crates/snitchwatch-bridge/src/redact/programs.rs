//! Stage 6: the small fixed per-program flag table (OD6: no user-editable rules).
//!
//! The rows apply from **every word whose basename is in the table**, each
//! occurrence turning its own row on for the words after it, up to the next
//! command separator word. Generic `-p` is not redacted: it is a port for
//! `ssh`, `scp`, `nc` and others. Hiding never reaches before the flag, so a
//! quote in the middle of a word can only over-hide.

use super::headers::is_name_byte;
use super::shell::basename;
use super::spans::Scan;
use super::split::inner_range;
use super::RedactError;
use std::ops::Range;

const MYSQL: u16 = 1; // mysql, mariadb, mysqldump, mysqladmin: attached -p<pw> only
const SSHPASS: u16 = 1 << 1; // -p <pw> and -p<pw>
const REDIS: u16 = 1 << 2; // -a <pw>
const LDAP: u16 = 1 << 3; // -w <pw> and -w<pw>
const DOCKER: u16 = 1 << 4; // docker, podman: -p <pw> after `login` only
const SMB: u16 = 1 << 5; // -U/--user user%pass
const OPENSSL: u16 = 1 << 6; // -pass, -passin, -passout
const CURL: u16 = 1 << 7; // -u/--user, -U/--proxy-user user:pass
const WGET: u16 = 1 << 8; // --password, --http-password, --ftp-password
const GIT: u16 = 1 << 9; // -c http.extraHeader=... is stage 8's header rule
const ALL: u16 = (1 << 10) - 1;

/// The rows turned on so far in one command, and whether `login` was seen.
#[derive(Clone, Copy, Default)]
struct Active {
    rows: u16,
    armed: bool,
}

fn row_bit(name: &str) -> Option<u16> {
    Some(match name {
        "mysql" | "mariadb" | "mysqldump" | "mysqladmin" => MYSQL,
        "sshpass" => SSHPASS,
        "redis-cli" => REDIS,
        "ldapsearch" | "ldapmodify" | "ldapadd" | "ldapdelete" | "ldapwhoami" | "ldappasswd" => {
            LDAP
        }
        "docker" | "podman" => DOCKER,
        "smbclient" | "rpcclient" | "smbget" | "net" => SMB,
        "openssl" => OPENSSL,
        "curl" => CURL,
        "wget" => WGET,
        "git" => GIT,
        _ => return None,
    })
}

/// A word that ends a command in a flat argv.
pub(super) fn is_separator(word: &str) -> bool {
    matches!(word, ";" | "|" | "||" | "&" | "&&" | "(" | ")")
}

/// Where the flag text of a word starts: leading quotes, backslashes and
/// substitution punctuation (left by a plain split) are skipped.
pub(super) fn flag_start(text: &str, w: &Range<usize>) -> usize {
    let skipped = text[w.clone()]
        .bytes()
        .take_while(|b| matches!(b, b'\'' | b'"' | b'\\' | b'$' | b'(' | b'`'))
        .count();
    w.start + skipped
}

/// Walk a separator-free word list and apply the rows. With `every` all rows
/// are on for every word. Returns whether any word is a table word.
pub(super) fn rows_pass(
    s: &mut Scan,
    words: &[Range<usize>],
    names: &[String],
    every: bool,
) -> Result<bool, RedactError> {
    let fresh = Active {
        rows: if every { ALL } else { 0 },
        armed: every,
    };
    let (mut active, mut any) = (fresh, false);
    for (j, w) in words.iter().enumerate() {
        s.tick(2)?;
        if is_separator(&s.text[w.clone()]) {
            active = fresh;
            continue;
        }
        if let Some(bit) = row_bit(basename(&names[j])) {
            active.rows |= bit;
            any = true;
        }
        if active.rows & DOCKER != 0 && names[j] == "login" {
            active.armed = true;
        }
        if active.rows != 0 {
            apply(s, active, words, j)?;
        }
    }
    Ok(any)
}

fn apply(s: &mut Scan, a: Active, words: &[Range<usize>], j: usize) -> Result<(), RedactError> {
    let text = s.text;
    let w = &words[j];
    let fs = flag_start(text, w);
    let t = &text[fs..w.end];
    let ft = t.trim_end_matches(['\'', '"']);
    let next = words
        .get(j + 1)
        .filter(|n| !is_separator(&text[(*n).clone()]))
        .cloned();
    let attached = |prefix: &str| t.starts_with(prefix) && t.len() > prefix.len();
    let rows = a.rows;
    let mut hide_next = false;
    let mut after_next: Option<char> = None; // hide after this delimiter in the next word
    let mut after_here: Option<(usize, char)> = None; // same, in this word from an offset

    if rows & MYSQL != 0 && attached("-p") && !t.starts_with("--") {
        s.secret(fs + 2, w.end);
    }
    if rows & SSHPASS != 0 {
        hide_next |= ft == "-p";
        if attached("-p") {
            s.secret(fs + 2, w.end);
        }
    }
    if rows & REDIS != 0 {
        hide_next |= ft == "-a";
    }
    if rows & LDAP != 0 {
        hide_next |= ft == "-w";
        if attached("-w") {
            s.secret(fs + 2, w.end);
        }
    }
    if rows & DOCKER != 0 && a.armed {
        hide_next |= ft == "-p";
        if attached("-p") && !t.starts_with("--") {
            s.secret(fs + 2, w.end);
        }
    }
    if rows & SMB != 0 {
        if matches!(ft, "-U" | "--user") {
            after_next = Some('%');
        } else if attached("-U") {
            after_here = Some((fs + 2, '%'));
        } else if let Some(v) = t.strip_prefix("--user=") {
            after_here = Some((w.end - v.len(), '%'));
        }
    }
    if rows & OPENSSL != 0 {
        hide_next |= matches!(ft, "-pass" | "-passin" | "-passout");
    }
    if rows & CURL != 0 {
        let letters = ft.len() > 2
            && ft.starts_with('-')
            && !ft.starts_with("--")
            && ft[1..].bytes().all(|b| b.is_ascii_alphabetic());
        if matches!(ft, "-u" | "--user" | "-U" | "--proxy-user")
            || (letters && ft.ends_with(['u', 'U']))
        {
            after_next = Some(':');
        } else if attached("-u") && !t.starts_with("--") || attached("-U") && !t.starts_with("--")
        {
            after_here = Some((fs + 2, ':'));
        } else if let Some(v) = t
            .strip_prefix("--user=")
            .or_else(|| t.strip_prefix("--proxy-user="))
        {
            after_here = Some((w.end - v.len(), ':'));
        }
    }
    if rows & WGET != 0 {
        hide_next |= matches!(ft, "--password" | "--http-password" | "--ftp-password");
        for flag in ["--password=", "--http-password=", "--ftp-password="] {
            if t.starts_with(flag) {
                s.secret(fs + flag.len(), w.end);
            }
        }
    }
    let _ = GIT;

    if let (Some(n), true) = (&next, hide_next) {
        s.secret(n.start, n.end);
    }
    if let (Some(n), Some(d)) = (&next, after_next) {
        hide_after(s, inner_range(text, n.clone()), d);
    }
    if let Some((from, d)) = after_here {
        hide_after(s, inner_range(text, from..w.end), d);
    }
    Ok(())
}

/// Hide what follows the first `delim` in `r` (the password of `user:pass`).
fn hide_after(s: &mut Scan, r: Range<usize>, delim: char) {
    if let Some(p) = s.text[r.clone()].find(delim) {
        s.secret(r.start + p + delim.len_utf8(), r.end);
    }
}

/// The name before a trailing `:` in an element that ends with it
/// (`Authorization:`), when the colon is the last byte (quotes aside).
pub(super) fn header_name_before_colon(word: &str) -> Option<&str> {
    let h = word.trim_end_matches(['\'', '"']).strip_suffix(':')?;
    let start = h
        .bytes()
        .rposition(|b| !is_name_byte(b))
        .map_or(0, |p| p + 1);
    (start < h.len()).then(|| &h[start..])
}
