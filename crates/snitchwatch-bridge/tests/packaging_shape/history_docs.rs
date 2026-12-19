//! Doc guard for connection history's on-disk footprint (history PR 15).
//!
//! The paths, unit names and file names the docs give are *derived* here from
//! the code and the shipped unit files, then required in the docs, so a rename
//! in either place, or a path deleted from a doc, fails `just package-check`.
//! Assertions are on paths, unit names and ordered markers (numbered list
//! items, lines of one command block), not prose. The scanners themselves are
//! proven against mutations in `history_doc_scan.rs`.

use snitchwatch_bridge::history::{DB_FILE, DIR_NAME, SETTINGS_FILE, SYSTEM_STATE_DIR};

use super::history_doc_scan::{
    fenced_blocks, logical_lines, numbered_item, production_files, rm_violations, rs_paths,
};
use super::{read, workspace_file};

const INTEGRATION: &str = "docs/packaging/system-bridge-integration.md";
const RUNBOOK: &str = "docs/RUNBOOK.md";
const ENV_DOC: &str = "docs/ENV.md";
const SERVICE: &str = "packaging/system/snitchwatch-system-bridge.service";
const GUI_SOCKET: &str = "packaging/system/snitchwatch-system-bridge-gui.socket";
const SECTION: &str = "## Connection history on disk";
const RUNBOOK_SECTION: &str = "## Connection history: real-host check";
const UNITS: [&str; 3] = [
    "snitchwatch-system-bridge-grpc.socket",
    "snitchwatch-system-bridge-gui.socket",
    "snitchwatch-system-bridge.service",
];

/// The body of the section that starts with `heading` (`## ` or `### `), up to
/// the next heading of the same or a higher level. A missing section fails here,
/// with its name.
fn section(rel: &str, heading: &str) -> String {
    let body = read(rel);
    let start = body
        .find(&format!("\n{heading}\n"))
        .unwrap_or_else(|| panic!("{rel} has no section {heading:?}"));
    let rest = &body[start + 1 + heading.len()..];
    let level = heading.chars().take_while(|c| *c == '#').count();
    let ends_here = |line: &str| {
        let hashes = line.chars().take_while(|c| *c == '#').count();
        (1..=level).contains(&hashes) && line[hashes..].starts_with(' ')
    };
    let mut end = rest.len();
    let mut offset = 0;
    let mut fenced = false;
    for line in rest.split_inclusive('\n') {
        // A `# comment` inside a code block is not a heading.
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if !fenced && ends_here(line) {
            end = offset;
            break;
        }
        offset += line.len();
    }
    rest[..end].to_string()
}

fn unit_value(rel: &str, key: &str) -> Vec<String> {
    read(rel)
        .lines()
        .map(str::trim)
        .filter_map(|line| line.strip_prefix(&format!("{key}=")))
        .map(str::to_string)
        .collect()
}

fn history_dir() -> String {
    format!("{SYSTEM_STATE_DIR}/{DIR_NAME}")
}

/// The production source files under `src/history/` (see `production_files`).
fn history_sources() -> Vec<(String, String)> {
    let dir = workspace_file("crates/snitchwatch-bridge/src/history");
    production_files(&|name| std::fs::read_to_string(dir.join(name)).ok())
}

#[test]
fn the_unit_contract_the_history_docs_rely_on_has_no_extra_writable_path() {
    assert_eq!(
        unit_value(SERVICE, "ReadWritePaths"),
        ["/run/snitchwatch-auth"],
        "history must not need a new writable path; StateDirectory= is its home"
    );
    assert_eq!(unit_value(SERVICE, "StateDirectory"), ["snitchwatch"]);
    assert_eq!(unit_value(SERVICE, "StateDirectoryMode"), ["0700"]);
    assert_eq!(unit_value(SERVICE, "ProtectSystem"), ["strict"]);
    // The documented path is the unit's StateDirectory, not a separate claim.
    assert_eq!(SYSTEM_STATE_DIR, "/var/lib/snitchwatch");
    assert_eq!(
        format!("/var/lib/{}", unit_value(SERVICE, "StateDirectory")[0]),
        SYSTEM_STATE_DIR
    );
}

#[test]
fn history_paths_are_documented_in_every_place_that_names_them() {
    let dir = history_dir();
    let section_body = section(INTEGRATION, SECTION);
    for expected in [
        format!("{dir}/"),
        format!("{dir}/{DB_FILE}"),
        format!("{dir}/{SETTINGS_FILE}"),
        "StateDirectory=snitchwatch".to_string(),
        "StateDirectoryMode=0700".to_string(),
        "STATE_DIRECTORY".to_string(),
        "SNITCHWATCH_STATE_DIR".to_string(),
        "ReadWritePaths=/run/snitchwatch-auth".to_string(),
    ] {
        assert!(
            section_body.contains(&expected),
            "{INTEGRATION} {SECTION:?} must mention {expected}"
        );
    }
    let runbook = read(RUNBOOK);
    assert!(
        runbook.contains(&format!("{dir}/")),
        "{RUNBOOK} must name {dir}/"
    );
    assert!(
        read(ENV_DOC).contains(&format!("<state dir>/{DIR_NAME}")),
        "{ENV_DOC} must say history follows the state directory"
    );
}

#[test]
fn documented_history_file_names_exist_in_the_code() {
    let section_body = section(INTEGRATION, SECTION);
    let sources = history_sources();
    let source: String = sources.iter().map(|(_, text)| text.as_str()).collect();
    for name in [
        DB_FILE,
        SETTINGS_FILE,
        "history.lock",
        "history.db.deleting",
        "history.db.new",
        "history.db-journal",
    ] {
        assert!(
            section_body.contains(name),
            "{SECTION:?} must document {name}"
        );
        assert!(
            source.contains(&format!("\"{name}\"")),
            "{name} is documented but no longer a literal in the production code of src/history/"
        );
    }
}

#[test]
fn every_sqlite_sidecar_the_code_refuses_is_documented() {
    let section_body = section(INTEGRATION, SECTION);
    let sources = history_sources();
    let (_, files) = sources
        .iter()
        .find(|(name, _)| name == "control_files.rs")
        .expect("control_files.rs is a production history module");
    let declaration = files
        .split("const SIDECARS")
        .nth(1)
        .and_then(|rest| rest.split(';').nth(1))
        .expect("SIDECARS declaration");
    let sidecars: Vec<&str> = declaration.split('"').skip(1).step_by(2).collect();
    assert!(!sidecars.is_empty(), "no SIDECARS literals found");
    for sidecar in sidecars {
        let suffix = sidecar.strip_prefix(DB_FILE).unwrap_or(sidecar);
        assert!(
            section_body.contains(suffix),
            "{SECTION:?} must mention the {sidecar} sidecar ({suffix})"
        );
    }
}

#[test]
fn cited_source_files_are_repo_paths_that_exist() {
    let cited = rs_paths(&section(INTEGRATION, SECTION));
    assert!(!cited.is_empty(), "the file table cites its sources");
    for path in cited {
        assert!(
            path.starts_with("crates/") && workspace_file(&path).exists(),
            "{INTEGRATION} cites {path}: write the repo-relative path of an existing file"
        );
    }
}

#[test]
fn the_backup_recipe_excludes_history_and_only_history() {
    let section_body = section(INTEGRATION, SECTION);
    let dir = history_dir();
    let excludes: Vec<&str> = section_body
        .lines()
        .filter(|line| line.contains("--exclude"))
        .collect();
    assert!(
        excludes.iter().any(|line| line.contains(&dir)),
        "the recipe must exclude {dir}"
    );
    for line in &excludes {
        assert!(
            !line.contains(SYSTEM_STATE_DIR) || line.contains(&dir),
            "an exclude must not drop the whole state directory (blocklists, profiles): {line}"
        );
    }
}

#[test]
fn the_multi_user_note_names_the_gui_group_from_the_socket_unit() {
    let groups = unit_value(GUI_SOCKET, "SocketGroup");
    assert_eq!(groups, ["snitchwatch-ui"]);
    let section_body = section(INTEGRATION, SECTION);
    assert!(
        section_body.contains(&format!("`{}`", groups[0])),
        "the multi-user note must name {}",
        groups[0]
    );
    assert!(
        section_body.contains(&format!("SocketGroup={}", groups[0])),
        "the note must tie the group to the unit's SocketGroup="
    );
}

#[test]
fn uninstall_order_is_disable_delete_then_gui_and_never_removes_the_state_directory() {
    let removal = section(INTEGRATION, "### Removing history, and uninstalling");
    let item =
        |n| numbered_item(&removal, n).unwrap_or_else(|| panic!("numbered item {n} missing"));
    assert!(item(1).contains("Disable recording"), "step 1 is disable");
    assert!(item(2).contains("Delete history"), "step 2 is delete");
    assert!(
        item(3).contains("flatpak uninstall"),
        "step 3 removes the GUI"
    );

    for unit in UNITS {
        assert!(
            workspace_file(&format!("packaging/system/{unit}")).exists(),
            "{unit} is no longer shipped; update the docs"
        );
    }

    // Every rm in the history section, prose and code, only ever names the
    // history directory.
    let dir = history_dir();
    let (seen, offending) = rm_violations(&section(INTEGRATION, SECTION), &dir);
    assert!(seen > 0, "the manual removal command is missing");
    assert!(
        offending.is_empty(),
        "rm may only remove exactly {dir}, never the state directory: {offending:?}"
    );

    // The recipe is one command block, in this order: stop, check stopped, rm,
    // start the sockets, check they are active.
    let blocks: Vec<String> = fenced_blocks(&removal)
        .into_iter()
        .filter(|block| rm_violations(block, &dir).0 > 0)
        .collect();
    assert_eq!(blocks.len(), 1, "one command block holds the removal");
    let lines = logical_lines(&blocks[0]);
    let first = |pred: &dyn Fn(&str) -> bool, from: usize| {
        (from..lines.len())
            .find(|&i| pred(&lines[i]))
            .unwrap_or_else(|| panic!("no matching command after line {from}: {lines:?}"))
    };
    let stop = first(&|l| l.contains("systemctl stop"), 0);
    let stopped = first(&|l| l.contains("systemctl is-active"), stop);
    let rm = first(&|l| rm_violations(l, &dir).0 > 0, stopped);
    let start = first(&|l| l.contains("systemctl start"), rm);
    let running = first(&|l| l.contains("systemctl is-active"), start);
    for unit in UNITS {
        assert!(lines[stop].contains(unit), "the stop must name {unit}");
        assert!(
            lines[stopped].contains(unit),
            "the stop check must name {unit}"
        );
    }
    for unit in &UNITS[..2] {
        assert!(lines[start].contains(unit), "the start must name {unit}");
        assert!(
            lines[running].contains(unit),
            "the check after start must name {unit}"
        );
    }
}

#[test]
fn the_runbook_has_the_history_check_and_issue_entries() {
    let body = section(RUNBOOK, RUNBOOK_SECTION);
    let dir = history_dir();
    for expected in [
        dir.as_str(),
        "0700",
        "0600",
        "snitchwatch",
        "ReadWritePaths=/run/snitchwatch-auth",
        SECTION.trim_start_matches("## "),
        "systemctl is-active",
        UNITS[0],
        UNITS[1],
    ] {
        assert!(
            body.contains(expected),
            "{RUNBOOK} {RUNBOOK_SECTION:?} must mention {expected}"
        );
    }
    let (_, offending) = rm_violations(&body, &dir);
    assert!(
        offending.is_empty(),
        "runbook rm outside the history dir: {offending:?}"
    );
    // The Common issues table points from "history still recording" to the doc.
    let heading = SECTION.trim_start_matches("## ");
    assert!(
        read(RUNBOOK)
            .lines()
            .any(|l| l.starts_with('|') && l.contains(&dir) && l.contains(heading)),
        "a Common issues row must name {dir} and point to {heading:?}"
    );
}
