//! Stage 6: the small fixed per-program flag table (OD6: no user-editable rules).
//!
//! The rows apply from **every word whose basename is in the table**, each
//! occurrence turning its own row on for the words after it, up to the next
//! command separator word. Generic `-p` is not redacted: it is a port for
//! `ssh`, `scp`, `nc` and others. Hiding never reaches before the flag, so a
//! quote in the middle of a word can only over-hide.

use super::hazards::is_ws;
use super::headers::is_name_byte;
use super::shell::basename;
use super::spans::Scan;
use super::split::inner_range;
use super::RedactError;
use std::ops::Range;

const MYSQL: u16 = 1; // the MySQL and MariaDB client family: attached -p<pw> (also in a cluster) only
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
    /// Every row on for every word (free text): clusters are read leniently.
    every: bool,
}

fn row_bit(name: &str) -> Option<u16> {
    Some(match name {
        "mysql" | "mariadb" | "mysqldump" | "mysqladmin" | "mariadb-dump" | "mariadb-admin"
        | "mysqlimport" | "mariadb-import" | "mysqlcheck" | "mariadb-check" | "mysqlshow"
        | "mariadb-show" | "mysqlsh" | "mysqlbinlog" | "mariadb-binlog" | "mysqlslap"
        | "mariadb-slap" => MYSQL,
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

pub(super) fn is_table_program(name: &str) -> bool {
    row_bit(name).is_some()
}

/// A table program written straight after an `=` (`--command=mysql`,
/// `-oRemoteCommand=curl`, `GIT_SSH_COMMAND="sshpass`): the word before the
/// first `=` is an option or a variable name, the program starts the value.
fn after_equals_bit(word: &str) -> Option<u16> {
    word.split_once('=').and_then(|(_, v)| row_bit(basename(v)))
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
        every,
    };
    let (mut active, mut any) = (fresh, false);
    for (j, w) in words.iter().enumerate() {
        s.tick(2)?;
        if is_separator(&s.text[w.clone()]) {
            active = fresh;
            continue;
        }
        if let Some(bit) = row_bit(basename(&names[j])).or_else(|| after_equals_bit(&names[j])) {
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
    let mut after_next: Vec<char> = Vec::new(); // hide after these delimiters in the next word
    let mut after_here: Vec<(usize, char)> = Vec::new(); // same, in this word from an offset

    // `-p` alone prompts: only a password attached to the cluster is one
    // (`-pSECRET`, `-vpSECRET`, `-sNpSECRET`). The letters that take a value
    // end the cluster: only those every program of the family agrees on
    // (`-r`, `-w`, `-T`, `-e` take none in some of them: `mysql -rpSECRET`).
    if rows & MYSQL != 0 {
        if let Some(at) = cluster(s, ft, fs, a.every, "p", "uhPS").filter(|&at| at < ft.len()) {
            s.secret(fs + at, w.end);
        }
    }
    // Rows for getopt programs also read a short cluster (`-xwSECRET`, `-sSu`).
    let mut hide_cluster =
        |flags: &str, takes_value: &str| match cluster(s, ft, fs, a.every, flags, takes_value) {
            Some(at) if at < ft.len() => {
                s.secret(fs + at, w.end);
                false
            }
            found => found.is_some(),
        };
    if rows & SSHPASS != 0 {
        hide_next |= hide_cluster("p", "fdP");
    }
    if rows & REDIS != 0 {
        hide_next |= hide_cluster("a", "hpsunridD");
    }
    if rows & LDAP != 0 {
        hide_next |= hide_cluster("w", "bDHhpsyOURXYEefFlzST");
    }
    if rows & DOCKER != 0 && a.armed {
        hide_next |= ft == "-p";
        if attached("-p") && !t.starts_with("--") {
            s.secret(fs + 2, w.end);
        }
    }
    if rows & SMB != 0 {
        if ft == "--user" {
            after_next.push('%');
        } else if let Some(v) = t.strip_prefix("--user=") {
            after_here.push((w.end - v.len(), '%'));
        } else if let Some(at) = cluster(s, ft, fs, a.every, "U", "WsIpOmnlctdRbTD") {
            if at >= ft.len() {
                after_next.push('%');
            } else {
                after_here.push((fs + at, '%'));
            }
        }
    }
    if rows & OPENSSL != 0 {
        hide_next |= matches!(ft, "-pass" | "-passin" | "-passout");
    }
    if rows & CURL != 0 {
        if matches!(ft, "--user" | "--proxy-user") {
            after_next.push(':');
        } else if let Some(v) = t
            .strip_prefix("--user=")
            .or_else(|| t.strip_prefix("--proxy-user="))
        {
            after_here.push((w.end - v.len(), ':'));
        } else if let Some(at) = cluster(s, ft, fs, a.every, "uU", "AbcCdDeEFHKmoPQrtTwxXyYz") {
            if at >= ft.len() {
                after_next.push(':');
            } else {
                after_here.push((fs + at, ':'));
            }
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
    if let Some(n) = &next {
        for &d in &after_next {
            hide_after(s, inner_range(text, n.clone()), d);
        }
    }
    for &(from, d) in &after_here {
        hide_after(s, inner_range(text, from..w.end), d);
    }
    Ok(())
}

/// `cluster_value`, fail closed. Where an option that takes a value ends the
/// cluster before the flag (`-oumask`, `-esshpass`), the parser is not certain
/// the letter takes one in this program: that is recorded, and in free text
/// (`every`) the cluster is read as if no letter took a value.
fn cluster(
    s: &mut Scan,
    ft: &str,
    fs: usize,
    every: bool,
    flags: &str,
    takes_value: &str,
) -> Option<usize> {
    let found = cluster_value(ft, flags, if every { "" } else { takes_value });
    if !every && found.is_none() && cluster_value(ft, flags, "").is_some() {
        s.flag_uncertain(fs);
    }
    found
}

/// A short-option cluster (`-sSu`, `-xwSECRET`): where the value of the first
/// option from `flags` starts in `ft`, or `ft.len()` when it is the next word.
/// An option from `takes_value` before it ends the cluster (the rest of the
/// word is that option's value), and so does anything that is not a letter or
/// a digit. `None` for a long option or when no flag is reached.
fn cluster_value(ft: &str, flags: &str, takes_value: &str) -> Option<usize> {
    let rest = ft.strip_prefix('-').filter(|r| !r.starts_with('-'))?;
    for (i, ch) in rest.char_indices() {
        if flags.contains(ch) {
            return Some(1 + i + ch.len_utf8());
        }
        if takes_value.contains(ch) || !(ch.is_ascii_alphanumeric() || ch == '#') {
            return None;
        }
    }
    None
}

/// Hide what follows the first `delim` in `r` (the password of `user:pass`).
fn hide_after(s: &mut Scan, r: Range<usize>, delim: char) {
    if let Some(p) = s.text[r.clone()].find(delim) {
        s.secret(r.start + p + delim.len_utf8(), r.end);
    }
}

/// The name before a trailing `:` in an element that ends with it
/// (`Authorization:`), when the colon is the last byte (quotes and spaces aside).
pub(super) fn header_name_before_colon(word: &str) -> Option<&str> {
    let ws = |c: char| c.is_ascii() && is_ws(c as u8);
    let h = word.trim_end_matches(['\'', '"']).trim_end_matches(ws);
    let h = h.strip_suffix(':')?.trim_end_matches(ws);
    let start = h
        .bytes()
        .rposition(|b| !is_name_byte(b))
        .map_or(0, |p| p + 1);
    (start < h.len()).then(|| &h[start..])
}
