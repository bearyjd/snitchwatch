//! Scanners behind the history doc guard, kept pure (strings in, findings out)
//! so each one is proven against in-memory mutations that must fail it.

pub const DIR: &str = "/var/lib/snitchwatch/history";

/// Lines with `\` continuations joined, so a command split over lines is one.
pub fn logical_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut carry = String::new();
    for line in text.lines() {
        match line.trim_end().strip_suffix('\\') {
            Some(head) => {
                carry.push_str(head);
                carry.push(' ');
            }
            None => {
                carry.push_str(line);
                out.push(std::mem::take(&mut carry));
            }
        }
    }
    if !carry.is_empty() {
        out.push(carry);
    }
    out
}

fn bare(token: &str) -> &str {
    token.trim_matches(|c| matches!(c, '`' | '"' | '\'' | '(' | ')' | ';'))
}

/// `(rm commands seen, offending lines)` for every `rm`, `rmdir` and `unlink`
/// command in `text`. A command is fine only if it has at least one path and
/// every path is exactly `allowed_dir` (one trailing `/` allowed): `..`, `*`,
/// `.`, a second path, the state directory or no path are all violations.
pub fn rm_violations(text: &str, allowed_dir: &str) -> (usize, Vec<String>) {
    let mut seen = 0;
    let mut offending = Vec::new();
    for line in logical_lines(text) {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let mut i = 0;
        while i < tokens.len() {
            let word = bare(tokens[i]);
            let name = word.rsplit('/').next().unwrap_or(word);
            if !matches!(name, "rm" | "rmdir" | "unlink") {
                i += 1;
                continue;
            }
            seen += 1;
            let mut paths = Vec::new();
            let mut options_done = false;
            i += 1;
            while i < tokens.len() && !matches!(tokens[i], "&&" | "||" | "|" | ";") {
                let arg = bare(tokens[i]);
                if arg == "--" {
                    options_done = true;
                } else if options_done || !arg.starts_with('-') {
                    paths.push(arg);
                }
                // A `;` glued to the last word ends the command too.
                if tokens[i].ends_with(';') {
                    break;
                }
                i += 1;
            }
            let ok = !paths.is_empty()
                && paths
                    .iter()
                    .all(|p| p.strip_suffix('/').unwrap_or(p) == allowed_dir);
            if !ok {
                offending.push(line.trim().to_string());
            }
        }
    }
    (seen, offending)
}

/// The text of each fenced code block, fences excluded.
pub fn fenced_blocks(text: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            match current.take() {
                Some(done) => blocks.push(done),
                None => current = Some(String::new()),
            }
        } else if let Some(open) = current.as_mut() {
            open.push_str(line);
            open.push('\n');
        }
    }
    blocks
}

/// Item `n` of a numbered list (`n. ...` at the start of a line), with its
/// indented continuation lines, up to a blank line or the next item.
pub fn numbered_item(text: &str, n: usize) -> Option<String> {
    let marker = format!("{n}. ");
    let mut lines = text.lines().skip_while(|l| !l.starts_with(&marker));
    let mut item = lines.next()?.to_string();
    for line in lines {
        let next_item = line
            .split_once(". ")
            .is_some_and(|(d, _)| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()));
        if line.trim().is_empty() || next_item {
            break;
        }
        item.push('\n');
        item.push_str(line);
    }
    Some(item)
}

/// Backticked tokens that name a Rust source file (`...rs`, optionally with a
/// `:line` suffix), as written.
pub fn rs_paths(text: &str) -> Vec<String> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .map(|t| t.split(':').next().unwrap_or(t).trim())
        .filter(|t| t.ends_with(".rs") && !t.contains(' '))
        .map(str::to_string)
        .collect()
}

/// One `mod NAME;` declaration of a source file.
struct ModDecl {
    file: String,
    test_only: bool,
}

fn test_gate(attr: &str) -> bool {
    attr.starts_with("#[cfg(") && attr.contains("test") && !attr.contains("not(test")
}

/// The `mod NAME;` declarations in `text`, resolved to a file name relative to
/// the history directory (`#[path]` wins, else `NAME.rs`).
fn declarations(text: &str) -> Vec<ModDecl> {
    let (mut test_only, mut path) = (false, None::<String>);
    let mut out = Vec::new();
    for line in text.lines().map(str::trim) {
        let rest = line
            .strip_prefix("pub(crate) ")
            .or_else(|| line.strip_prefix("pub(super) "))
            .or_else(|| line.strip_prefix("pub "))
            .unwrap_or(line);
        if test_gate(line) {
            test_only = true;
        } else if let Some(p) = line.strip_prefix("#[path = \"") {
            path = p.split('"').next().map(str::to_string);
        } else if line.starts_with("#[") || line.starts_with("//") || line.is_empty() {
            // another attribute or a comment: the flags carry on
        } else {
            if let Some(name) = rest.strip_prefix("mod ").and_then(|r| r.strip_suffix(';')) {
                out.push(ModDecl {
                    file: path.take().unwrap_or_else(|| format!("{name}.rs")),
                    test_only,
                });
            }
            (test_only, path) = (false, None);
        }
    }
    out
}

/// Text of `source` with a trailing inline `#[cfg(test)] mod x {` block removed.
fn without_inline_tests(source: &str) -> String {
    let lines: Vec<&str> = source.lines().collect();
    let cut = (0..lines.len().saturating_sub(1)).find(|&i| {
        test_gate(lines[i].trim())
            && lines[i + 1].trim_start().starts_with("mod ")
            && lines[i + 1].trim_end().ends_with('{')
    });
    lines[..cut.unwrap_or(lines.len())].join("\n")
}

/// Production source files reachable from `mod.rs`, as `(name, text)`: a file
/// counts when a chain of `mod` declarations none of which is
/// `#[cfg(test)]`-gated leads to it, which is the compiler's own rule and needs
/// no list of helper files. `read` maps a file name to its text.
pub fn production_files(read: &dyn Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    let mut queue = vec!["mod.rs".to_string()];
    while let Some(name) = queue.pop() {
        if found.iter().any(|(n, _)| *n == name) {
            continue;
        }
        let text = read(&name).unwrap_or_else(|| panic!("module file {name} does not exist"));
        queue.extend(
            declarations(&text)
                .into_iter()
                .filter(|d| !d.test_only)
                .map(|d| d.file),
        );
        found.push((name, without_inline_tests(&text)));
    }
    found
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

    #[test]
    fn numbered_items_are_found_by_their_marker_not_by_a_phrase() {
        let text = "Earlier prose says Delete history first.\n\n1. Disable it.\n2. Delete history\n   and confirm.\n3. Remove the GUI.\n\n4. not part of it\n";
        assert_eq!(numbered_item(text, 1).unwrap(), "1. Disable it.");
        assert_eq!(
            numbered_item(text, 2).unwrap(),
            "2. Delete history\n   and confirm."
        );
        assert_eq!(numbered_item(text, 3).unwrap(), "3. Remove the GUI.");
        assert!(numbered_item(text, 5).is_none());
    }

    #[test]
    fn rs_paths_and_fenced_blocks_extract_what_the_guards_check() {
        assert_eq!(
            rs_paths("| `a/b.rs`; `sqlite_file.rs` | `x.rs:49` | `not a path.rs` | `Cargo.toml` |"),
            ["a/b.rs", "sqlite_file.rs", "x.rs"]
        );
        let doc = "prose\n```bash\none\ntwo\n```\nmore\n```\nthree\n```\n";
        assert_eq!(fenced_blocks(doc), ["one\ntwo\n", "three\n"]);
    }
}
