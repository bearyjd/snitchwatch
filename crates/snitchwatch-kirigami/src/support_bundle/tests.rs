use super::*;
use snitchwatch_bridge::analysis_export::MAX_ARTIFACT_BYTES;

#[test]
fn gui_only_shape_and_consent_are_closed() {
    let root = tempfile::tempdir().unwrap();
    let crash = root.path().join("crash.log");
    let gui = root.path().join("gui.log");
    let input = "https://user:URLSECRETCANARY@canary.example.invalid/x 203.0.113.77 /srv/CANARYDIR/x\nAuthorization: Basic HEADERCANARY\npassword='QUOTEDCANARY a b'\n/home/CANARYUSER/x\n";
    std::fs::write(&crash, input).unwrap();
    std::fs::write(&gui, input).unwrap();
    let build = |options| {
        assemble(
            Bridge::Unavailable(Unavailable::NotConnected, Vec::new()),
            options,
            Metadata::default(),
            &crash,
            &gui,
            Some("/home/CANARYUSER"),
            None,
        )
        .unwrap()
    };
    let preview = build(Options::default());
    assert!(!preview.text.contains("canary.example.invalid"));
    assert!(!preview.text.contains("CANARYDIR"));
    let raw: Value = serde_json::from_str(&preview.text).unwrap();
    assert_eq!(raw["tailsIncluded"], json!([]));
    assert_eq!(raw["bridge"], json!({"unavailable":"notConnected"}));

    let preview = build(Options {
        crash: true,
        gui: true,
    });
    for forbidden in [
        "URLSECRETCANARY",
        "HEADERCANARY",
        "QUOTEDCANARY",
        "CANARYUSER",
    ] {
        assert!(!preview.text.contains(forbidden), "{forbidden}");
    }
    for expected in ["canary.example.invalid", "203.0.113.77", "/srv/CANARYDIR/x"] {
        assert!(preview.text.contains(expected), "{expected}");
    }
    let raw: Value = serde_json::from_str(&preview.text).unwrap();
    assert_eq!(raw["tailsIncluded"], json!(["crashLog", "guiLog"]));
    assert_eq!(
        raw.as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        [
            "bridge",
            "createdMs",
            "format",
            "gui",
            "howToAddDaemonLog",
            "notice",
            "omitted",
            "redaction",
            "tailsIncluded",
            "version"
        ]
    );
}

#[test]
fn exact_token_and_size_overflow_refuse_the_preview() {
    assert!(matches!(
        assemble(
            Bridge::Section(json!({"token":"TOKENCANARY"})),
            Options::default(),
            Metadata::default(),
            Path::new("/unused"),
            Path::new("/unused"),
            None,
            Some("TOKENCANARY")
        ),
        Err(BuildError::Token)
    ));
    assert!(matches!(
        encode(&json!("x".repeat(MAX_ARTIFACT_BYTES))),
        Err(BuildError::Size)
    ));
}

#[test]
fn bridge_projection_drops_unreviewed_keys_and_log_messages() {
    let raw = json!({
        "bridge": {"version":"0.1.1", "mode":"system", "capabilities":["supportBundleV1", "BAD-CAP"]},
        "daemon": {"version":"1.8", "checks":[{"kind":"daemon_reachable", "status":"ok", "detail":"SECRETDETAIL"}]},
        "profiles": {"active":"raw-network-name"},
        "history": {"databasePath":"/srv/private/history.db"},
        "logRing": [
            {"atMs":1, "level":"INFO", "target":"snitchwatch_bridge::daemon_commands",
             "file":"crates/snitchwatch-bridge/src/daemon_commands.rs", "line":1,
             "message":"daemon reply", "fields":{"notif":2, "path":"PRIVATEPATH"}},
            {"atMs":2, "level":"INFO", "target":"snitchwatch_bridge::daemon_commands",
             "file":"crates/snitchwatch-bridge/src/daemon_commands.rs", "line":2,
             "message":"PRIVATELOG", "fields":{"notif":2}},
        ],
        "unreviewed": "SECRET"
    });
    let projected = bridge_section::project(&raw).unwrap();
    let text = projected.to_string();
    for canary in [
        "BAD-CAP",
        "SECRETDETAIL",
        "raw-network-name",
        "private/history.db",
        "PRIVATEPATH",
        "PRIVATELOG",
        "SECRET",
    ] {
        assert!(!text.contains(canary), "{text}");
    }
    assert_eq!(projected["logRing"].as_array().unwrap().len(), 1);
    assert_eq!(projected["logRing"][0]["fields"]["notif"], 2);
    assert_eq!(projected["truncated"], true);
}

#[test]
fn consented_tails_keep_newest_lines_and_never_follow_redirected_files() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("gui.log");
    let input = (0..205)
        .map(|n| format!("entry-{n:03}\n"))
        .collect::<String>();
    std::fs::write(&log, input).unwrap();
    let tail = tails::read(&log, 200, None, None).unwrap();
    assert!(tail.truncated);
    let text = tail.text.unwrap();
    assert_eq!(text.lines().count(), 200);
    assert_eq!(text.lines().next(), Some("entry-005"));
    assert_eq!(text.lines().last(), Some("entry-204"));
    let link = directory.path().join("redirected.log");
    symlink(&log, &link).unwrap();
    assert_eq!(
        tails::read(&link, 200, None, None).unwrap().unavailable,
        Some("unreadable")
    );
}
