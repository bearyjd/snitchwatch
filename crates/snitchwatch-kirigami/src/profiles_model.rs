//! `ProfilesModel` — the `QAbstractListModel` backing the Profiles tab.
//!
//! The pure fold logic lives in [`crate::profiles::row_store`] and is
//! unit-tested without Qt. This is the thin cxx-qt wrapper:
//!   * exposes the flat profile list (roles below) to `ProfilesPage.qml`,
//!   * `createProfile`/`renameProfile`/`updateMatchers`/`deleteProfile`/
//!     `activateProfile`/`deactivateProfile` are `qinvokable`s that emit the
//!     bridge's typed `ClientMessage` (JSON) for the live feed to forward —
//!     mirroring `BlocklistsModel::subscribe`/`unsubscribe` and
//!     `RulesModel::setEnabled`'s "emit signal, no local mutation, wait
//!     for the server round-trip" pattern. No bridge changes.
//!
//! Profile list updates are low-frequency whole-list replaces/upserts (same
//! reasoning as `BlocklistsModel`/`RulesModel`), so this wrapper brackets
//! every applied change with `beginResetModel`/`endResetModel`.
//!
//! Network matchers are edited as a single comma-separated `QString` (the
//! "simple string list editor" the design calls for) via
//! [`crate::profiles::parse_matchers`]/a `", "`-joined display role, rather
//! than exposing a nested list model — the matcher lists are short and this
//! keeps the QML side to a single `TextField`.

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt::Threading;
use cxx_qt_lib::{QByteArray, QHash, QHashPair_i32_QByteArray, QModelIndex, QString, QVariant};

use crate::profiles::audit_view::{Action as AuditAction, View as AuditView};
use crate::profiles::row_store::ProfilesStore;
use crate::profiles::{derive_profile_id, parse_matchers};
use snitchwatch_bridge::ws_messages::{
    ClientMessage, ProfileSummary, ServerMessage, StorageStatus,
};
use std::time::Instant;

// Roles.
const ROLE_ID: i32 = 0;
const ROLE_NAME: i32 = 1;
const ROLE_MATCHERS: i32 = 2;
const ROLE_ACTIVE: i32 = 3;

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qvariant.h");
        type QVariant = cxx_qt_lib::QVariant;
        include!("cxx-qt-lib/qmodelindex.h");
        type QModelIndex = cxx_qt_lib::QModelIndex;
        include!("cxx-qt-lib/qhash.h");
        type QHash_i32_QByteArray = cxx_qt_lib::QHash<cxx_qt_lib::QHashPair_i32_QByteArray>;

        include!(<QtCore/QAbstractListModel>);
        type QAbstractListModel;
    }

    extern "RustQt" {
        /// Flat profile list, bound by `ProfilesPage.qml`.
        /// `storagePersistent` / `storageReason` mirror the last
        /// `SetProfiles.storage` (issue #46); false / "" until one arrives.
        #[qobject]
        #[qml_element]
        #[base = QAbstractListModel]
        #[qproperty(i32, count)]
        #[qproperty(bool, storage_persistent, cxx_name = "storagePersistent")]
        #[qproperty(QString, storage_reason, cxx_name = "storageReason")]
        /// Whether the bridge applies the active profile's rules (#46 Part
        /// 2); false until it says so.
        #[qproperty(bool, applies_rules, cxx_name = "appliesRules")]
        /// Why it doesn't, or "".
        #[qproperty(QString, not_applied_reason, cxx_name = "notAppliedReason")]
        /// Why the last create/rename/matcher change was refused, or "".
        /// Cleared when the next one is sent.
        #[qproperty(QString, profile_note, cxx_name = "profileNote")]
        #[qproperty(QString, audit_json, cxx_name = "auditJson")]
        type ProfilesModel = super::ProfilesModelRust;

        /// Emitted with a JSON-encoded `ClientMessage` (`CreateProfile` /
        /// `UpdateProfile` / `DeleteProfile` / `ActivateProfile` /
        /// `DeactivateProfile`) for the live bridge feed to forward.
        #[qsignal]
        #[cxx_name = "profileChangeRequested"]
        fn profile_change_requested(self: Pin<&mut ProfilesModel>, json: QString);

        #[qinvokable]
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &ProfilesModel, _parent: &QModelIndex) -> i32;

        #[qinvokable]
        #[cxx_override]
        unsafe fn data(self: &ProfilesModel, index: &QModelIndex, role: i32) -> QVariant;

        #[qinvokable]
        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &ProfilesModel) -> QHash_i32_QByteArray;

        #[qinvokable]
        #[cxx_name = "applyServerMessageJson"]
        fn apply_server_message_json(self: Pin<&mut ProfilesModel>, json: &QString);

        /// Start the live outbound feed: subscribe to the bridge's
        /// `ServerMessage` broadcast and queue profile-list messages onto the
        /// Qt thread. No-op when the bridge isn't running. Called from QML
        /// `Component.onCompleted`.
        #[qinvokable]
        #[cxx_name = "startBridgeFeed"]
        fn start_bridge_feed(self: Pin<&mut ProfilesModel>);

        #[qinvokable]
        #[cxx_name = "profileScheduleJson"]
        fn profile_schedule_json(self: &ProfilesModel) -> QString;

        #[qinvokable]
        #[cxx_name = "refreshAuditSession"]
        fn refresh_audit_session(self: Pin<&mut ProfilesModel>);

        #[qinvokable]
        #[cxx_name = "setAuditOpen"]
        fn set_audit_open(self: Pin<&mut ProfilesModel>, open: bool);

        #[qinvokable]
        #[cxx_name = "requestAudit"]
        fn request_audit(self: Pin<&mut ProfilesModel>, action: &QString, session: &QString);

        #[qinvokable]
        #[cxx_name = "tickAudit"]
        fn tick_audit(self: Pin<&mut ProfilesModel>);

        #[qinvokable]
        #[cxx_name = "loadAuditDemo"]
        fn load_audit_demo(self: Pin<&mut ProfilesModel>);

        /// Create a new profile named `name` with matchers parsed from the
        /// comma-separated `matchers_csv` (emits `CreateProfile`; the id is
        /// derived from `name`, disambiguated against the currently known
        /// profile ids).
        #[qinvokable]
        #[cxx_name = "createProfile"]
        fn create_profile(self: Pin<&mut ProfilesModel>, name: &QString, matchers_csv: &QString);

        /// Rename an existing profile, keeping its matchers unchanged (emits
        /// `UpdateProfile`).
        #[qinvokable]
        #[cxx_name = "renameProfile"]
        fn rename_profile(self: Pin<&mut ProfilesModel>, id: &QString, name: &QString);

        /// Replace an existing profile's network matchers, parsed from the
        /// comma-separated `matchers_csv`, keeping its name unchanged (emits
        /// `UpdateProfile`).
        #[qinvokable]
        #[cxx_name = "updateMatchers"]
        fn update_matchers(self: Pin<&mut ProfilesModel>, id: &QString, matchers_csv: &QString);

        /// Delete a profile by id (emits `DeleteProfile`).
        #[qinvokable]
        #[cxx_name = "deleteProfile"]
        fn delete_profile(self: Pin<&mut ProfilesModel>, id: &QString);

        /// Manually activate a profile by id (emits `ActivateProfile`).
        #[qinvokable]
        #[cxx_name = "activateProfile"]
        fn activate_profile(self: Pin<&mut ProfilesModel>, id: &QString);

        /// Manually deactivate whatever profile is active (emits
        /// `DeactivateProfile`).
        #[qinvokable]
        #[cxx_name = "deactivateProfile"]
        fn deactivate_profile(self: Pin<&mut ProfilesModel>);

        /// A profile's rules with their status (`profiles::rules_view`), as
        /// a JSON array; empty for an unknown profile.
        #[qinvokable]
        #[cxx_name = "rulesJson"]
        fn rules_json(self: &ProfilesModel, id: &QString) -> QString;

        /// Remove one of a profile's rules (emits `RemoveProfileRule`).
        #[qinvokable]
        #[cxx_name = "removeRule"]
        fn remove_rule(self: Pin<&mut ProfilesModel>, id: &QString, rule_id: &QString);
    }

    unsafe extern "RustQt" {
        #[inherit]
        #[cxx_name = "beginResetModel"]
        unsafe fn begin_reset_model(self: Pin<&mut ProfilesModel>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        unsafe fn end_reset_model(self: Pin<&mut ProfilesModel>);
    }

    impl cxx_qt::Threading for ProfilesModel {}
}

/// Rust-side state for [`qobject::ProfilesModel`].
#[derive(Default)]
pub struct ProfilesModelRust {
    schedule_session: Option<u64>,
    store: ProfilesStore,
    count: i32,
    storage_persistent: bool,
    storage_reason: QString,
    applies_rules: bool,
    not_applied_reason: QString,
    profile_note: QString,
    audit_json: QString,
    audit: AuditView,
    /// The id of the create/update whose answer sets `profile_note`.
    awaiting: crate::profiles::request_note::Awaiting,
}

impl qobject::ProfilesModel {
    fn row_count(&self, _parent: &QModelIndex) -> i32 {
        self.store.len() as i32
    }

    unsafe fn data(&self, index: &QModelIndex, role: i32) -> QVariant {
        let row = index.row() as usize;
        let Some(profile) = self.store.row(row) else {
            return QVariant::default();
        };
        match role {
            ROLE_ID => QVariant::from(&QString::from(&profile.id)),
            ROLE_NAME => QVariant::from(&QString::from(&profile.name)),
            ROLE_MATCHERS => QVariant::from(&QString::from(&profile.network_matchers.join(", "))),
            ROLE_ACTIVE => QVariant::from(&profile.active),
            _ => QVariant::default(),
        }
    }

    fn role_names(&self) -> QHash<QHashPair_i32_QByteArray> {
        let mut roles = QHash::<QHashPair_i32_QByteArray>::default();
        roles.insert(ROLE_ID, QByteArray::from("profileId"));
        roles.insert(ROLE_NAME, QByteArray::from("name"));
        roles.insert(ROLE_MATCHERS, QByteArray::from("networkMatchers"));
        // Named `isActive` (not `active`) because `Controls.ItemDelegate` (an
        // `AbstractButton` subclass) already declares built-in properties;
        // `active`/`action` collisions with QtQuick.Controls internals have
        // previously broken delegate creation silently (see `RulesModel`'s
        // matching comment for `action`) — avoid the same class of name here.
        roles.insert(ROLE_ACTIVE, QByteArray::from("isActive"));
        roles
    }

    fn apply_server_message_json(self: Pin<&mut Self>, json: &QString) {
        match serde_json::from_str::<ServerMessage>(&json.to_string()) {
            Ok(msg) => self.apply_server_message(msg),
            Err(e) => tracing::warn!(error = %e, "ProfilesModel: bad ServerMessage JSON"),
        }
    }

    fn create_profile(mut self: Pin<&mut Self>, name: &QString, matchers_csv: &QString) {
        let name = name.to_string();
        let existing_ids = self.store.ids();
        let id = derive_profile_id(&name, &existing_ids);
        let network_matchers = parse_matchers(&matchers_csv.to_string());
        let request_id = self.as_mut().expect_answer();
        self.emit_client(ClientMessage::CreateProfile {
            id,
            name,
            network_matchers,
            request_id: Some(request_id),
            reply: None,
        });
    }

    fn rename_profile(mut self: Pin<&mut Self>, id: &QString, name: &QString) {
        let id = id.to_string();
        let Some(existing) = self.store.find_by_id(&id) else {
            tracing::warn!(%id, "ProfilesModel: renameProfile for unknown profile, ignored");
            return;
        };
        let network_matchers = existing.network_matchers.clone();
        let request_id = self.as_mut().expect_answer();
        self.emit_client(ClientMessage::UpdateProfile {
            id,
            name: name.to_string(),
            network_matchers,
            request_id: Some(request_id),
            reply: None,
        });
    }

    fn update_matchers(mut self: Pin<&mut Self>, id: &QString, matchers_csv: &QString) {
        let id = id.to_string();
        let Some(existing) = self.store.find_by_id(&id) else {
            tracing::warn!(%id, "ProfilesModel: updateMatchers for unknown profile, ignored");
            return;
        };
        let name = existing.name.clone();
        let network_matchers = parse_matchers(&matchers_csv.to_string());
        let request_id = self.as_mut().expect_answer();
        self.emit_client(ClientMessage::UpdateProfile {
            id,
            name,
            network_matchers,
            request_id: Some(request_id),
            reply: None,
        });
    }

    fn delete_profile(self: Pin<&mut Self>, id: &QString) {
        self.emit_client(ClientMessage::DeleteProfile {
            id: id.to_string(),
            sender_uid: None,
        });
    }

    fn activate_profile(self: Pin<&mut Self>, id: &QString) {
        self.emit_client(ClientMessage::ActivateProfile {
            id: id.to_string(),
            sender_uid: None,
        });
    }

    fn deactivate_profile(self: Pin<&mut Self>) {
        self.emit_client(ClientMessage::DeactivateProfile { sender_uid: None });
    }

    fn rules_json(&self, id: &QString) -> QString {
        let rows = self
            .store
            .find_by_id(&id.to_string())
            .map(crate::profiles::rules_view::rule_rows)
            .unwrap_or_default();
        QString::from(&serde_json::to_string(&rows).unwrap_or_else(|_| "[]".into()))
    }

    fn remove_rule(self: Pin<&mut Self>, id: &QString, rule_id: &QString) {
        self.emit_client(ClientMessage::RemoveProfileRule {
            profile_id: id.to_string(),
            rule_id: rule_id.to_string(),
        });
    }

    fn start_bridge_feed(mut self: Pin<&mut Self>) {
        let Some(handles) = crate::bridge_runtime::handles() else {
            tracing::warn!("ProfilesModel: bridge not running; live feed disabled");
            return;
        };
        self.as_mut().refresh_audit_session();
        let qt_thread = self.qt_thread();
        let session_handles = handles.clone();
        crate::bridge_dispatch::spawn_feed_until(
            &handles,
            crate::result_feed::gone(&qt_thread),
            "ProfilesModel",
            crate::bridge_dispatch::interests_profiles,
            move |connection_id, msg, json| {
                let snapshot = matches!(msg, ServerMessage::SetProfiles { .. });
                let session_handles = session_handles.clone();
                let _ = qt_thread.queue(move |mut qobject| {
                    if !session_handles.is_current_session(connection_id) {
                        return;
                    }
                    if snapshot {
                        qobject.as_mut().rust_mut().schedule_session = Some(connection_id);
                    }
                    qobject.as_mut().refresh_audit_session();
                    qobject.apply_server_message_json(&QString::from(&json));
                });
            },
        );
    }

    fn profile_schedule_json(&self) -> QString {
        if !crate::policy_schedule::current(self.schedule_session) {
            return QString::default();
        }
        let rows = (0..self.store.len()).filter_map(|index| self.store.row(index));
        let active = rows.clone().find(|row| row.active);
        let choices: Vec<_> = rows.take(64).map(|row| {
            serde_json::json!({"id": row.id, "name": crate::policy_schedule::display(&row.name)})
        }).collect();
        let value = serde_json::json!({
            "active": active.map(|row| serde_json::json!({
                "name": crate::policy_schedule::display(&row.name),
                "hasMatchers": !row.network_matchers.is_empty(),
            })),
            "appliesRules": self.store.applies_rules(),
            "choices": choices,
        });
        QString::from(&value.to_string())
    }

    fn refresh_audit_session(mut self: Pin<&mut Self>) {
        let session = crate::bridge_runtime::handles().and_then(|h| h.profile_audit_session());
        if self.as_mut().rust_mut().audit.sync_session(session) {
            self.as_mut().publish_audit();
            self.refresh_audit_if_needed();
        }
    }

    fn set_audit_open(mut self: Pin<&mut Self>, open: bool) {
        self.as_mut().rust_mut().audit.open(open);
        self.as_mut().publish_audit();
        self.refresh_audit_if_needed();
    }

    fn request_audit(mut self: Pin<&mut Self>, action: &QString, session: &QString) {
        self.as_mut().refresh_audit_session();
        if self.audit.session != session.to_string().parse::<u64>().ok() {
            return;
        }
        let action = match action.to_string().as_str() {
            "refresh" => AuditAction::Refresh,
            "older" => AuditAction::Older,
            "clear" => AuditAction::Clear,
            "enable" => AuditAction::Enable,
            "disable" => AuditAction::Disable,
            _ => return,
        };
        self.send_audit(action);
    }

    fn tick_audit(mut self: Pin<&mut Self>) {
        self.as_mut().refresh_audit_session();
        if self.as_mut().rust_mut().audit.expire(Instant::now()) {
            self.as_mut().publish_audit();
            self.refresh_audit_if_needed();
        }
    }

    fn load_audit_demo(mut self: Pin<&mut Self>) {
        if crate::demo::enabled() {
            let profiles = crate::demo::AUDIT_PROFILES
                .into_iter()
                .map(|(id, name, active)| ProfileSummary {
                    id: id.into(),
                    name: name.into(),
                    active,
                    network_matchers: vec![format!("{name}*")],
                    rules: Vec::new(),
                })
                .collect();
            self.as_mut()
                .apply_server_message(ServerMessage::SetProfiles {
                    profiles,
                    storage: Some(StorageStatus {
                        persistent: true,
                        reason: None,
                        unreadable: false,
                    }),
                    applies_rules: true,
                    not_applied_reason: None,
                });
            self.as_mut().rust_mut().audit.load_demo();
            self.publish_audit();
        }
    }
}

impl qobject::ProfilesModel {
    pub fn apply_server_message(mut self: Pin<&mut Self>, msg: ServerMessage) {
        match msg {
            ServerMessage::ProfileAudit {
                request_id,
                outcome,
            } => {
                if self.as_mut().rust_mut().audit.reply(&request_id, outcome) {
                    self.as_mut().publish_audit();
                    self.refresh_audit_if_needed();
                }
                return;
            }
            ServerMessage::Authenticated { .. } => return,
            ServerMessage::ProfileChanged { .. } => {
                let open = self.audit.open;
                self.as_mut().rust_mut().audit.refresh = open;
                self.as_mut().refresh_audit_if_needed();
            }
            _ => {}
        }
        // A rule command result is no profile list change: never reset the
        // model for one.
        let consumed = self.as_mut().rust_mut().awaiting.on_message(&msg);
        if let Some(note) = consumed {
            if let Some(note) = note {
                self.set_profile_note(QString::from(&note));
            }
            return;
        }
        let changed = {
            unsafe {
                self.as_mut().begin_reset_model();
            }
            let changed = self.as_mut().rust_mut().store.apply(&msg);
            unsafe {
                self.as_mut().end_reset_model();
            }
            changed
        };
        if changed {
            let n = self.store.len() as i32;
            let persistent = self.store.storage_persistent();
            let reason = QString::from(self.store.storage_reason());
            let applies = self.store.applies_rules();
            let not_applied = QString::from(self.store.not_applied_reason());
            self.as_mut().set_count(n);
            self.as_mut().set_storage_persistent(persistent);
            self.as_mut().set_storage_reason(reason);
            self.as_mut().set_applies_rules(applies);
            self.as_mut().set_not_applied_reason(not_applied);
        }
    }

    fn publish_audit(self: Pin<&mut Self>) {
        let json = self.audit.snapshot().to_string();
        self.set_audit_json(QString::from(&json));
    }

    fn refresh_audit_if_needed(self: Pin<&mut Self>) {
        if self.audit.refresh {
            self.send_audit(AuditAction::Refresh);
        }
    }

    fn send_audit(mut self: Pin<&mut Self>, action: AuditAction) {
        let Some(handles) = crate::bridge_runtime::handles() else {
            return;
        };
        let Some(session) = self.audit.session else {
            return;
        };
        let Some(message) = self.as_mut().rust_mut().audit.start(action, Instant::now()) else {
            return;
        };
        if handles.try_send_for_session(session, message).is_err() {
            self.as_mut().rust_mut().audit.send_failed();
        }
        self.publish_audit();
    }

    /// A new request id whose answer sets the note; clears the old note.
    fn expect_answer(mut self: Pin<&mut Self>) -> String {
        let request_id = self.as_mut().rust_mut().awaiting.expect();
        self.set_profile_note(QString::default());
        request_id
    }

    fn emit_client(mut self: Pin<&mut Self>, msg: ClientMessage) {
        match serde_json::to_string(&msg) {
            Ok(json) => self.as_mut().profile_change_requested(QString::from(&json)),
            Err(e) => {
                tracing::error!(error = %e, "ProfilesModel: client message serialize failed")
            }
        }
    }
}
