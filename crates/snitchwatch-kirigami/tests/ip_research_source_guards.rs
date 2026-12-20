//! Qt-free guards supplement the real event-driven consent probe.
use std::{fs, path::Path};

fn qml_files(dir: &Path, files: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            qml_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "qml") {
            files.push(path);
        }
    }
}

#[test]
fn research_browser_dispatch_is_confined_to_confirmed_launcher() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("qml");
    let mut files = Vec::new();
    qml_files(&root, &mut files);
    let mut dispatches = 0;
    for path in files {
        let source = fs::read_to_string(&path).unwrap();
        for line in source
            .lines()
            .filter(|line| line.contains("Qt.openUrlExternally"))
        {
            let relative = path.strip_prefix(&root).unwrap().to_str().unwrap();
            match relative {
                "IpResearchDialog.qml" => {
                    assert_eq!(line.trim(), "property var launcher: function(url) { return Qt.openUrlExternally(url); }");
                    dispatches += 1;
                }
                // Existing offline database download links are unrelated to research.
                // Freeze their literal destinations rather than exempting the file.
                "GeoDatabaseSettings.qml" => assert!([
                    "if (!Qt.openUrlExternally(\"https://db-ip.com/db/download/ip-to-city-lite\"))",
                    "if (!Qt.openUrlExternally(\"https://db-ip.com/db/download/ip-to-country-lite\"))",
                    "if (!Qt.openUrlExternally(\"https://www.maxmind.com/en/accounts/current/geoip/downloads\"))",
                ].contains(&line.trim()), "unexpected browser route: {line}"),
                _ => panic!("browser dispatch outside the reviewed launcher: {}", path.display()),
            }
        }
    }
    assert_eq!(dispatches, 1);
    let dialog = include_str!("../qml/IpResearchDialog.qml");
    assert_eq!(dialog.matches("dialog.launcher(").count(), 1);
    let confirm = dialog
        .split("function launchConfirmed() {")
        .nth(1)
        .unwrap()
        .split("onClosed:")
        .next()
        .unwrap();
    assert!(confirm.contains("dialog.launcher(result.url)"));
    let confirmation = confirm
        .find("dialog.model.confirm(")
        .expect("missing model confirmation");
    let launch = confirm
        .find("dialog.launcher(")
        .expect("missing confirmed launcher");
    assert!(confirmation < launch);
    assert!(confirm.contains("result.url !== dialog.preview.url"));
}

#[test]
fn stale_preview_clears_retry_and_retry_requires_a_preview() {
    let dialog = include_str!("../qml/IpResearchDialog.qml");
    assert!(dialog.contains("onPreviewChanged: if (preview === null) launchFailed = false"));
    let retry = dialog
        .split("objectName: \"researchRetry\"")
        .nth(1)
        .unwrap()
        .split("GuardedButton {")
        .next()
        .unwrap();
    assert!(retry.contains("visible: dialog.launchFailed && dialog.preview !== null"));
}

#[test]
fn provider_refresh_updates_stable_delegates() {
    let settings = include_str!("../qml/IpResearchSettings.qml");
    assert!(settings.contains("model: providerRows"));
    assert!(settings.contains("if (!sameIds) providerRows.clear()"));
    assert!(settings.contains("if (sameIds) providerRows.set(i, entry)"));
    assert!(!settings.contains("model: settings.providers"));
}

#[test]
fn concrete_rows_expose_the_shared_menu_without_a_context_click() {
    let row = include_str!("../qml/ConnectionRow.qml");
    let button = row
        .split(
            "objectName: row.isGroupHeader ? \"groupActionsButton\" : \"connectionActionsButton\"",
        )
        .nth(1)
        .unwrap();
    assert!(!button.contains("visible: row.isGroupHeader"));
    assert!(button.contains("row.actions.open(row, point.x, point.y)"));
    assert!(button.contains("\"Actions for this connection\""));
}
