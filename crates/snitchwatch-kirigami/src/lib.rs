//! Snitchwatch Kirigami shell — library target.
//!
//! The binary (`main.rs`) is a thin wrapper that boots `QApplication` and
//! loads the QML entry point. Everything testable lives here so integration
//! tests under `tests/` link against the same cxx-qt generated code (the
//! Phase 3a spike proved cxx-qt issue #770 does not bite this repo — see
//! `crates/kirigami-spike/tests/link_770.rs`).

pub mod about;
pub mod about_model;
pub(crate) mod alert_row;
pub mod analysis_export;
pub mod analysis_export_controller;
pub mod app_icons;
pub mod app_names;
pub mod application;
pub mod autostart;
pub mod blocklists;
pub mod blocklists_model;
pub mod bridge_bindings;
pub mod bridge_dispatch;
pub mod bridge_feed;
pub mod bridge_runtime;
pub mod bulk_rules;
pub mod changes;
pub mod changes_controller;
pub mod chip_grammar;
pub mod clipboard;
pub mod coexistence;
pub mod connections;
pub mod connections_model;
pub mod crash_log;
pub mod curated_broad_consent;
pub mod curated_defaults;
pub mod curated_defaults_model;
pub mod curated_groups;
pub mod curated_orphans;
pub mod daemon_health_model;
pub mod demo;
pub mod deny_status;
pub mod deny_status_model;
pub mod firewall_controller;
pub mod geo;
pub mod geo_model;
pub mod gui_lag;
pub(crate) mod history_clear;
pub mod gaming_session;
mod history_scoped;
pub mod history_controller;
pub mod process_details_controller;
pub mod history_filter;
pub mod history_range;
pub mod history_search;
pub(crate) mod host_firewall;
pub(crate) mod inline_deny;
pub mod insight;
pub mod insight_model;
pub mod ip_research;
pub mod ip_research_model;
pub mod learned;
pub mod learning;
pub mod learning_review;
pub mod learning_review_controller;
pub mod learning_review_session;
pub mod logging;
pub mod make_rule;
pub mod make_rule_controller;
pub mod notification_actions;
pub mod notification_controller;
pub mod notification_signals;
pub mod notifier;
pub mod panic_hook;
pub mod paths;
pub mod pending_decision;
pub mod pending_notice;
pub mod private_files;
pub mod profiles;
mod policy_schedule;
pub mod profiles_model;
pub mod prompt_slot_status;
pub(crate) mod prompt_slot_text;
pub mod result_feed;
pub mod request_session;
pub mod rule_commands;
pub mod rule_editor_controller;
pub mod rule_editor_policy_follow;
pub mod rules;
pub mod rules_io_controller;
pub mod rules_model;
pub mod scanner;
pub mod scanner_controller;
pub mod settings;
pub mod settings_controller;
pub mod settings_learning;
pub(crate) mod silent_mode;
pub mod single_instance;
pub(crate) mod threat_deny;
pub(crate) mod threat_watch;
pub mod threat_feeds_controller;
pub mod traffic;
pub mod traffic_model;
pub mod tray;
pub mod tray_controller;
pub mod tray_health;
pub mod tray_session;
pub mod wizard;
pub mod wizard_controller;

pub(crate) mod support_bundle;
pub mod support_bundle_controller;

// Include the constructor once per library test binary.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../tests/common/mod.rs"]
pub(crate) mod test_common;

#[cfg(test)]
#[test]
fn test_common_constructor_preserves_original_home() {
    const MARKER: &str = "SNITCHWATCH_TEST_EXPECT_ORIGINAL_HOME";
    if let Some(expected) = std::env::var_os(MARKER) {
        let (original, isolated) = test_common::home_isolation();
        assert_eq!(original, Some(expected));
        assert_ne!(original.as_deref(), Some(isolated.as_os_str()));
        return;
    }
    let original = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "test_common_constructor_preserves_original_home",
            "--nocapture",
        ])
        .env("HOME", original.path())
        .env(MARKER, original.path())
        .status()
        .unwrap();
    assert!(status.success());
}
