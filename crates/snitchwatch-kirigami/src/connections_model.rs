//! `ConnectionsModel` — a `QAbstractListModel` exposing the connection list to
//! QML (Task 6).
//!
//! The pure ordering/CRUD logic lives in [`super::row_store::RowStore`] and is
//! unit-tested without Qt. This module is the thin cxx-qt wrapper that:
//!   * exposes rows to a QML `ListView` via role names, and
//!   * replays [`RowStore`] mutations behind the correct Qt begin/end row
//!     signals so the view updates incrementally (no full reset on every new
//!     connection — important so the core-loop list doesn't steal focus/scroll
//!     from a row the user is investigating).
//!
//! Live wiring — a Tokio task subscribing to the bridge's typed
//! `broadcast::Receiver<ServerMessage>` and calling `qt_thread.queue(|m|
//! m.apply_server_message(...))` per the Task 1 async pattern — attaches via
//! [`qobject::ConnectionsModel::apply_server_message`]. The reconnecting
//! external-service client exposes the same typed receiver to this model.

use core::pin::Pin;
use std::collections::HashMap;

use cxx_qt::CxxQtType;
use cxx_qt::Threading;
use cxx_qt_lib::{
    QByteArray, QHash, QHashPair_i32_QByteArray, QList, QModelIndex, QString, QVariant,
};

use crate::connections::collapse::RowCollapse;
use crate::connections::filter::{ConnectionFilter, GeoScope};
use crate::connections::grouping::{GroupTree, VisibleEntry};
use crate::connections::level_rules::{LevelFinished, LevelRules};
use crate::connections::outcome::{is_pending, outcome_text};
use crate::connections::projection_diff;
use crate::connections::row_store::{
    matched_rule_display, matched_rule_name, ModelOp, RowStore, Verdict,
};
use crate::inline_deny::{self, InlineDeny};
use crate::pending_decision::VerdictChoice;
use snitchwatch_bridge::translator::process_binding::is_bindable_process_path;
use snitchwatch_bridge::ws_messages::{AutoAnswer, ConnectionRow, ServerMessage};

pub(crate) mod level_rule_actions;

mod apply;
mod attention;
mod destination_pivot;
mod filter_chips;
mod geography;
mod helpers;
mod live_update;
mod program_label;
mod qt_interface;
mod queries;
mod retries;
mod roles;
mod shown_names;
#[cfg(test)]
mod tests;
mod toggles;
mod verdict_windows;

// Native research binding tests use the production apply path and Qt signals,
// with an explicit authenticated-session fixture. No QML seam is registered.
#[cfg(test)]
pub(crate) fn apply_research_test_message(
    model: Pin<&mut qobject::ConnectionsModel>,
    session: Option<u64>,
    message: ServerMessage,
) {
    model.apply_now(message, session);
}

#[cfg(test)]
pub(crate) fn buffer_research_test_message(
    mut model: Pin<&mut qobject::ConnectionsModel>,
    message: ServerMessage,
) {
    let mut rust = model.as_mut().rust_mut();
    rust.pending_grouped_msgs.push(BufferedConnectionMessage {
        connection_id: None,
        message,
    });
    rust.grouped_flush_scheduled = true;
}

use helpers::*;
use roles::*;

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
        include!("cxx-qt-lib/qlist.h");
        type QList_i32 = cxx_qt_lib::QList<i32>;

        include!(<QtCore/QAbstractListModel>);
        type QAbstractListModel;
    }

    extern "RustQt" {
        /// Connection list model bound by `ConnectionsPage.qml`'s `ListView`.
        #[qobject]
        #[qml_element]
        #[base = QAbstractListModel]
        /// Number of rows currently *visible* (after any active filter). This
        /// is what the bound `ListView` shows.
        #[qproperty(i32, count)]
        /// Filtered connection leaves, independent of headers and collapse.
        #[qproperty(i32, matching_count, cxx_name = "matchingCount")]
        #[qproperty(QString, geo_scope_kind, cxx_name = "geoScopeKind")]
        #[qproperty(QString, geo_scope_key, cxx_name = "geoScopeKey")]
        /// The reverse pivot (destination to apps): `"domain"` / `"host"` and
        /// its group key, both empty when off. Session-only.
        #[qproperty(QString, destination_pivot_kind, cxx_name = "destinationPivotKind")]
        #[qproperty(QString, destination_pivot_key, cxx_name = "destinationPivotKey")]
        /// Number of rows still awaiting a decision, across the *whole* store
        /// (independent of the filter) — drives the pending badge/tray.
        #[qproperty(i32, pending_count, cxx_name = "pendingCount")]
        /// Total rows in the store regardless of filter — lets the view tell
        /// "no connections yet" apart from "no rows match the filter".
        #[qproperty(i32, total_count, cxx_name = "totalCount")]
        /// Seconds the longest-pending row has been awaiting a decision, or
        /// `-1` when nothing is pending (mirrors `remainingSeconds`'s -1
        /// sentinel convention in `PendingDecisionSheet.qml`). Drives the
        /// pending-decision-exposure warning banner: while any one `AskRule`
        /// is outstanding, opensnitchd silently defaults every *other*
        /// concurrent connection (see
        /// docs/superpowers/plans/2026-08-05-pending-decision-exposure-warning.md).
        /// Recomputed on every store mutation and on each `refreshPendingAge`
        /// call — QML must poll the latter on a timer, since elapsed time
        /// advances with no new message to trigger recomputation.
        #[qproperty(i32, oldest_pending_age_secs, cxx_name = "oldestPendingAgeSecs")]
        /// A held-back notice count is shown (`retries`): `main.qml` keeps
        /// its refresh tick running for it, so the count's hour ends too.
        #[qproperty(bool, held_back_shown, cxx_name = "heldBackShown")]
        /// Whether the view is currently in grouped (Process -> Domain ->
        /// connection) mode as opposed to the flat list. Defaults to `true`
        /// per the design spec ("defaulting to grouped"). Toggle via the
        /// `setGrouped` invokable, not by writing this property directly —
        /// the toggle needs to rebracket the Qt model reset and rebuild the
        /// grouped projection.
        #[qproperty(bool, grouped)]
        /// The search text now in force, so the search field can follow a
        /// query set from elsewhere (a map click calls `setFilterQuery`).
        #[qproperty(QString, filter_text, cxx_name = "filterText")]
        /// Whether any filter (search, pending only, denied only, from now)
        /// is narrowing the list.
        #[qproperty(bool, filter_active, cxx_name = "filterActive")]
        /// Plain-text description of the active filter, including why a term
        /// matches nothing (no GeoIP database, a bad port). Empty when no
        /// filter is active.
        #[qproperty(QString, filter_summary, cxx_name = "filterSummary")]
        /// Start of "From now" in ms since the epoch, or `0` when it is off.
        /// Session-only; never persisted.
        #[qproperty(i64, filter_since_ms, cxx_name = "filterSinceMs")]
        /// Whether "Pending only" is on. Named `filter*` so the generated
        /// property setter does not collide with the `setPendingOnly` command.
        #[qproperty(bool, filter_pending_only, cxx_name = "filterPendingOnly")]
        /// Whether "Denied only" is on (see `filterPendingOnly`).
        #[qproperty(bool, filter_denied_only, cxx_name = "filterDeniedOnly")]
        /// Whether handled rows collapse into "Background and system" (0c,
        /// `connections::attention`). ON by default; set with
        /// `setNeedsAttention`.
        #[qproperty(bool, filter_needs_attention, cxx_name = "filterNeedsAttention")]
        /// Rows (and their programs) allowed by an enabled recommended rule
        /// for a program seen before: the group's one-line summary.
        #[qproperty(i32, background_count, cxx_name = "backgroundCount")]
        #[qproperty(i32, background_programs, cxx_name = "backgroundPrograms")]
        /// Whether an enabled recommended rule from the current session's
        /// rules is known, so rows can collapse at all.
        #[qproperty(bool, background_available, cxx_name = "backgroundAvailable")]
        /// Programs first seen this session, shown until `markNewProgramsSeen`.
        #[qproperty(i32, new_program_count, cxx_name = "newProgramCount")]
        /// The one-time first-seen baseline notice; empty when none.
        #[qproperty(QString, baseline_notice, cxx_name = "baselineNotice")]
        type ConnectionsModel = super::ConnectionsModelRust;

        /// Emitted when the auto-select policy decides a freshly arrived pending
        /// row should take the selection. `row` is the *visible* index to
        /// select. A signal (not a property) so it always fires — even when the
        /// target index equals the current one — and never steals focus except
        /// when the policy says to. QML connects it to `ListView.currentIndex`.
        #[qsignal]
        #[cxx_name = "autoSelectRequested"]
        fn auto_select_requested(self: Pin<&mut ConnectionsModel>, row: i32);

        /// A rule button's create or delete ended. `level` is 0 program, 1
        /// domain, 2 host; `ending` is `make_rule::Ending` (0 failed, 1 done,
        /// 2 unknown); `status` is plain text from the bridge's result.
        #[qsignal]
        #[cxx_name = "levelRuleFinished"]
        fn level_rule_finished(
            self: Pin<&mut ConnectionsModel>,
            level: i32,
            process_key: QString,
            key: QString,
            ending: i32,
            status: QString,
        );

        #[qsignal]
        #[cxx_name = "geographicSelectionRequested"]
        fn geographic_selection_requested(self: Pin<&mut ConnectionsModel>, id: QString);

        /// Invalidates a captured research row as each delta applies, before
        /// grouped projection signals can hide removal/reinsertion. Empty = all.
        #[qsignal]
        #[cxx_name = "researchRowInvalidated"]
        fn research_row_invalidated(self: Pin<&mut ConnectionsModel>, id: QString);

        /// A change the user did not ask for is about to move rows (not sent
        /// for a model reset). The list notes where the reader is.
        #[qsignal]
        #[cxx_name = "liveUpdateAboutToApply"]
        fn live_update_about_to_apply(self: Pin<&mut ConnectionsModel>);

        /// ... and it is done: the list puts the reader back.
        #[qsignal]
        #[cxx_name = "liveUpdateApplied"]
        fn live_update_applied(self: Pin<&mut ConnectionsModel>);

        #[qinvokable]
        #[cxx_name = "flushResearchUpdates"]
        fn flush_research_updates(self: Pin<&mut ConnectionsModel>);

        // --- QAbstractListModel overrides -----------------------------------
        #[qinvokable]
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &ConnectionsModel, _parent: &QModelIndex) -> i32;

        #[qinvokable]
        #[cxx_override]
        unsafe fn data(self: &ConnectionsModel, index: &QModelIndex, role: i32) -> QVariant;

        #[qinvokable]
        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &ConnectionsModel) -> QHash_i32_QByteArray;

        // --- Feed ingestion (QML/string convenience) ------------------------
        /// Apply one JSON-encoded bridge `ServerMessage`. Convenience wrapper
        /// over the typed `apply_server_message`, callable from QML; malformed
        /// input is logged and ignored.
        #[qinvokable]
        #[cxx_name = "applyServerMessageJson"]
        fn apply_server_message_json(self: Pin<&mut ConnectionsModel>, json: &QString);

        /// Start the live outbound feed (Task 13): subscribe to the bridge's
        /// `ServerMessage` broadcast and queue connection-relevant messages onto
        /// the Qt thread via `applyServerMessageJson`. No-op when the bridge
        /// isn't running (e.g. headless tests). Called from QML
        /// `Component.onCompleted`; safe to call at most once per instance.
        #[qinvokable]
        #[cxx_name = "startBridgeFeed"]
        fn start_bridge_feed(self: Pin<&mut ConnectionsModel>);

        // --- Filter / search (Task 8) --------------------------------------
        /// Set the search query: whitespace-separated terms, all of which must
        /// match. `verdict:`, `app:`, `host:`, `port:` and `country:` (ISO-A2) narrow one
        /// field; anything else is a case-insensitive substring. Empty clears.
        #[qinvokable]
        #[cxx_name = "setFilterQuery"]
        fn set_filter_query(self: Pin<&mut ConnectionsModel>, query: &QString);

        /// The `verdict:`/`app:`/`host:`/`port:`/`country:` terms of `query`
        /// as a JSON array of `{kind, value, problem}`, for the chip bar.
        #[qinvokable]
        #[cxx_name = "filterChipsJson"]
        fn filter_chips_json(self: &ConnectionsModel, query: &QString) -> QString;

        /// Remove the `index`th chip from the search text. Out of range does
        /// nothing.
        #[qinvokable]
        #[cxx_name = "removeFilterChip"]
        fn remove_filter_chip(self: Pin<&mut ConnectionsModel>, index: i32);

        /// Append a `kind:value` term to the search text. Returns why it was
        /// refused, or an empty string.
        #[qinvokable]
        #[cxx_name = "addFilterChip"]
        fn add_filter_chip(
            self: Pin<&mut ConnectionsModel>,
            kind: &QString,
            value: &QString,
        ) -> QString;

        /// Apply an exact geographic scope AND existing search. Empty clears
        /// geography only; invalid input retains the previous scope.
        #[qinvokable]
        #[cxx_name = "setGeoScope"]
        fn set_geo_scope(self: Pin<&mut ConnectionsModel>, kind: &QString, key: &QString) -> bool;

        /// Pivot to one destination (exact group key) and show its apps:
        /// turns grouped mode on. Both empty clears; an unknown kind or an
        /// empty key is refused (false) and changes nothing.
        #[qinvokable]
        #[cxx_name = "setDestinationPivot"]
        fn set_destination_pivot(
            self: Pin<&mut ConnectionsModel>,
            kind: &QString,
            key: &QString,
        ) -> bool;

        /// Stable IDs under the selected visible row/app/domain/host, with
        /// existing search and geographic scope applied.
        #[qinvokable]
        #[cxx_name = "destinationRowIdsJson"]
        fn destination_row_ids_json(self: &ConnectionsModel, index: i32) -> QString;

        /// Toggle "show only pending rows".
        #[qinvokable]
        #[cxx_name = "setPendingOnly"]
        fn set_pending_only(self: Pin<&mut ConnectionsModel>, pending_only: bool);

        /// Toggle "show only denied rows".
        #[qinvokable]
        #[cxx_name = "setDeniedOnly"]
        fn set_denied_only(self: Pin<&mut ConnectionsModel>, denied_only: bool);

        /// Turn "From now" on (hide rows that started before this moment) or
        /// off. Turning it on while already on keeps the original start.
        #[qinvokable]
        #[cxx_name = "setFromNow"]
        fn set_from_now(self: Pin<&mut ConnectionsModel>, from_now: bool);

        /// Collapse handled rows (on) or show the full list (off).
        #[qinvokable]
        #[cxx_name = "setNeedsAttention"]
        fn set_needs_attention(self: Pin<&mut ConnectionsModel>, on: bool);

        /// The user marked this session's new programs as seen.
        #[qinvokable]
        #[cxx_name = "markNewProgramsSeen"]
        fn mark_new_programs_seen(self: Pin<&mut ConnectionsModel>);

        #[qinvokable]
        #[cxx_name = "dismissBaselineNotice"]
        fn dismiss_baseline_notice(self: Pin<&mut ConnectionsModel>);

        /// Test seam: queue a JSON message in the grouped debounce buffer
        /// as the live feed does, for the next flush to apply.
        #[qinvokable]
        #[cxx_name = "bufferServerMessageJsonForTests"]
        fn buffer_server_message_json_for_tests(self: Pin<&mut ConnectionsModel>, json: &QString);

        /// Test seam: mark `id` as silently answered, then `others` more.
        #[qinvokable]
        #[cxx_name = "markNeedsRuleForTests"]
        fn mark_needs_rule_for_tests(self: Pin<&mut ConnectionsModel>, id: &QString, others: i32);

        // --- Selection tracking (Task 8 auto-select) ------------------------
        /// Tell the model which row the user currently has selected (empty =
        /// none), so the auto-select policy can avoid stealing focus from a
        /// pending row the user is investigating.
        #[qinvokable]
        #[cxx_name = "setCurrentRowId"]
        fn set_current_row_id(self: Pin<&mut ConnectionsModel>, id: &QString);

        // --- Grouping (Little-Snitch-parity Process->Domain view) ----------
        /// Switch between grouped (Process -> Domain -> connection) and flat
        /// list views. Named distinctly from the `grouped` qproperty and its
        /// auto-generated `setGrouped` setter (which only stores the value
        /// and emits the change signal) because this one also rebrackets the
        /// Qt reset and rebuilds the grouped projection; QML must call this,
        /// not assign the property.
        #[qinvokable]
        #[cxx_name = "setGroupedMode"]
        fn set_grouped_mode(self: Pin<&mut ConnectionsModel>, grouped: bool);

        /// Fill the model with fake rows. A no-op unless the process was
        /// started with `SNITCHWATCH_DEMO=1` (`crate::demo`).
        #[qinvokable]
        #[cxx_name = "loadDemoRows"]
        fn load_demo_rows(self: Pin<&mut ConnectionsModel>);

        /// Toggle a top-level process group's expand/collapse state.
        #[qinvokable]
        #[cxx_name = "toggleProcessGroup"]
        fn toggle_process_group(self: Pin<&mut ConnectionsModel>, key: &QString);

        /// Toggle a domain subgroup's expand/collapse state within its
        /// parent process group.
        #[qinvokable]
        #[cxx_name = "toggleDomainGroup"]
        fn toggle_domain_group(
            self: Pin<&mut ConnectionsModel>,
            process_key: &QString,
            domain_key: &QString,
        );

        /// Toggle a host's expand/collapse state within its domain, which is
        /// within its program. Ranged signals only, like the other toggles.
        #[qinvokable]
        #[cxx_name = "toggleHostGroup"]
        fn toggle_host_group(
            self: Pin<&mut ConnectionsModel>,
            process_key: &QString,
            domain_key: &QString,
            host_key: &QString,
        );

        /// Parity 2 (pending-decision insight panel): the destination IP
        /// and byte counters for a single row by id, JSON-encoded as
        /// `{"dstIp","bytesSent","bytesReceived","bindableProcessPath"}`.
        /// `bindableProcessPath` (issue #44) is the bridge's own rule for
        /// whether an answer can be remembered for this program. The shell only reads
        /// `dstIp`: the bridge hardcodes the byte counters to 0 and opensnitchd
        /// has no per-connection counters, so QML shows no byte readout or
        /// sparkline (issue #49). The fields stay in the JSON for a future
        /// real byte source.
        /// Returns `"{}"` for an unknown id (e.g. a group-header pseudo-row)
        /// rather than erroring — the inspector degrades to blank fields.
        #[qinvokable]
        #[cxx_name = "rowDetailsJson"]
        fn row_details_json(self: &ConnectionsModel, id: &QString) -> QString;

        /// Effective operand scope from the same resolver used by createLevelRule.
        #[qinvokable]
        #[cxx_name = "levelRuleScopeText"]
        fn level_rule_scope_text(
            self: &ConnectionsModel,
            level: i32,
            program: &QString,
            key: &QString,
        ) -> QString;

        /// "Simulate this connection": the Simulate sheet's fields for row
        /// `id`, JSON-encoded (`rules::simulator::SimulationForm`). Only what
        /// the row carries is set; every other field is a blank string, which
        /// the simulator reads as unknown. `"{}"` for an unknown id.
        #[qinvokable]
        #[cxx_name = "simulationPrefillJson"]
        fn simulation_prefill_json(self: &ConnectionsModel, id: &QString) -> QString;

        /// "Make a rule…" for row `id` that `make_rule::offers_make_rule`
        /// accepts (put off, or decided by the default action): sends the
        /// rule `crate::make_rule` builds from the sheet's tokens to the
        /// row's bridge session, asking for its result under `request_id`
        /// (`MakeRuleController.begin`). Empty when it was queued (which only
        /// means sent: the result says whether the rule was created);
        /// otherwise why not, as plain text (`make_rule::send_problem`).
        #[qinvokable]
        #[cxx_name = "makeRule"]
        fn make_rule(
            self: &ConnectionsModel,
            id: &QString,
            choice: &QString,
            scope: &QString,
            duration: &QString,
            request_id: &QString,
        ) -> QString;

        /// A tree row's rule button: make an allow/deny rule at `level` (0
        /// program, 1 domain, 2 host) for the program `process_key` and, below
        /// it, the domain or host `key`. Lasts the Settings default duration.
        /// A program-wide rule needs `confirmed`. Empty when it was queued
        /// (only sent: `levelRuleFinished` says how it ended); otherwise why
        /// not, as plain text.
        #[qinvokable]
        #[cxx_name = "createLevelRule"]
        fn create_level_rule(
            self: Pin<&mut ConnectionsModel>,
            level: i32,
            process_key: &QString,
            key: &QString,
            choice: &QString,
            confirmed: bool,
            shown_duration: &QString,
        ) -> QString;

        /// Delete the one rule the node's `levelRuleState` (`allow` or
        /// `deny`) stands for. Empty when queued, else why not.
        #[qinvokable]
        #[cxx_name = "deleteLevelRule"]
        fn delete_level_rule(
            self: Pin<&mut ConnectionsModel>,
            level: i32,
            process_key: &QString,
            key: &QString,
        ) -> QString;

        /// A menu's captured session must survive through final queue admission.
        /// Program-wide creation requires its nonempty reviewed duration token.
        #[qinvokable]
        #[cxx_name = "createLevelRuleForSession"]
        fn create_level_rule_for_session(
            self: Pin<&mut ConnectionsModel>,
            level: i32,
            process_key: &QString,
            key: &QString,
            choice: &QString,
            shown_duration: &QString,
            source_session: &QString,
        ) -> QString;

        /// Delete only the exact rule name and state shown in the captured menu.
        #[qinvokable]
        #[cxx_name = "deleteLevelRuleForSession"]
        fn delete_level_rule_for_session(
            self: Pin<&mut ConnectionsModel>,
            level: i32,
            process_key: &QString,
            key: &QString,
            source_session: &QString,
            rule_name: &QString,
            rule_state: &QString,
        ) -> QString;

        /// The Settings default duration token (`this_time`, `for_5_minutes`,
        /// `until_restart`, `forever`) a rule button's rule would take now:
        /// the one `createLevelRule` sends.
        #[qinvokable]
        #[cxx_name = "levelRuleDuration"]
        fn level_rule_duration(self: &ConnectionsModel) -> QString;

        /// Settings changed: read the default duration again and repaint the
        /// rule buttons if it differs.
        #[qinvokable]
        #[cxx_name = "refreshLevelRuleDuration"]
        fn refresh_level_rule_duration(self: Pin<&mut ConnectionsModel>);

        /// Give up on rule button commands with no answer in time (called by
        /// a QML timer); `levelRuleFinished` says the outcome is unknown.
        #[qinvokable]
        #[cxx_name = "pollLevelRules"]
        fn poll_level_rules(self: Pin<&mut ConnectionsModel>);

        /// Whether `id` names a row that is still awaiting a decision: present
        /// in the store (independent of the active filter) with no action
        /// yet. `false` for an unknown id. The inspector re-checks this when
        /// rows go away so it stops offering a verdict for a prompt the
        /// bridge has withdrawn (issue #49). Read-only and never flushes the
        /// grouped debounce buffer — it runs inside the model's own
        /// `rowsRemoved`/`modelReset` emissions, where a flush would nest a
        /// second reset.
        #[qinvokable]
        #[cxx_name = "isPendingRow"]
        fn is_pending_row(self: &ConnectionsModel, id: &QString) -> bool;

        /// Session of the current snapshot, independent of filtering and delegates.
        /// Read-only: safe from modelReset callbacks, without a nested flush.
        #[qinvokable]
        #[cxx_name = "currentSourceSession"]
        fn current_source_session(self: &ConnectionsModel) -> QString;

        /// Where the connection `id` sits in the list as it is drawn now (after
        /// the filter and, in grouped mode, group expansion), or -1 if it is not
        /// a row of it. The side panel clears its selection on -1 and re-points
        /// the list's current index after a reset. Read-only and never
        /// flushing, like `isPendingRow`.
        #[qinvokable]
        #[cxx_name = "visibleRowIndex"]
        fn visible_row_index(self: &ConnectionsModel, id: &QString) -> i32;

        /// The list index of the entry whose `rowId` is `id`, group headers
        /// included; -1 if it is not listed.
        #[qinvokable]
        #[cxx_name = "entryIndex"]
        fn entry_index(self: &ConnectionsModel, id: &QString) -> i32;

        /// The id of the connection row at list index `index` ("" for a group
        /// header or an index out of range). `autoSelectRequested` gives an
        /// index that later inserts shift, so the page keeps the id instead.
        #[qinvokable]
        #[cxx_name = "rowIdAt"]
        fn row_id_at(self: &ConnectionsModel, index: i32) -> QString;

        /// The list index of the oldest pending connection row that is drawn
        /// now, other than the ids in `except_ids_json` (a JSON array of row
        /// ids: every row the user dismissed, issue #146; anything else
        /// excepts nothing), or -1 if none. On equal starts the row earlier
        /// in the store wins, as in `alertRowJson`. The panel selects it when
        /// it is dismissed, so a prompt that arrived while it was busy is not
        /// left unseen. Read-only and never flushing.
        #[qinvokable]
        #[cxx_name = "oldestPendingRowIndex"]
        fn oldest_pending_row_index(self: &ConnectionsModel, except_ids_json: &QString) -> i32;

        /// Inline buttons (`crate::inline_deny`; all read-only, never
        /// flushing, like `isPendingRow`, since bindings call them).
        /// `app_bound_rules` is `BridgeFeed.appBoundRulesFor(id)`.
        ///
        /// The duration token `choice` (`"allow"`/`"deny"`) sends for row
        /// `id`: a Deny sends `"until_restart"` or `"this_time"`; an Allow sends
        /// `allow_duration` (the Settings default) where a rule can be bound,
        /// else `"this_time"` (also for an unknown choice).
        #[qinvokable]
        #[cxx_name = "inlineDurationFor"]
        fn inline_duration_for(
            self: &ConnectionsModel,
            id: &QString,
            choice: &QString,
            app_bound_rules: bool,
            allow_duration: &QString,
        ) -> QString;

        /// What a Deny does for row `id`: `"until_restart"`,
        /// `"program_unknown"` or `"bridge_too_old"`.
        #[qinvokable]
        #[cxx_name = "inlineDenyFor"]
        fn inline_deny_for(self: &ConnectionsModel, id: &QString, app_bound_rules: bool)
            -> QString;

        /// The oldest row still pending, as the JSON `crate::alert_row`
        /// builds for the standalone alert (`"{}"` when none waits).
        /// Read-only, like `isPendingRow`.
        #[qinvokable]
        #[cxx_name = "alertRowJson"]
        fn alert_row_json(self: &ConnectionsModel) -> QString;

        /// The first row still pending under process group `key` (what its
        /// "Deny all" tooltip describes), or `""`.
        #[qinvokable]
        #[cxx_name = "firstPendingRowIdForProcess"]
        fn first_pending_row_id_for_process(self: &ConnectionsModel, key: &QString) -> QString;

        /// Issue #18 batch actions: the ids of every row still pending a
        /// decision under process group `key`, JSON-encoded as a plain
        /// array of strings in display order (e.g. `["r1","r2"]`). QML's
        /// "Allow all"/"Deny all" process-header buttons parse this and
        /// loop `BridgeFeed.submitVerdict` per id. Flushes any buffered
        /// grouped-mode messages first so the answer reflects current data
        /// (mirrors `toggleProcessGroup`'s flush-before-read pattern).
        #[qinvokable]
        #[cxx_name = "pendingRowIdsForProcess"]
        fn pending_row_ids_for_process(self: Pin<&mut ConnectionsModel>, key: &QString) -> QString;

        /// Pending descendants of this program/domain/host, including hidden rows.
        /// Flushes grouped messages before resolving the selected subtree.
        #[qinvokable]
        #[cxx_name = "pendingRowIdsForGroup"]
        fn pending_row_ids_for_group(
            self: Pin<&mut ConnectionsModel>,
            program: &QString,
            level: i32,
            key: &QString,
            parent_domain: &QString,
        ) -> QString;

        /// The same ids as the list draws them now, without flushing: what a
        /// press on a header's answer may send.
        #[qinvokable]
        #[cxx_name = "drawnPendingRowIdsForGroup"]
        fn drawn_pending_row_ids_for_group(
            self: &ConnectionsModel,
            program: &QString,
            level: i32,
            key: &QString,
            parent_domain: &QString,
        ) -> QString;

        /// Recompute `oldestPendingAgeSecs` (and the `retriedCount` role)
        /// against the current clock. Call this from a QML `Timer` tick
        /// (elapsed time changes with no new bridge message to trigger a
        /// recompute otherwise).
        #[qinvokable]
        #[cxx_name = "refreshPendingAge"]
        fn refresh_pending_age(self: Pin<&mut ConnectionsModel>);

        /// Test seam (`connections_model::retries`): a held-back count.
        #[qinvokable]
        #[cxx_name = "holdBackNoticesForTests"]
        fn hold_back_notices_for_tests(
            self: Pin<&mut ConnectionsModel>,
            program: &QString,
            host: &QString,
            count: i32,
            window_secs: i32,
        );

        /// Roll the headers' "last hour" / "today" counts to the wall clock
        /// (60 s QML `Timer`; `connections_model::verdict_windows`).
        #[qinvokable]
        #[cxx_name = "refreshVerdictWindows"]
        fn refresh_verdict_windows(self: Pin<&mut ConnectionsModel>);
    }

    // Protected base-class helpers inherited from QAbstractListModel.
    unsafe extern "RustQt" {
        #[inherit]
        #[cxx_name = "beginInsertRows"]
        unsafe fn begin_insert_rows(
            self: Pin<&mut ConnectionsModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endInsertRows"]
        unsafe fn end_insert_rows(self: Pin<&mut ConnectionsModel>);

        #[inherit]
        #[cxx_name = "beginRemoveRows"]
        unsafe fn begin_remove_rows(
            self: Pin<&mut ConnectionsModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endRemoveRows"]
        unsafe fn end_remove_rows(self: Pin<&mut ConnectionsModel>);

        #[inherit]
        #[cxx_name = "beginMoveRows"]
        unsafe fn begin_move_rows(
            self: Pin<&mut ConnectionsModel>,
            source_parent: &QModelIndex,
            source_first: i32,
            source_last: i32,
            destination_parent: &QModelIndex,
            destination_child: i32,
        ) -> bool;
        #[inherit]
        #[cxx_name = "endMoveRows"]
        unsafe fn end_move_rows(self: Pin<&mut ConnectionsModel>);

        #[inherit]
        #[cxx_name = "beginResetModel"]
        unsafe fn begin_reset_model(self: Pin<&mut ConnectionsModel>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        unsafe fn end_reset_model(self: Pin<&mut ConnectionsModel>);

        #[inherit]
        fn index(
            self: &ConnectionsModel,
            row: i32,
            column: i32,
            parent: &QModelIndex,
        ) -> QModelIndex;

        #[inherit]
        #[cxx_name = "dataChanged"]
        fn data_changed(
            self: Pin<&mut ConnectionsModel>,
            top_left: &QModelIndex,
            bottom_right: &QModelIndex,
            roles: &QList_i32,
        );
    }

    impl cxx_qt::Threading for ConnectionsModel {}
}

/// Rust-side state for [`qobject::ConnectionsModel`].
pub struct ConnectionsModelRust {
    store: RowStore,
    /// Repeated event rows shown as one (issue #55), in front of `store`
    /// and `grouping`.
    collapse: RowCollapse,
    /// Process -> Domain group tree (Little-Snitch-parity grouped view),
    /// mirrored incrementally alongside `store` from every applied
    /// `ServerMessage` — see `apply_server_message`'s grouping-mirror step.
    grouping: GroupTree,
    /// Cached flattened projection the grouped view reads from `data()` /
    /// `row_count()`. Rebuilt (not the tree itself — see `connections::
    /// grouping` module docs) after every mutation and after every
    /// expand/collapse toggle.
    grouped_projection: Vec<VisibleEntry>,
    /// Backing field for the `grouped` qproperty — see its doc comment in
    /// the `#[cxx_qt::bridge]` block. Defaults to `true` (grouped view).
    grouped: bool,
    count: i32,
    matching_count: i32,
    geo_scope_kind: QString,
    geo_scope_key: QString,
    destination_pivot_kind: QString,
    destination_pivot_key: QString,
    // Only explicit JSON/demo injection uses synchronous fixture preparation.
    // The live bridge feed always supplies off-thread prepared facts.
    fixture_geo_preparer: Option<crate::geo::prepared::GeoMessagePreparer>,
    pending_count: i32,
    total_count: i32,
    /// Backing field for the `oldestPendingAgeSecs` qproperty. See its doc
    /// comment in the `#[cxx_qt::bridge]` block.
    oldest_pending_age_secs: i32,
    /// Id of the row the user currently has selected (empty = none). Fed from
    /// QML via `setCurrentRowId`; consulted by the auto-select policy.
    current_row_id: String,
    source_session: Option<u64>,
    /// Grouped-mode debounce buffer: messages received but not yet applied.
    /// Only used when the bridge runtime is available to schedule the flush;
    /// see `apply_server_message`. Never touched in flat mode.
    pending_grouped_msgs: Vec<BufferedConnectionMessage>,
    /// Whether a debounced flush is already scheduled for the buffer above.
    grouped_flush_scheduled: bool,
    /// The firewall's rules and the rule button commands in flight, behind
    /// the `levelRuleState` and `levelRuleName` roles.
    level_rules: LevelRules,
    /// Backing fields for the `filter*` qproperties.
    filter_text: QString,
    filter_active: bool,
    filter_summary: QString,
    filter_since_ms: i64,
    filter_pending_only: bool,
    filter_denied_only: bool,
    filter_needs_attention: bool,
    background_count: i32,
    background_programs: i32,
    new_program_count: i32,
    baseline_notice: QString,
    background_available: bool,
    /// First-seen state behind "handled" (0c).
    seen: crate::connections::seen_programs::SeenPrograms,
    /// The group's figures, per row (0c).
    handled_counts: crate::connections::attention::HandledCounts,
    /// Whether this session's rules snapshot has arrived: a clear revokes
    /// collapsing until the next `SetRules`, so replayed rows are never
    /// collapsed by the previous session's rules.
    attention_armed: bool,
    /// The Settings default duration the rule roles are computed with.
    duration: level_rule_actions::DurationCache,
    /// Behind the `retriedCount` role (`retries`), and its test seam.
    held_back_rows: HashMap<String, u32>,
    held_back_shown: bool,
    /// `silent_mode::evictions()` when the needs-rule marks were last drawn.
    evictions_drawn: u64,
    held_back_for_tests: Option<crate::bridge_runtime::HeldBackNotices>,
}

impl Default for ConnectionsModelRust {
    fn default() -> Self {
        Self {
            store: RowStore::with_filter({
                let mut filter = ConnectionFilter::default()
                    .with_geo(crate::geo::shared_resolver())
                    .prepared_only();
                filter.set_needs_attention(true);
                filter
            }),
            collapse: RowCollapse::default(),
            grouping: GroupTree::default(),
            grouped_projection: Vec::new(),
            grouped: true,
            count: 0,
            matching_count: 0,
            geo_scope_kind: QString::default(),
            geo_scope_key: QString::default(),
            destination_pivot_kind: QString::default(),
            destination_pivot_key: QString::default(),
            fixture_geo_preparer: None,
            pending_count: 0,
            total_count: 0,
            oldest_pending_age_secs: -1,
            current_row_id: String::new(),
            source_session: None,
            pending_grouped_msgs: Vec::new(),
            grouped_flush_scheduled: false,
            level_rules: LevelRules::default(),
            filter_text: QString::default(),
            filter_active: false,
            filter_summary: QString::default(),
            filter_since_ms: 0,
            filter_pending_only: false,
            filter_denied_only: false,
            filter_needs_attention: true,
            background_count: 0,
            background_programs: 0,
            new_program_count: 0,
            baseline_notice: QString::default(),
            background_available: false,
            seen: Default::default(),
            handled_counts: Default::default(),
            attention_armed: false,
            duration: level_rule_actions::DurationCache::default(),
            held_back_rows: HashMap::new(),
            held_back_shown: false,
            evictions_drawn: 0,
            held_back_for_tests: None,
        }
    }
}
