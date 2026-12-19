//! Contracts for the socket-activated system-bridge overlay.
//!
//! Most are file-shape tests; the stager tests execute its safe, temporary
//! image-root path. CI does not own a system manager, so a real Bazzite VM
//! still verifies activation and Flatpak group handling.

use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::process::Command;

use sha2::{Digest, Sha256};
use tempfile::tempdir;

fn file(rel: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

fn active_lines(body: &str) -> Vec<&str> {
    body.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with(';'))
        .collect()
}

#[test]
fn runtime_parents_are_root_owned_and_not_replaceable() {
    let body = file("packaging/system/snitchwatch.conf");
    let lines = active_lines(&body);
    assert!(lines.contains(&"d /run/snitchwatch 0711 root root -"));
    assert!(lines.contains(&"d /run/snitchwatch-auth 2750 snitchwatch snitchwatch-ui -"));
}

#[test]
fn system_sockets_have_distinct_named_privilege_boundaries() {
    let grpc_body = file("packaging/system/snitchwatch-system-bridge-grpc.socket");
    let grpc = active_lines(&grpc_body);
    for expected in [
        "ListenStream=/run/snitchwatch/opensnitchd.sock",
        "SocketUser=root",
        "SocketGroup=root",
        "SocketMode=0600",
        "FileDescriptorName=grpc",
        "Service=snitchwatch-system-bridge.service",
        "Accept=no",
        "WantedBy=sockets.target",
    ] {
        assert!(grpc.contains(&expected), "gRPC socket missing {expected}");
    }

    let gui_body = file("packaging/system/snitchwatch-system-bridge-gui.socket");
    let gui = active_lines(&gui_body);
    for expected in [
        "ListenStream=/run/snitchwatch/bridge.sock",
        "SocketUser=root",
        "SocketGroup=snitchwatch-ui",
        "SocketMode=0660",
        "FileDescriptorName=gui",
        "Service=snitchwatch-system-bridge.service",
        "Accept=no",
        "WantedBy=sockets.target",
    ] {
        assert!(gui.contains(&expected), "GUI socket missing {expected}");
    }
}

#[test]
fn service_is_unprivileged_socket_activation_only() {
    let service_body = file("packaging/system/snitchwatch-system-bridge.service");
    let lines = active_lines(&service_body);
    for expected in [
        "User=snitchwatch",
        "Group=snitchwatch",
        "Environment=SNITCHWATCH_SYSTEM_BRIDGE=1",
        "Environment=SNITCHWATCH_WS_SOCKET=/run/snitchwatch/bridge.sock",
        "Environment=SNITCHWATCH_WS_TOKEN_PATH=/run/snitchwatch-auth/token",
        "Environment=HOME=/var/lib/snitchwatch",
        "Environment=XDG_STATE_HOME=/var/lib",
        "Sockets=snitchwatch-system-bridge-grpc.socket snitchwatch-system-bridge-gui.socket",
        "StateDirectory=snitchwatch",
        "StateDirectoryMode=0700",
        "NoNewPrivileges=true",
        "CapabilityBoundingSet=",
        "ProtectSystem=strict",
        "ProtectHome=true",
        "PrivateTmp=true",
        "PrivateDevices=true",
        "ProtectKernelTunables=true",
        "ProtectKernelModules=true",
        "ProtectControlGroups=true",
        "RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6",
        "ReadWritePaths=/run/snitchwatch-auth",
        // PR #166 L1: under `deny`, a crash loop must not leave the bridge
        // (and with it the socket) failed for good.
        "StartLimitIntervalSec=0",
    ] {
        assert!(lines.contains(&expected), "service missing {expected}");
    }
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("SNITCHWATCH_GRPC_BIND")),
        "the system service must not retain a TCP gRPC fallback"
    );
}

/// PR 10b: the retention reduction compares the wall clock with a steady one
/// from the moment the bridge starts, so a first NTP step after that would
/// refuse reductions until a restart. Order after the time sync target (as
/// systemd.special advises for services that need correct time) without
/// pulling it in, so a machine with no sync service starts as before.
#[test]
fn service_starts_after_the_clock_is_synchronised_without_waiting_for_it() {
    let body = file("packaging/system/snitchwatch-system-bridge.service");
    let lines = active_lines(&body);
    assert!(
        lines.contains(&"After=time-sync.target"),
        "the service must order after time-sync.target"
    );
    assert!(
        !lines
            .iter()
            .any(|l| (l.starts_with("Wants=") || l.starts_with("Requires="))
                && l.contains("time-sync")),
        "time-sync.target is ordered after, never pulled in"
    );
}

/// Issue #45: both bridge units cap the bridge's memory, so a hostile or
/// oversized blocklist can't take the desktop down with it.
#[test]
fn both_bridge_units_cap_memory() {
    let unit = "packaging/system/snitchwatch-system-bridge.service";
    let body = file(unit);
    let lines = active_lines(&body);
    assert!(
        lines.contains(&"MemoryMax=512M"),
        "{unit} missing MemoryMax=512M"
    );
}

#[test]
fn sysusers_and_stager_keep_enrollment_and_install_offline() {
    let users_body = file("packaging/system/snitchwatch.conf.sysusers");
    let users = active_lines(&users_body);
    for expected in [
        "g snitchwatch -",
        "g snitchwatch-ui -",
        "u snitchwatch -:snitchwatch \"Snitchwatch bridge service account\" /var/lib/snitchwatch",
    ] {
        assert!(
            users.contains(&expected),
            "sysusers file missing {expected}"
        );
    }

    let stage = file("packaging/system/stage.sh");
    for expected in [
        "usage: $0 DEST BINARY SHA256",
        "DEST must be a staging root, not /",
        "cannot resolve BINARY",
        "BINARY SHA256 does not match the verified value",
        "SNITCHWATCH_SYSTEM_BRIDGE=1",
        "usr/lib/systemd/system/snitchwatch-system-bridge.service",
        "usr/lib/tmpfiles.d/snitchwatch.conf",
        "usr/lib/sysusers.d/snitchwatch.conf",
        "etc/opensnitchd/rules/$fetch_rule",
    ] {
        assert!(stage.contains(expected), "stage.sh missing {expected}");
    }
    for forbidden in ["systemctl", "sudo", "rpm-ostree", "flatpak"] {
        assert!(
            !stage.contains(forbidden),
            "stage.sh must not mutate live system state ({forbidden})"
        );
    }
}

fn stage_script() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/system/stage.sh")
}

#[test]
fn stager_rejects_root_after_canonicalization_before_running_binary() {
    let dir = tempdir().unwrap();
    let root_link = dir.path().join("root-link");
    symlink("/", &root_link).unwrap();

    for alias in ["/", "/.", "/tmp/../", root_link.to_str().unwrap()] {
        let result = Command::new("bash")
            .arg(stage_script())
            .arg(alias)
            // This deliberately is not executable: the canonical root guard
            // must run before a binary is inspected or invoked.
            .arg(dir.path().join("not-a-binary"))
            .arg("0".repeat(64))
            .output()
            .unwrap();
        assert!(!result.status.success(), "root alias {alias} must fail");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("DEST must be a staging root, not /"),
            "root alias {alias} failed for the wrong reason: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

#[test]
fn stager_accepts_a_canonical_nonroot_destination_and_only_stages_files() {
    let dir = tempdir().unwrap();
    let binary = dir.path().join("new bridge binary");
    std::fs::write(
        &binary,
        "#!/bin/sh\nif [ \"$1\" = --help ]; then echo SNITCHWATCH_SYSTEM_BRIDGE=1; exit 0; fi\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    let digest = format!("{:x}", Sha256::digest(std::fs::read(&binary).unwrap()));
    let destination = dir.path().join("image/../image-root");

    let result = Command::new("bash")
        .arg(stage_script())
        .arg(&destination)
        .arg(&binary)
        .arg(digest)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "stage should succeed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let root = dir.path().join("image-root");
    assert!(root.join("usr/bin/snitchwatch-bridge-cli").is_file());
    assert!(root
        .join("usr/lib/systemd/system/snitchwatch-system-bridge.service")
        .is_file());
    assert!(root.join("usr/lib/tmpfiles.d/snitchwatch.conf").is_file());
    assert!(root.join("usr/lib/sysusers.d/snitchwatch.conf").is_file());

    // #35: the daemon's drop-in ships with the socket it dials.
    let drop_in =
        root.join("usr/lib/systemd/system/opensnitch.service.d/snitchwatch-system-bridge.conf");
    assert_eq!(
        std::fs::metadata(&drop_in).unwrap().permissions().mode() & 0o7777,
        0o644
    );
    let drop_in = std::fs::read_to_string(&drop_in).unwrap();
    let drop_in: Vec<&str> = drop_in.lines().map(str::trim).collect();
    // PR #166 M1, owner decision: a failed socket must not keep the daemon
    // from starting and applying its DefaultAction: Wants=, not Requires=,
    // and a working directory that may be missing.
    for line in [
        "Wants=snitchwatch-system-bridge-grpc.socket",
        "After=snitchwatch-system-bridge-grpc.socket",
        "WorkingDirectory=-/run/snitchwatch",
    ] {
        assert!(drop_in.contains(&line), "drop-in missing {line}");
    }
    assert!(
        !drop_in.iter().any(|l| l.starts_with("Requires=")),
        "the daemon must start without the socket"
    );

    // PR #166 H1: the config that dials the socket ships with it.
    let config = root.join("etc/opensnitchd/default-config.json");
    assert_eq!(
        std::fs::metadata(&config).unwrap().permissions().mode() & 0o7777,
        0o644
    );
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        file("packaging/system/opensnitchd-default-config.json")
    );

    // The packaged fetch rule: the bluebuild image's exact bytes, 0644.
    let rule_path = "etc/opensnitchd/rules/000-snitchwatch-bridge-fetch.json";
    let staged = root.join(rule_path);
    assert_eq!(
        std::fs::metadata(&staged).unwrap().permissions().mode() & 0o7777,
        0o644
    );
    assert_eq!(
        std::fs::read_to_string(&staged).unwrap(),
        file(&format!("packaging/bluebuild/files/system/{rule_path}"))
    );
}

#[test]
fn flatpak_mounts_only_the_system_bridge_paths_read_only() {
    let manifest = file("packaging/flatpak/org.snitchwatch.Snitchwatch.system.yml");
    assert!(manifest.contains("--filesystem=/run/snitchwatch:ro"));
    assert!(manifest.contains("--filesystem=/run/snitchwatch-auth:ro"));
    assert!(manifest.contains("--env=SNITCHWATCH_SYSTEM_BRIDGE=1"));
    assert!(manifest.contains("same app-id"));
    assert!(!manifest.contains("--filesystem=xdg-run/snitchwatch"));
}
