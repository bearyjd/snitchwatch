//! Doc guard for connection history's on-disk footprint (history PR 15).
//!
//! The paths, unit names and file names the docs give are *derived* here from
//! the code and the shipped unit files, then required in the docs, so a rename
//! in either place, or a path deleted from a doc, fails `just package-check`.
//! Assertions are on paths, unit names and a few ordered markers, not prose.

use snitchwatch_bridge::history::{DB_FILE, DIR_NAME, SETTINGS_FILE, SYSTEM_STATE_DIR};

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

/// The body of the `## ` section that starts with `heading`, up to the next
/// `## ` heading. A section that is missing fails here, with its name.
fn section(rel: &str, heading: &str) -> String {
    let body = read(rel);
    let start = body
        .find(&format!("\n{heading}\n"))
        .unwrap_or_else(|| panic!("{rel} has no section {heading:?}"));
    let rest = &body[start + 1 + heading.len()..];
    let end = rest.find("\n## ").unwrap_or(rest.len());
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

/// Every production source file under `src/history/`, concatenated.
fn history_source() -> String {
    let dir = workspace_file("crates/snitchwatch-bridge/src/history");
    let mut all = String::new();
    for entry in std::fs::read_dir(&dir).expect("history source dir") {
        let path = entry.expect("entry").path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        // Production code only: a stale literal in a test must not satisfy the guard.
        let test_file = name.ends_with("_tests.rs")
            || ["tests.rs", "test_support.rs", "reader_fixture.rs"].contains(&name);
        if name.ends_with(".rs") && !test_file {
            all.push_str(&std::fs::read_to_string(&path).expect("read history source"));
        }
    }
    all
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
    let source = history_source();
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
            "{name} is documented but no longer a literal in src/history/"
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
        section_body.contains("all users' history"),
        "the note must say the store is shared, not per user"
    );
    assert!(
        section_body.contains("read, enable, disable, clear and delete"),
        "the note must list what a group member can do"
    );
}

#[test]
fn uninstall_order_is_disable_delete_then_gui_and_never_removes_the_state_directory() {
    let section_body = section(INTEGRATION, SECTION);
    let at = |needle: &str| {
        section_body
            .find(needle)
            .unwrap_or_else(|| panic!("{SECTION:?} lacks {needle:?}"))
    };
    assert!(
        at("Disable recording") < at("Delete history")
            && at("Delete history") < at("Remove the Flatpak"),
        "order must be: disable, delete, then remove the GUI"
    );

    for unit in UNITS {
        assert!(
            workspace_file(&format!("packaging/system/{unit}")).exists(),
            "{unit} is no longer shipped; update the docs"
        );
    }
    let stop = section_body
        .lines()
        .find(|line| line.contains("systemctl stop"))
        .expect("a systemctl stop command");
    for unit in UNITS {
        assert!(stop.contains(unit), "the stop command must name {unit}");
    }
    assert!(
        section_body.contains("systemctl is-active"),
        "the stop must be checked"
    );

    let dir = history_dir();
    let rm_lines: Vec<(usize, &str)> = section_body
        .lines()
        .enumerate()
        .filter(|(_, line)| line.trim_start().starts_with("sudo rm"))
        .collect();
    assert!(
        !rm_lines.is_empty(),
        "the manual removal command is missing"
    );
    let stop_line = section_body
        .lines()
        .position(|line| line.contains("systemctl stop"))
        .unwrap();
    for (index, line) in rm_lines {
        assert!(line.contains(&dir), "rm must target {dir}: {line}");
        assert!(
            !line.trim_end().ends_with(SYSTEM_STATE_DIR),
            "rm must never target the whole state directory: {line}"
        );
        assert!(index > stop_line, "rm must come after the stop");
    }
    assert!(
        section_body.contains("comes back off"),
        "restoring must say history is off again"
    );
    assert!(
        section_body.contains("no per-user unit"),
        "the per-user shape is a manual dev start since #35"
    );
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
        "Connection history on disk",
    ] {
        assert!(
            body.contains(expected),
            "{RUNBOOK} {RUNBOOK_SECTION:?} must mention {expected}"
        );
    }
    let runbook = read(RUNBOOK);
    assert!(
        runbook.contains("removing the Flatpak GUI does not stop recording"),
        "the Common issues table must say removing the GUI does not stop recording"
    );
}
