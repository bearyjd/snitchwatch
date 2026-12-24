//! `BlocklistsModel` + `BlocklistEntriesModel` — the two `QAbstractListModel`s
//! backing the Blocklists tab (Task 9).
//!
//! The pure fold logic lives in [`crate::blocklists::row_store`] and is
//! unit-tested without Qt. These are the thin cxx-qt wrappers:
//!   * `BlocklistsModel` exposes the subscription master list, plus
//!     subscribe/unsubscribe invokables that emit the bridge's typed
//!     `ClientMessage` (JSON) for the live feed to forward — no local
//!     optimistic mutation, no bridge changes.
//!   * `BlocklistEntriesModel` exposes the per-subscription entry (host) list.
//!
//! Blocklist updates are low-frequency whole-list replaces, so both wrappers
//! bracket every applied change with `beginResetModel`/`endResetModel` (see the
//! row_store module docs for why incremental ranges buy nothing here).

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt::Threading;
use cxx_qt_lib::{QByteArray, QHash, QHashPair_i32_QByteArray, QModelIndex, QString, QVariant};

use crate::blocklists::entries_store::{client_request_id, EntriesStore};
use crate::blocklists::row_store::{enforcement_label, status_label, SubscriptionsStore};
use snitchwatch_bridge::ws_messages::{ClientMessage, ServerMessage};

// Subscription roles.
const SUB_ID: i32 = 0;
const SUB_DISPLAY_NAME: i32 = 1;
const SUB_URL: i32 = 2;
const SUB_ENTRY_COUNT: i32 = 3;
const SUB_STATUS: i32 = 4;
const SUB_LAST_UPDATED: i32 = 5;
const SUB_LAST_FAILURE: i32 = 6;
const SUB_STATUS_LABEL: i32 = 7;
const SUB_ENFORCEMENT: i32 = 8;
const SUB_ENFORCEMENT_LABEL: i32 = 9;
const SUB_ENFORCEMENT_REASON: i32 = 10;

// Entry roles.
const ENTRY_HOST: i32 = 0;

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
        /// Blocklist subscription master list, bound by `BlocklistsPage.qml`.
        /// `storagePersistent` / `storageReason` mirror the last
        /// `SetBlocklists.storage` (issue #45); false / "" until one arrives.
        /// `anyNotEnforced`: some list isn't "rule installed" for another
        /// reason than `perUserBlocklists` or `anyOverLimit`; and
        /// `storageUnreadable`: the saved subscriptions couldn't be read
        /// (issue #45).
        #[qobject]
        #[qml_element]
        #[base = QAbstractListModel]
        #[qproperty(i32, count)]
        #[qproperty(bool, storage_persistent, cxx_name = "storagePersistent")]
        #[qproperty(QString, storage_reason, cxx_name = "storageReason")]
        #[qproperty(bool, any_not_enforced, cxx_name = "anyNotEnforced")]
        #[qproperty(bool, per_user_blocklists, cxx_name = "perUserBlocklists")]
        #[qproperty(bool, any_over_limit, cxx_name = "anyOverLimit")]
        #[qproperty(bool, storage_unreadable, cxx_name = "storageUnreadable")]
        /// Blocklist rules Snitchwatch made that this service isn't
        /// managing (issue #73); `removeLeftoverRules()` deletes them.
        #[qproperty(i32, leftover_rules, cxx_name = "leftoverRules")]
        #[qproperty(QString, leftover_cause, cxx_name = "leftoverCause")]
        #[qproperty(QString, leftover_reason, cxx_name = "leftoverReason")]
        /// Saved files a removal couldn't remove, while none are counted
        /// (#120 item 2): bridge text, PlainText only.
        #[qproperty(QString, leftover_files_left, cxx_name = "leftoverFilesLeft")]
        type BlocklistsModel = super::BlocklistsModelRust;

        /// Emitted with a JSON-encoded `ClientMessage` (SubscribeBlocklist /
        /// UnsubscribeBlocklist) for the live bridge feed to forward.
        #[qsignal]
        #[cxx_name = "subscriptionRequested"]
        fn subscription_requested(self: Pin<&mut BlocklistsModel>, json: QString);

        #[qinvokable]
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &BlocklistsModel, _parent: &QModelIndex) -> i32;

        #[qinvokable]
        #[cxx_override]
        unsafe fn data(self: &BlocklistsModel, index: &QModelIndex, role: i32) -> QVariant;

        #[qinvokable]
        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &BlocklistsModel) -> QHash_i32_QByteArray;

        #[qinvokable]
        #[cxx_name = "applyServerMessageJson"]
        fn apply_server_message_json(self: Pin<&mut BlocklistsModel>, json: &QString);

        /// Start the live outbound feed (Task 13): subscribe to the bridge's
        /// `ServerMessage` broadcast and queue subscription-list messages onto
        /// the Qt thread. No-op when the bridge isn't running. Called from QML
        /// `Component.onCompleted`.
        #[qinvokable]
        #[cxx_name = "startBridgeFeed"]
        fn start_bridge_feed(self: Pin<&mut BlocklistsModel>);

        /// Subscribe to a new blocklist URL (emits SubscribeBlocklist).
        #[qinvokable]
        fn subscribe(self: Pin<&mut BlocklistsModel>, url: &QString);

        /// Unsubscribe an existing blocklist by id (emits UnsubscribeBlocklist).
        #[qinvokable]
        fn unsubscribe(self: Pin<&mut BlocklistsModel>, id: &QString);

        /// Delete the leftover blocklist rules (emits
        /// RemoveLeftoverBlocklistRules). The page asks the user first.
        #[qinvokable]
        #[cxx_name = "removeLeftoverRules"]
        fn remove_leftover_rules(self: Pin<&mut BlocklistsModel>);

        /// Ask for a page of a list's hosts from `offset` (emits
        /// RequestBlocklistEntries). Entries are never pushed unasked.
        #[qinvokable]
        #[cxx_name = "requestEntries"]
        fn request_entries(self: Pin<&mut BlocklistsModel>, id: &QString, offset: i32);

        /// Per-subscription entry (host) list, bound by the detail view.
        /// `total` is the list's full entry count; `hasMore` is true while
        /// fewer than `total` hosts are loaded.
        #[qobject]
        #[qml_element]
        #[base = QAbstractListModel]
        #[qproperty(i32, count)]
        #[qproperty(i32, total)]
        #[qproperty(bool, has_more, cxx_name = "hasMore")]
        #[qproperty(QString, subscription_id, cxx_name = "subscriptionId")]
        type BlocklistEntriesModel = super::BlocklistEntriesModelRust;

        #[qinvokable]
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &BlocklistEntriesModel, _parent: &QModelIndex) -> i32;

        #[qinvokable]
        #[cxx_override]
        unsafe fn data(self: &BlocklistEntriesModel, index: &QModelIndex, role: i32) -> QVariant;

        #[qinvokable]
        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &BlocklistEntriesModel) -> QHash_i32_QByteArray;

        #[qinvokable]
        #[cxx_name = "applyServerMessageJson"]
        fn apply_server_message_json(self: Pin<&mut BlocklistEntriesModel>, json: &QString);

        /// Start the live outbound feed (Task 13): subscribe to the bridge's
        /// `ServerMessage` broadcast and queue entry-list messages onto the Qt
        /// thread. No-op when the bridge isn't running. Called from QML
        /// `Component.onCompleted`.
        #[qinvokable]
        #[cxx_name = "startBridgeFeed"]
        fn start_bridge_feed(self: Pin<&mut BlocklistEntriesModel>);

        /// Clear the detail list (e.g. when the selection is cleared).
        #[qinvokable]
        #[cxx_name = "clearEntries"]
        fn clear_entries(self: Pin<&mut BlocklistEntriesModel>);

        /// Show only `id`'s entries from now on: pages for any other list
        /// (another GUI's requests are broadcast too) are ignored. Call
        /// before `BlocklistsModel.requestEntries(id, 0)`.
        #[qinvokable]
        #[cxx_name = "expectEntries"]
        fn expect_entries(self: Pin<&mut BlocklistEntriesModel>, id: &QString);

        /// The list `id` was downloaded again between two pages (issue #67):
        /// the entries shown were dropped rather than mixed. The page answers
        /// with `BlocklistsModel.requestEntries(id, 0)`.
        #[qsignal]
        #[cxx_name = "restartRequested"]
        fn restart_requested(self: Pin<&mut BlocklistEntriesModel>, id: QString);
    }

    unsafe extern "RustQt" {
        #[inherit]
        #[cxx_name = "beginResetModel"]
        unsafe fn begin_reset_model(self: Pin<&mut BlocklistsModel>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        unsafe fn end_reset_model(self: Pin<&mut BlocklistsModel>);

        #[inherit]
        #[cxx_name = "beginResetModel"]
        unsafe fn begin_reset_model(self: Pin<&mut BlocklistEntriesModel>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        unsafe fn end_reset_model(self: Pin<&mut BlocklistEntriesModel>);
    }

    impl cxx_qt::Threading for BlocklistsModel {}
    impl cxx_qt::Threading for BlocklistEntriesModel {}
}

// --- Subscriptions model -----------------------------------------------------

/// Rust-side state for [`qobject::BlocklistsModel`].
#[derive(Default)]
pub struct BlocklistsModelRust {
    store: SubscriptionsStore,
    count: i32,
    storage_persistent: bool,
    storage_reason: QString,
    any_not_enforced: bool,
    per_user_blocklists: bool,
    any_over_limit: bool,
    storage_unreadable: bool,
    leftover_rules: i32,
    leftover_cause: QString,
    leftover_reason: QString,
    leftover_files_left: QString,
}

impl qobject::BlocklistsModel {
    fn row_count(&self, _parent: &QModelIndex) -> i32 {
        self.store.len() as i32
    }

    unsafe fn data(&self, index: &QModelIndex, role: i32) -> QVariant {
        let Some(sub) = self.store.row(index.row() as usize) else {
            return QVariant::default();
        };
        match role {
            SUB_ID => QVariant::from(&QString::from(&sub.id)),
            SUB_DISPLAY_NAME => QVariant::from(&QString::from(&sub.display_name)),
            SUB_URL => QVariant::from(&QString::from(&sub.url)),
            SUB_ENTRY_COUNT => QVariant::from(&(sub.entry_count as i32)),
            SUB_STATUS => QVariant::from(&QString::from(&sub.status)),
            SUB_LAST_UPDATED => QVariant::from(&QString::from(
                sub.last_updated_iso8601.as_deref().unwrap_or(""),
            )),
            SUB_LAST_FAILURE => QVariant::from(&QString::from(
                sub.last_failure_reason.as_deref().unwrap_or(""),
            )),
            SUB_STATUS_LABEL => QVariant::from(&QString::from(&status_label(&sub.status))),
            SUB_ENFORCEMENT => QVariant::from(&QString::from(&sub.enforcement)),
            SUB_ENFORCEMENT_LABEL => QVariant::from(&QString::from(enforcement_label(sub))),
            SUB_ENFORCEMENT_REASON => QVariant::from(&QString::from(
                sub.enforcement_reason.as_deref().unwrap_or(""),
            )),
            _ => QVariant::default(),
        }
    }

    fn role_names(&self) -> QHash<QHashPair_i32_QByteArray> {
        let mut roles = QHash::<QHashPair_i32_QByteArray>::default();
        roles.insert(SUB_ID, QByteArray::from("listId"));
        roles.insert(SUB_DISPLAY_NAME, QByteArray::from("displayName"));
        roles.insert(SUB_URL, QByteArray::from("url"));
        roles.insert(SUB_ENTRY_COUNT, QByteArray::from("entryCount"));
        roles.insert(SUB_STATUS, QByteArray::from("status"));
        roles.insert(SUB_LAST_UPDATED, QByteArray::from("lastUpdated"));
        roles.insert(SUB_LAST_FAILURE, QByteArray::from("lastFailureReason"));
        roles.insert(SUB_STATUS_LABEL, QByteArray::from("statusLabel"));
        roles.insert(SUB_ENFORCEMENT, QByteArray::from("enforcement"));
        roles.insert(SUB_ENFORCEMENT_LABEL, QByteArray::from("enforcementLabel"));
        roles.insert(
            SUB_ENFORCEMENT_REASON,
            QByteArray::from("enforcementReason"),
        );
        roles
    }

    fn apply_server_message_json(self: Pin<&mut Self>, json: &QString) {
        match serde_json::from_str::<ServerMessage>(&json.to_string()) {
            Ok(msg) => self.apply_server_message(msg),
            Err(e) => tracing::warn!(error = %e, "BlocklistsModel: bad ServerMessage JSON"),
        }
    }

    fn subscribe(self: Pin<&mut Self>, url: &QString) {
        self.emit_client(ClientMessage::SubscribeBlocklist {
            url: url.to_string(),
        });
    }

    fn unsubscribe(self: Pin<&mut Self>, id: &QString) {
        self.emit_client(ClientMessage::UnsubscribeBlocklist { id: id.to_string() });
    }

    fn remove_leftover_rules(self: Pin<&mut Self>) {
        self.emit_client(ClientMessage::RemoveLeftoverBlocklistRules);
    }

    fn request_entries(self: Pin<&mut Self>, id: &QString, offset: i32) {
        self.emit_client(ClientMessage::RequestBlocklistEntries {
            subscription_id: id.to_string(),
            offset: u64::try_from(offset).unwrap_or(0),
            limit: None,
            request_id: Some(client_request_id().to_string()),
            reply: None,
        });
    }

    fn start_bridge_feed(self: Pin<&mut Self>) {
        let Some(handles) = crate::bridge_runtime::handles() else {
            tracing::warn!("BlocklistsModel: bridge not running; live feed disabled");
            return;
        };
        let qt_thread = self.qt_thread();
        let session_handles = handles.clone();
        crate::bridge_dispatch::spawn_feed_until(
            &handles,
            crate::result_feed::gone(&qt_thread),
            "BlocklistsModel",
            crate::bridge_dispatch::interests_blocklists,
            move |connection_id, _msg, json| {
                let session_handles = session_handles.clone();
                let _ = qt_thread.queue(move |qobject| {
                    if !session_handles.is_current_session(connection_id) {
                        return;
                    }
                    qobject.apply_server_message_json(&QString::from(&json));
                });
            },
        );
    }
}

impl qobject::BlocklistsModel {
    pub fn apply_server_message(mut self: Pin<&mut Self>, msg: ServerMessage) {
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
            let any_not_enforced = self.store.any_not_enforced();
            let per_user = self.store.per_user();
            let over_limit = self.store.any_over_limit();
            let unreadable = self.store.storage_unreadable();
            let leftover = i32::try_from(self.store.leftover_rules()).unwrap_or(i32::MAX);
            self.as_mut().set_leftover_rules(leftover);
            let leftover_cause = QString::from(self.store.leftover_cause());
            self.as_mut().set_leftover_cause(leftover_cause);
            let leftover_reason = QString::from(self.store.leftover_reason());
            self.as_mut().set_leftover_reason(leftover_reason);
            let files_left = QString::from(self.store.leftover_files_left());
            self.as_mut().set_leftover_files_left(files_left);
            self.as_mut().set_count(n);
            self.as_mut().set_storage_persistent(persistent);
            self.as_mut().set_storage_reason(reason);
            self.as_mut().set_any_not_enforced(any_not_enforced);
            self.as_mut().set_per_user_blocklists(per_user);
            self.as_mut().set_any_over_limit(over_limit);
            self.as_mut().set_storage_unreadable(unreadable);
        }
    }

    fn emit_client(mut self: Pin<&mut Self>, msg: ClientMessage) {
        match serde_json::to_string(&msg) {
            Ok(json) => self.as_mut().subscription_requested(QString::from(&json)),
            Err(e) => {
                tracing::error!(error = %e, "BlocklistsModel: client message serialize failed")
            }
        }
    }
}

// --- Entries model -----------------------------------------------------------

/// Rust-side state for [`qobject::BlocklistEntriesModel`].
#[derive(Default)]
pub struct BlocklistEntriesModelRust {
    store: EntriesStore,
    count: i32,
    total: i32,
    has_more: bool,
    subscription_id: QString,
}

impl qobject::BlocklistEntriesModel {
    fn row_count(&self, _parent: &QModelIndex) -> i32 {
        self.store.len() as i32
    }

    unsafe fn data(&self, index: &QModelIndex, role: i32) -> QVariant {
        let Some(host) = self.store.host(index.row() as usize) else {
            return QVariant::default();
        };
        match role {
            ENTRY_HOST => QVariant::from(&QString::from(host)),
            _ => QVariant::default(),
        }
    }

    fn role_names(&self) -> QHash<QHashPair_i32_QByteArray> {
        let mut roles = QHash::<QHashPair_i32_QByteArray>::default();
        roles.insert(ENTRY_HOST, QByteArray::from("host"));
        roles
    }

    fn apply_server_message_json(self: Pin<&mut Self>, json: &QString) {
        match serde_json::from_str::<ServerMessage>(&json.to_string()) {
            Ok(msg) => self.apply_server_message(msg),
            Err(e) => tracing::warn!(error = %e, "BlocklistEntriesModel: bad ServerMessage JSON"),
        }
    }

    fn clear_entries(mut self: Pin<&mut Self>) {
        unsafe {
            self.as_mut().begin_reset_model();
        }
        let changed = self.as_mut().rust_mut().store.clear();
        unsafe {
            self.as_mut().end_reset_model();
        }
        if changed {
            self.as_mut().set_count(0);
            self.as_mut().set_total(0);
            self.as_mut().set_has_more(false);
            self.as_mut().set_subscription_id(QString::default());
        }
    }

    fn expect_entries(mut self: Pin<&mut Self>, id: &QString) {
        unsafe {
            self.as_mut().begin_reset_model();
        }
        let changed = self.as_mut().rust_mut().store.expect(&id.to_string());
        unsafe {
            self.as_mut().end_reset_model();
        }
        if changed {
            self.as_mut().set_count(0);
            self.as_mut().set_total(0);
            self.as_mut().set_has_more(false);
            self.as_mut().set_subscription_id(QString::default());
        }
    }

    fn start_bridge_feed(self: Pin<&mut Self>) {
        let Some(handles) = crate::bridge_runtime::handles() else {
            tracing::warn!("BlocklistEntriesModel: bridge not running; live feed disabled");
            return;
        };
        let qt_thread = self.qt_thread();
        let session_handles = handles.clone();
        crate::result_feed::spawn_reply_feed(
            &handles,
            crate::result_feed::gone(&qt_thread),
            "BlocklistEntriesModel",
            crate::bridge_dispatch::interests_blocklist_entries,
            move |connection_id, _msg, json| {
                let session_handles = session_handles.clone();
                let _ = qt_thread.queue(move |qobject| {
                    if !session_handles.is_current_session(connection_id) {
                        return;
                    }
                    qobject.apply_server_message_json(&QString::from(&json));
                });
            },
        );
    }
}

impl qobject::BlocklistEntriesModel {
    pub fn apply_server_message(mut self: Pin<&mut Self>, msg: ServerMessage) {
        unsafe {
            self.as_mut().begin_reset_model();
        }
        let changed = self.as_mut().rust_mut().store.apply(&msg);
        let restart = self.as_mut().rust_mut().store.take_restart();
        unsafe {
            self.as_mut().end_reset_model();
        }
        if changed {
            let n = self.store.len() as i32;
            let total = i32::try_from(self.store.total()).unwrap_or(i32::MAX);
            let has_more = self.store.has_more();
            let sub = QString::from(self.store.subscription_id());
            self.as_mut().set_count(n);
            self.as_mut().set_total(total);
            self.as_mut().set_has_more(has_more);
            self.as_mut().set_subscription_id(sub);
        }
        if let Some(id) = restart {
            self.as_mut().restart_requested(QString::from(&id));
        }
    }
}
