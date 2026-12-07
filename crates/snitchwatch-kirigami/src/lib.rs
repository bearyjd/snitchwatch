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
pub(crate) mod host_firewall;
pub(crate) mod inline_deny;
pub mod insight;
pub mod insight_model;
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
pub mod profiles_model;
pub mod prompt_slot_status;
pub(crate) mod prompt_slot_text;
pub mod result_feed;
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
pub mod traffic;
pub mod traffic_model;
pub mod tray;
pub mod tray_controller;
pub mod tray_health;
pub mod tray_session;
pub mod wizard;
pub mod wizard_controller;
