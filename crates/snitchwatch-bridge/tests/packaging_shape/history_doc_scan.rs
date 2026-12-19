//! Scanners behind the history doc guard, kept pure (strings in, findings out)
//! so each one is proven against in-memory mutations that must fail it.

pub const DIR: &str = "/var/lib/snitchwatch/history";

/// `(rm commands seen, offending lines)` for every `rm` in `text`.
pub fn rm_violations(text: &str, allowed_dir: &str) -> (usize, Vec<String>) {
    // Stand-in with the behaviour of the #469 guard.
    let mut seen = 0;
    let mut bad = Vec::new();
    for line in text.lines().filter(|l| l.trim_start().starts_with("sudo rm")) {
        seen += 1;
        if !line.contains(allowed_dir) || line.trim_end().ends_with("/var/lib/snitchwatch") {
            bad.push(line.to_string());
        }
    }
    (seen, bad)
}

/// Production source files reachable from `mod.rs`, as `(name, text)`.
pub fn production_files(read: &dyn Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    // Stand-in: the root only.
    vec![("mod.rs".to_string(), read("mod.rs").expect("mod.rs"))]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bad(text: &str) -> Vec<String> {
        let (seen, bad) = rm_violations(text, DIR);
        assert!(seen > 0, "no rm command recognised in {text:?}");
        bad
    }

    #[test]
    fn the_documented_rm_forms_pass() {
        for ok in [
            "sudo rm -r -- /var/lib/snitchwatch/history",
            "rm -r /var/lib/snitchwatch/history",
            "sudo rm -rf -- /var/lib/snitchwatch/history/",
            "sudo rm -r -- \"/var/lib/snitchwatch/history\"",
            "sudo rm -r \\\n  -- /var/lib/snitchwatch/history",
        ] {
            assert!(bad(ok).is_empty(), "wrongly flagged: {ok}");
        }
    }

    #[test]
    fn every_dangerous_rm_variant_fails() {
        for mutant in [
            "sudo rm -r -- /var/lib/snitchwatch",
            "rm -r /var/lib/snitchwatch",
            "sudo rm -rf /var/lib/snitchwatch/",
            "sudo rm -rf /var/lib/snitchwatch/history/..",
            "sudo rm -rf /var/lib/snitchwatch/history/../*",
            "sudo rm -rf /var/lib/snitchwatch/history/./..",
            "sudo rm -rf /var/lib/snitchwatch/history/*",
            "sudo rm -r -- /var/lib/snitchwatch/history /var/lib/snitchwatch",
            "sudo rm -rf -- /var/lib/snitchwatch/history && sudo rm -rf /var/lib/snitchwatch",
            "sudo rm -rf -- /var/lib/snitchwatch/history; rm -rf /var/lib/snitchwatch",
            "sudo rm -r \\\n  -- /var/lib/snitchwatch",
            "sudo sh -c 'rm -rf /var/lib/snitchwatch'",
            "sudo /usr/bin/rm -rf /var/lib/snitchwatch",
            "sudo rm -rf \"/var/lib/snitchwatch\"",
            "sudo rm -rf",
            "sudo rm -rf -- /var/lib/snitchwatch/history/history.db",
            "sudo rmdir /var/lib/snitchwatch",
            "sudo rm -rf /var/lib/snitchwatch/history\\\n/..",
        ] {
            assert!(!bad(mutant).is_empty(), "guard missed: {mutant}");
        }
    }

    fn tree<'a>(files: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            files
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, t)| t.to_string())
        }
    }

    fn names(files: &[(&str, &str)]) -> Vec<String> {
        let mut n: Vec<String> = production_files(&tree(files))
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        n.sort();
        n
    }

    #[test]
    fn production_files_follow_mod_and_path_declarations_not_cfg_test() {
        let files = [
            (
                "mod.rs",
                "pub mod a;\n#[cfg(test)]\nmod a_tests;\n#[cfg(test)]\npub(crate) mod helper;\nmod b;\n",
            ),
            ("a.rs", "#[path = \"a_nested.rs\"]\nmod nested;\n#[cfg(test)]\n#[path = \"a_nested_tests.rs\"]\nmod nested_tests;\n"),
            ("a_nested.rs", "const A: &str = \"live\";\n"),
            ("a_nested_tests.rs", "const A: &str = \"stale\";\n"),
            ("a_tests.rs", "const A: &str = \"stale\";\n"),
            ("helper.rs", "const A: &str = \"stale\";\n"),
            ("b.rs", "const B: &str = \"live\";\n"),
        ];
        assert_eq!(names(&files), ["a.rs", "a_nested.rs", "b.rs", "mod.rs"]);
    }

    #[test]
    fn an_inline_test_module_does_not_count_as_production() {
        let files = [
            ("mod.rs", "mod a;\n"),
            (
                "a.rs",
                "const LIVE: &str = \"live\";\n#[cfg(test)]\nmod tests {\n    const S: &str = \"stale\";\n}\n",
            ),
        ];
        let all: String = production_files(&tree(&files))
            .into_iter()
            .map(|(_, t)| t)
            .collect();
        assert!(all.contains("\"live\"") && !all.contains("stale"));
    }
}
