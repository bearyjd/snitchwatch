//! The friendly program label roles (`programLabel`, `programLabelUnverified`,
//! `programPathTail`) of the Connections list.
//!
//! Display only. Group keys stay path-based (`connections::grouping::keys`)
//! and the label is never an input to any grouping, filter or answer decision.
//! A label that [`needs_marker`](ProgramName::needs_marker) comes with the
//! tail of the real path (the QML also shows the full path in a tooltip).

use super::*;
use crate::app_names::{escape_hidden, friendly_name, ProgramName};

/// Label for a program given its path (if known) and raw process name.
pub(super) fn program_label_for(process_path: Option<&str>, raw: &str) -> ProgramName {
    let path = process_path.filter(|p| !p.trim().is_empty());
    let desktop = path.and_then(crate::app_icons::name_for_path);
    label_with(path, raw, desktop.as_deref())
}

/// Same, with the `.desktop` name supplied (the pure part).
fn label_with(process_path: Option<&str>, raw: &str, desktop_name: Option<&str>) -> ProgramName {
    friendly_name(
        process_path.filter(|p| !p.trim().is_empty()),
        raw,
        desktop_name,
    )
}

/// The components of an absolute path with no empty, "." or ".." one.
fn normal_parts(path: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = path.strip_prefix('/')?.split('/').collect();
    let normal = parts.iter().all(|c| !matches!(*c, "" | "." | ".."));
    normal.then_some(parts)
}

/// The end of `path` as [`path_full_display`] shows it: the last two
/// components, `…/`-prefixed when others were dropped. A path not in normal
/// form is shown whole, so what is odd about it is not dropped.
pub fn path_tail(path: &str) -> String {
    let shown = path_full_display(path);
    if normal_parts(path).is_none_or(|parts| parts.len() <= 2) {
        return shown;
    }
    // Escaping adds no "/", so these are the path's own components.
    let parts: Vec<&str> = shown.split('/').collect();
    format!("…/{}", parts[parts.len() - 2..].join("/"))
}

/// The whole path, with every control, bidi, format or whitespace character
/// other than a plain space between others replaced by a visible escape
/// (`\n`, `\u{202e}`), never stripped or cut: what tells two programs apart
/// can be anywhere in it, and an RLO cannot reorder it. Empty for no path.
pub fn path_full_display(path: &str) -> String {
    escape_hidden(path)
}

/// Whether `path` is a program under the system's own directories, where its
/// bare name says which program it is. Only a path in normal form is trusted.
fn is_system_path(path: &str) -> bool {
    let Some(parts) = normal_parts(path) else {
        return false;
    };
    let parts = parts.strip_prefix(&["usr"]).unwrap_or(&parts);
    // The directory, then at least the program.
    parts.len() > 1
        && matches!(
            parts[0],
            "bin" | "sbin" | "lib" | "lib32" | "lib64" | "libx32" | "libexec"
        )
}

/// The end of the path, shown beside a name that does not say which program it
/// is: one that needs the unverified marker, or one whose path is not under the
/// system's directories. Escaped like the full path; empty otherwise.
fn shown_tail(name: &ProgramName, path: &str) -> String {
    if name.needs_marker() || (path.contains('/') && !is_system_path(path)) {
        path_tail(path)
    } else {
        String::new()
    }
}

/// The role's value for `name`.
fn answer(name: &ProgramName, path: &str, role: i32) -> QVariant {
    match role {
        ROLE_PROGRAM_LABEL => QVariant::from(&QString::from(&name.label)),
        ROLE_PROGRAM_LABEL_UNVERIFIED => QVariant::from(&name.needs_marker()),
        ROLE_PROGRAM_PATH_TAIL => QVariant::from(&QString::from(&shown_tail(name, path))),
        ROLE_PROGRAM_PATH_FULL => QVariant::from(&QString::from(&path_full_display(path))),
        _ => QVariant::default(),
    }
}

/// The program a domain or host header answers for, from its program's group
/// key and raw name: its name (" ?" when unverified), the shown end of its
/// path, or the whole path.
pub(super) fn role_for_group_program(key: &str, raw: &str, role: i32) -> QVariant {
    let (name, path) = header_program(key, raw);
    let value = match role {
        ROLE_GROUP_PROGRAM if name.needs_marker() => format!("{} ?", name.label),
        ROLE_GROUP_PROGRAM => name.label,
        ROLE_GROUP_PROGRAM_TAIL => shown_tail(&name, path),
        ROLE_GROUP_PROGRAM_PATH => path_full_display(path),
        _ => return QVariant::default(),
    };
    QVariant::from(&QString::from(&value))
}

/// Program label roles of a connection row.
pub(super) fn role_for_row(row: &ConnectionRow, role: i32) -> QVariant {
    let path = process_path_text(row);
    answer(&program_label_for(Some(path), &row.process), path, role)
}

/// Program label roles of a program header, from its group key (a path when it
/// starts with `/`, else a bare process name) and its label (the raw name).
pub(super) fn role_for_program_header(key: &str, label: &str, role: i32) -> QVariant {
    let (name, path) = header_program(key, label);
    answer(&name, path, role)
}

/// A program group's name, and the path its key is; "" for a bare process
/// name. Nothing is trimmed off the path: leading whitespace is only looked
/// past to tell that the key is one.
fn header_program<'a>(key: &'a str, label: &str) -> (ProgramName, &'a str) {
    let is_path = key.trim_start().starts_with('/');
    let name = program_label_for(is_path.then_some(key), label);
    (name, if key.contains('/') { key } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_names::{is_stripped, NameSource};

    const VERSIONED: &str = "/home/u/.local/share/claude/versions/2.1.308";
    const CRAFTED: &str = "/home/u/x/claude/versions/9.9";

    fn text(v: QVariant) -> String {
        v.value::<QString>().map(|s| s.to_string()).unwrap()
    }
    fn flag(v: QVariant) -> bool {
        v.value::<bool>().unwrap()
    }

    #[test]
    fn only_the_systems_own_directories_let_a_bare_name_stand() {
        for path in [
            "/usr/bin/curl",
            "/bin/curl",
            "/usr/sbin/nft",
            "/sbin/init",
            "/usr/lib/systemd/systemd-resolved",
            "/usr/lib64/firefox/firefox",
            "/lib64/ld-linux.so.2",
            "/usr/libexec/flatpak-helper",
        ] {
            assert!(is_system_path(path), "{path}");
        }
        for path in [
            "/tmp/curl",
            "//tmp/curl",
            "//usr/bin/curl",
            "/usr/bin//curl",
            "/usr/bin/curl/",
            " /usr/bin/curl",
            "/usr/bin/../../tmp/curl",
            "/usr//bin/../../tmp/curl",
            "/usr/bin/./curl",
            "/usr/binx/curl",
            "/usrx/bin/curl",
            "/usr/bin\u{200b}/curl",
            "/usr/local/bin/curl",
            "/tmp/usr/bin/curl",
            "/opt/google/chrome/chrome",
            "/usr/bin",
            "/usr/curl",
            "usr/bin/curl",
            "curl",
            "",
        ] {
            assert!(!is_system_path(path), "{path:?}");
        }
    }

    #[test]
    fn another_curl_shows_the_end_of_its_path() {
        assert_eq!(text(answer_tail("/tmp/curl", "curl")), "/tmp/curl");
        assert_eq!(
            text(answer_tail("/home/u/x/bin/curl", "curl")),
            "…/bin/curl"
        );
        assert_eq!(text(answer_tail("/usr/bin/curl", "curl")), "");
        assert_eq!(text(answer_tail("", "curl")), "");
        assert_eq!(text(answer_tail("tmp/curl", "curl")), "tmp/curl");
    }

    #[test]
    fn a_path_not_in_normal_form_is_shown_whole_and_never_trimmed() {
        for (path, shown) in [
            (" /usr/bin/curl", "\\u{20}/usr/bin/curl"),
            ("\u{b}/usr/bin/curl", "\\u{b}/usr/bin/curl"),
            ("\u{a0}/usr/bin/curl", "\\u{a0}/usr/bin/curl"),
            ("//usr/bin/curl", "//usr/bin/curl"),
            ("/usr/bin//curl", "/usr/bin//curl"),
            ("/usr/bin/../../tmp/curl", "/usr/bin/../../tmp/curl"),
        ] {
            for (tail, full) in [
                (ROLE_PROGRAM_PATH_TAIL, ROLE_PROGRAM_PATH_FULL),
                (ROLE_GROUP_PROGRAM_TAIL, ROLE_GROUP_PROGRAM_PATH),
            ] {
                for role in [tail, full] {
                    let got = match role {
                        ROLE_GROUP_PROGRAM_TAIL | ROLE_GROUP_PROGRAM_PATH => {
                            role_for_group_program(path, "curl", role)
                        }
                        _ => role_for_program_header(path, "curl", role),
                    };
                    assert_eq!(text(got), shown, "{path:?}");
                }
            }
            let name = program_label_for(Some(path), "curl");
            let row = |role| answer(&name, path, role);
            let header = |role| role_for_program_header(path, "curl", role);
            for role in [ROLE_PROGRAM_PATH_TAIL, ROLE_PROGRAM_PATH_FULL] {
                assert_eq!(text(row(role)), shown, "row {path:?}");
            }
            let role = ROLE_PROGRAM_LABEL;
            assert_eq!(text(row(role)), text(header(role)), "{path:?}");
            let role = ROLE_PROGRAM_LABEL_UNVERIFIED;
            assert_eq!(flag(row(role)), flag(header(role)), "{path:?}");
        }
    }

    #[test]
    fn paths_that_differ_only_far_along_stay_apart() {
        let long = format!("/tmp/{}/{}", "a".repeat(200), "b".repeat(100));
        let [one, two] = ["one", "two"].map(|d| format!("{long}/{d}/bin/curl"));
        assert_ne!(path_full_display(&one), path_full_display(&two));
        assert!(path_full_display(&one).ends_with("/one/bin/curl"));
        // A long name keeps its end in the tail.
        let [one, two] = [1, 2].map(|n| format!("/tmp/{}{n}", "x".repeat(200)));
        assert_ne!(path_tail(&one), path_tail(&two));
        assert!(path_tail(&one).ends_with("x1"), "{}", path_tail(&one));
    }

    #[test]
    fn a_sub_header_names_its_program_as_the_program_header_does() {
        let sub = |key, raw, role| text(role_for_group_program(key, raw, role));
        assert_eq!(
            sub(VERSIONED, "2.1.308", ROLE_GROUP_PROGRAM),
            "claude 2.1.308 ?"
        );
        for (path, tail) in [("/usr/bin/curl", ""), ("/tmp/curl", "/tmp/curl")] {
            assert_eq!(sub(path, "curl", ROLE_GROUP_PROGRAM), "curl");
            assert_eq!(sub(path, "curl", ROLE_GROUP_PROGRAM_TAIL), tail);
            assert_eq!(sub(path, "curl", ROLE_GROUP_PROGRAM_PATH), path);
            assert_eq!(
                text(role_for_program_header(
                    path,
                    "curl",
                    ROLE_PROGRAM_PATH_TAIL
                )),
                tail
            );
        }
        assert_eq!(sub("curl", "curl", ROLE_GROUP_PROGRAM_PATH), "");
    }

    #[test]
    fn desktop_name_is_unverified_with_a_tail() {
        let n = label_with(Some("/opt/acme/bin/acme"), "acme", Some("Acme Chat"));
        assert_eq!(
            (n.label.as_str(), n.source),
            ("Acme Chat", NameSource::DesktopFile)
        );
        assert!(n.needs_marker());
    }

    #[test]
    fn heuristic_label_is_unverified_and_exposes_the_tail() {
        let n = program_label_for(Some(VERSIONED), "2.1.308");
        assert_eq!(n.label, "claude 2.1.308");
        assert!(n.needs_marker());
        assert_eq!(path_tail(VERSIONED), "…/versions/2.1.308");
    }

    #[test]
    fn crafted_path_is_unverified_and_its_real_path_is_exposed() {
        let n = program_label_for(Some(CRAFTED), "9.9");
        assert_eq!(n.label, "claude 9.9");
        assert!(n.needs_marker());
        assert_eq!(text(answer_tail(CRAFTED, "9.9")), "…/versions/9.9");
    }

    fn answer_tail(path: &str, raw: &str) -> QVariant {
        answer(
            &program_label_for(Some(path), raw),
            path,
            ROLE_PROGRAM_PATH_TAIL,
        )
    }

    #[test]
    fn plain_path_is_raw_unmarked_and_has_no_tail() {
        let n = program_label_for(Some("/usr/bin/curl"), "curl");
        assert_eq!((n.label.as_str(), n.source), ("curl", NameSource::Raw));
        assert!(!n.needs_marker());
        assert_eq!(text(answer_tail("/usr/bin/curl", "curl")), "");
        assert!(!flag(answer(
            &n,
            "/usr/bin/curl",
            ROLE_PROGRAM_LABEL_UNVERIFIED
        )));
    }

    #[test]
    fn no_or_empty_path_is_raw() {
        for path in [None, Some(""), Some("  ")] {
            let n = program_label_for(path, "curl");
            assert_eq!((n.label.as_str(), n.source), ("curl", NameSource::Raw));
            assert!(!n.needs_marker());
        }
    }

    #[test]
    fn altered_raw_name_is_marked_with_its_tail() {
        let path = "/usr/bin/evil\u{202E}gpj";
        assert!(flag(answer(
            &program_label_for(Some(path), "evil\u{202E}gpj"),
            path,
            ROLE_PROGRAM_LABEL_UNVERIFIED
        )));
        assert_eq!(
            text(answer_tail(path, "evil\u{202E}gpj")),
            "…/bin/evil\\u{202e}gpj"
        );
    }

    #[test]
    fn program_header_uses_the_key_path_not_the_label() {
        // A path key: the heuristic applies and the key is the real path.
        assert_eq!(
            text(role_for_program_header(
                VERSIONED,
                "2.1.308",
                ROLE_PROGRAM_LABEL
            )),
            "claude 2.1.308"
        );
        assert!(flag(role_for_program_header(
            VERSIONED,
            "2.1.308",
            ROLE_PROGRAM_LABEL_UNVERIFIED
        )));
        assert_eq!(
            text(role_for_program_header(
                VERSIONED,
                "2.1.308",
                ROLE_PROGRAM_PATH_TAIL
            )),
            "…/versions/2.1.308"
        );
        // A bare-name key (no path known): raw, unmarked, no tail, even when
        // the NAME looks like a path-shaped lie.
        assert_eq!(
            text(role_for_program_header("curl", "curl", ROLE_PROGRAM_LABEL)),
            "curl"
        );
        assert!(!flag(role_for_program_header(
            "curl",
            "curl",
            ROLE_PROGRAM_LABEL_UNVERIFIED
        )));
        assert_eq!(
            text(role_for_program_header(
                "curl",
                "curl",
                ROLE_PROGRAM_PATH_TAIL
            )),
            ""
        );
        assert!(!flag(role_for_program_header(
            "a/versions/1.2",
            "a/versions/1.2",
            ROLE_PROGRAM_LABEL_UNVERIFIED
        )));
    }

    #[test]
    fn path_tail_cases() {
        assert_eq!(path_tail(""), "");
        assert_eq!(path_tail("/curl"), "/curl");
        assert_eq!(path_tail("/usr/curl"), "/usr/curl");
        assert_eq!(path_tail("/usr/bin/curl"), "…/bin/curl");
        assert_eq!(path_tail("/a/b/c/d/e"), "…/d/e");
        assert_eq!(path_tail("/a/b/c/"), "/a/b/c/");
        assert_eq!(path_tail("/a//b///c"), "/a//b///c");
        assert_eq!(
            path_tail("/x/ev\u{202E}il\n/b\u{0}in"),
            "…/ev\\u{202e}il\\n/b\\u{0}in"
        );
    }

    fn no_raw_unsafe_char(s: &str) -> bool {
        !s.chars().any(|c| c.is_control() || is_stripped(c))
    }

    #[test]
    fn full_path_shows_unsafe_characters_as_visible_escapes() {
        let shown = path_full_display("/a/b\u{202E}gpj.exe\n/x\0y\t\u{2028}z w");
        assert_eq!(shown, "/a/b\\u{202e}gpj.exe\\n/x\\u{0}y\\t\\u{2028}z w");
        assert!(no_raw_unsafe_char(&shown));
        assert_eq!(path_full_display(""), "");
        assert_eq!(path_full_display("/usr/bin/curl"), "/usr/bin/curl");
    }

    #[test]
    fn full_path_is_never_cut() {
        let long = format!("/{}", "a".repeat(10_000));
        assert_eq!(path_full_display(&long), long);
    }

    #[test]
    fn full_path_role_is_escaped_for_rows_and_path_headers_only() {
        let evil = "/home/u/x\u{202E}/claude/versions/9.9";
        let want = "/home/u/x\\u{202e}/claude/versions/9.9";
        assert_eq!(
            text(role_for_program_header(evil, "9.9", ROLE_PROGRAM_PATH_FULL)),
            want
        );
        assert_eq!(
            text(role_for_program_header(
                "curl",
                "curl",
                ROLE_PROGRAM_PATH_FULL
            )),
            ""
        );
    }

    #[test]
    fn header_key_with_leading_whitespace_is_still_a_path() {
        let key = format!("  {VERSIONED}");
        assert_eq!(
            text(role_for_program_header(&key, "2.1.308", ROLE_PROGRAM_LABEL)),
            "claude 2.1.308"
        );
        assert_eq!(
            text(role_for_program_header(
                &key,
                "2.1.308",
                ROLE_PROGRAM_PATH_FULL
            )),
            format!("\\u{{20}}\\u{{20}}{VERSIONED}")
        );
    }

    #[test]
    fn a_ready_app_index_repaints_every_program_role() {
        let body = include_str!("apply.rs")
            .split("fn refresh_app_icons")
            .nth(1)
            .and_then(|rest| rest.split("\n    }\n").next())
            .expect("refresh_app_icons");
        for role in [
            "ROLE_APP_ICON",
            "ROLE_PROGRAM_LABEL",
            "ROLE_PROGRAM_LABEL_UNVERIFIED",
            "ROLE_PROGRAM_PATH_TAIL",
            "ROLE_PROGRAM_PATH_FULL",
            "ROLE_GROUP_PROGRAM",
            "ROLE_GROUP_PROGRAM_TAIL",
            "ROLE_GROUP_PROGRAM_PATH",
        ] {
            assert!(body.contains(&format!("roles.append({role});")), "{role}");
        }
    }
}
