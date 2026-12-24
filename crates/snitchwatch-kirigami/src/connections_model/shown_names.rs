//! What the prompt banner may cut from a program and destination, and what
//! must be on screen for an answer: the program's first folder and file name,
//! and the host's registrable domain (or more) with the port.

use crate::app_names::is_stacking;

/// An already escaped text in the pieces a cut may fall between: one escape
/// (`\\`, `\n`, `\u{202e}`) or one character with its stacking marks.
pub(super) fn atoms(shown: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut chars = shown.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let mut escape = String::from(c);
            if let Some(kind) = chars.next() {
                escape.push(kind);
                if kind == 'u' {
                    for c in chars.by_ref() {
                        escape.push(c);
                        if c == '}' {
                            break;
                        }
                    }
                }
            }
            out.push(escape);
        } else if let Some(last) = out.last_mut().filter(|_| is_stacking(c)) {
            last.push(c);
        } else {
            out.push(c.to_string());
        }
    }
    out
}

/// How many of the last [`atoms`] of a program hold its file name: all of
/// them for a name that is no path.
pub(super) fn program_keep(shown: &str, is_path: bool) -> usize {
    let name = match shown.rsplit_once('/') {
        Some((_, name)) if is_path && !name.is_empty() => name,
        _ => shown,
    };
    atoms(name).len()
}

/// How many of the first [`atoms`] of a path are its first folder, slashes
/// included: none where it has no folder. `/tmp/...` must not pass for
/// `/var/...` once cut.
pub(super) fn program_head(shown: &str, is_path: bool) -> usize {
    let start = shown.len() - shown.trim_start_matches('/').len();
    match shown[start..].find('/') {
        Some(at) if is_path => atoms(&shown[..=start + at]).len(),
        _ => 0,
    }
}

/// How many of the last [`atoms`] of `shown:port` say who the host is: its
/// registrable domain by the Public Suffix List, never less than two labels.
/// An address, or a host the list can't judge, is kept whole. `raw` is the
/// host as received and `shown` the same escaped (which adds no dot).
pub(super) fn destination_keep(raw: &str, shown: &str, port: u16) -> usize {
    atoms(&format!("{}:{port}", tail(raw, shown))).len()
}

fn tail<'a>(raw: &str, shown: &'a str) -> &'a str {
    if raw.is_empty() || raw.ends_with('.') || raw.parse::<std::net::IpAddr>().is_ok() {
        return shown;
    }
    let lower = raw.to_ascii_lowercase();
    let Some(root) = addr::parse_dns_name(&lower).ok().and_then(|n| n.root()) else {
        return shown;
    };
    let labels = root.split('.').count().max(2);
    shown
        .rmatch_indices('.')
        .nth(labels - 1)
        .map_or(shown, |(at, _)| &shown[at + 1..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_names::escape_hidden;

    fn kept(host: &str) -> String {
        let shown = escape_hidden(host);
        let all = atoms(&format!("{shown}:443"));
        all[all.len() - destination_keep(host, &shown, 443)..].concat()
    }

    #[test]
    fn a_host_keeps_its_registrable_domain_and_port() {
        for (host, tail) in [
            ("a.b.example.com", "example.com:443"),
            ("www.shop.co.uk", "shop.co.uk:443"),
            // Not in the grouping's short suffix list.
            ("www.shop.com.tr", "shop.com.tr:443"),
            ("cdn.user.github.io", "user.github.io:443"),
            ("WWW.Shop.CO.UK", "Shop.CO.UK:443"),
            ("x.xn--80ak6aa92e.com", "xn--80ak6aa92e.com:443"),
        ] {
            assert_eq!(kept(host), tail, "{host}");
        }
    }

    #[test]
    fn a_host_that_cannot_be_judged_is_kept_whole() {
        for host in [
            "example.com",
            "co.uk",
            "localhost",
            "a.example.com.",
            "203.0.113.9",
            "2001:db8::1",
            "[::1]",
        ] {
            assert_eq!(kept(host), format!("{}:443", escape_hidden(host)), "{host}");
        }
        let long = format!("{}.com", "a".repeat(63));
        assert_eq!(kept(&long), format!("{long}:443"));
    }

    #[test]
    fn a_program_keeps_its_file_name() {
        assert_eq!(program_keep("/usr/lib/x/agent", true), 5);
        assert_eq!(program_keep("/usr/lib/x/", true), 11);
        assert_eq!(program_keep("kworker/0:1", false), 11);
        assert_eq!(program_keep("app", true), 3);
    }

    #[test]
    fn a_path_keeps_its_first_folder() {
        for (path, head) in [
            ("/tmp/.x/var/lib/steam", "/tmp/"),
            ("/var/lib/steam", "/var/"),
            ("//tmp/x", "//tmp/"),
            ("/usr/lib/x/", "/usr/"),
            ("/app", ""),
            ("app", ""),
            ("/", ""),
            ("", ""),
        ] {
            assert_eq!(program_head(path, true), atoms(head).len(), "{path}");
        }
        assert_eq!(program_head("kworker/0:1", false), 0);
        assert_eq!(program_head(&escape_hidden("/a\u{202e}/b"), true), 4);
    }

    #[test]
    fn escapes_and_stacked_marks_are_never_split() {
        let shown = escape_hidden("a\u{202e}\\b\ne\u{301}");
        assert_eq!(
            atoms(&shown),
            ["a", "\\u{202e}", "\\\\", "b", "\\n", "e\u{301}"]
        );
        assert_eq!(atoms(&shown).concat(), shown);
    }
}
