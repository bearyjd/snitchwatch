//! `RulesModel` — the `QAbstractListModel` backing the Rules tab (Task 10).
//!
//! The pure fold logic lives in [`crate::rules::row_store`] and is
//! unit-tested without Qt. This is the thin cxx-qt wrapper:
//!   * exposes the flat rule list (roles below) to `RulesPage.qml`,
//!   * `setEnabled(name, enabled)` / `deleteRule(name)` are `qinvokable`s that emit
//!     the bridge's typed `ClientMessage` (JSON) for the live feed to
//!     forward — mirroring `BlocklistsModel::subscribe`/`unsubscribe`'s "emit
//!     signal, no local mutation, wait for the server round-trip" pattern.
//!     Each asks for a result; the result's note is `commandNote` (#152,
//!     `rules::command_notes`).
//!
//! Rule list updates are low-frequency whole-list replaces/upserts (same
//! reasoning as `BlocklistsModel`), so this wrapper brackets every applied
//! change with `beginResetModel`/`endResetModel`.

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt::Threading;
use cxx_qt_lib::{
    QByteArray, QHash, QHashPair_i32_QByteArray, QList, QModelIndex, QString, QVariant,
};

use crate::rules::command_notes::{Applied, CommandNotes, RuleState};
use crate::rules::hits::{RowHits, RuleHitsView};
use crate::rules::insights::row::row_insights;
use crate::rules::insights::shadow::Analysis;
use crate::rules::insights::state::AnalysisState;
use crate::rules::row_store::RulesStore;
use crate::rules::simulator::SimulationForm;
use snitchwatch_bridge::rule_policy::PolicyContext;
use snitchwatch_bridge::ws_messages::{ClientMessage, ServerMessage};

// Roles.
const ROLE_NAME: i32 = 0;
const ROLE_ENABLED: i32 = 1;
const ROLE_ACTION: i32 = 2;
const ROLE_DURATION: i32 = 3;
const ROLE_OPERATOR_SUMMARY: i32 = 4;
const ROLE_PRECEDENCE: i32 = 5;
const ROLE_SOURCE: i32 = 6;
const ROLE_BLOCKLIST_ID: i32 = 7;
const ROLE_DISPLAY_NAME: i32 = 8;
const ROLE_READ_ONLY_REASON: i32 = 9;
const ROLE_DELETABLE: i32 = 10;
// Issue #44: a pre-#50 Snitchwatch rule that matches every program.
const ROLE_APPLIES_TO_ALL_APPS: i32 = 11;
const ROLE_ALL_APPS_HINT: i32 = 12;
// P2.6 Part 1: how often the rule decided a connection (`rules::hits`).
const ROLE_HITS_COUNTED: i32 = 13;
const ROLE_HIT_COUNT: i32 = 14;
const ROLE_LAST_HIT_MS: i32 = 15;
const ROLE_HITS_NOTE: i32 = 16;
// P2.6 Part 2: unused / no-hits badges and shadowed-rule findings
// (`rules::insights`).
const ROLE_HIT_BADGE_KIND: i32 = 17;
const ROLE_HIT_BADGE_MS: i32 = 18;
const ROLE_SHADOW_KIND: i32 = 19;
const ROLE_SHADOW_TEXT: i32 = 20;
const ROLE_SHADOW_BY: i32 = 21;
// Prompt-slot D: a recommended rule is read-only but can be turned on/off.
const ROLE_TOGGLEABLE: i32 = 22;
/// How the rule takes part in the daemon's decision (issue #102).
const ROLE_HOW_IT_DECIDES: i32 = 23;
/// The flagged row's badge (issues #44, #64).
const ROLE_FLAG_BADGE: i32 = 24;
/// Where the rule comes from, and its section's heading (`rules::sections`).
const ROLE_SOURCE_LABEL: i32 = 25;
const ROLE_SECTION_LABEL: i32 = 26;
/// Why the connected daemon doesn't load the rule (`rules::daemon_refusal`).
const ROLE_NOT_LOADED_REASON: i32 = 27;
/// R06: duplicate / over-broad findings (`rules::insights::overlap`).
const ROLE_OVERLAP_KIND: i32 = 28;
const ROLE_OVERLAP_TEXT: i32 = 29;
const ROLE_OVERLAP_BY: i32 = 30;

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
        /// Flat rule list, bound by `RulesPage.qml`.
        #[qobject]
        #[qml_element]
        #[base = QAbstractListModel]
        #[qproperty(i32, count)]
        /// How many rules apply to every app (issue #44); see
        /// `rules::all_apps`.
        #[qproperty(i32, legacy_host_only_count, cxx_name = "legacyHostOnlyCount")]
        /// The hit counts' summary as JSON (`rules::hits`): whether the
        /// bridge counts at all, since when, whether hits may be missing,
        /// and whether the counts are saved. Empty until a `RuleHits`
        /// arrives from the live session.
        #[qproperty(QString, hits_info_json, cxx_name = "hitsInfoJson")]
        /// What the list leaves out, as plain text (issue #61); "" when
        /// nothing is.
        #[qproperty(QString, not_shown_text, cxx_name = "notShownText")]
        /// The hint that the firewall service reports a different number of
        /// rules than the list holds (issue #65); "" when it doesn't.
        #[qproperty(QString, count_hint_text, cxx_name = "countHintText")]
        /// Whether the bridge has the firewall service's rule list: false
        /// until one arrives, and while the bridge has none (PR #106
        /// review), so an empty list isn't called "No rules yet".
        #[qproperty(bool, listed)]
        /// The on-demand rule analysis' state as JSON
        /// (`rules::insights::state`): `idle`, `running`, `done`, `tooMany`
        /// or `stale`, with the count of each kind of finding.
        #[qproperty(QString, analysis_json, cxx_name = "analysisJson")]
        /// What the bridge said about the page's toggles and deletes
        /// (#152), per rule (`rules::command_notes`), as a JSON array of
        /// `{rule, shown, text}`, oldest first. Plain text.
        #[qproperty(QString, command_notes_json, cxx_name = "commandNotesJson")]
        /// The same notes as plain-text lines, "<rule>: <note>"; "" when
        /// there are none.
        #[qproperty(QString, command_notes_text, cxx_name = "commandNotesText")]
        type RulesModel = super::RulesModelRust;

        /// A result for one of the page's toggles or deletes arrived (Ok or
        /// not). A refusal re-sends no list, so the page re-reads its rule.
        #[qsignal]
        #[cxx_name = "commandFinished"]
        fn command_finished(self: Pin<&mut RulesModel>);

        /// Emitted with a JSON-encoded `ClientMessage` (`UpdateRule` /
        /// `DeleteRule`) for the live bridge feed to forward.
        #[qsignal]
        #[cxx_name = "ruleChangeRequested"]
        fn rule_change_requested(self: Pin<&mut RulesModel>, json: QString);

        #[qinvokable]
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &RulesModel, _parent: &QModelIndex) -> i32;

        #[qinvokable]
        #[cxx_override]
        unsafe fn data(self: &RulesModel, index: &QModelIndex, role: i32) -> QVariant;

        #[qinvokable]
        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &RulesModel) -> QHash_i32_QByteArray;

        #[qinvokable]
        #[cxx_name = "applyServerMessageJson"]
        fn apply_server_message_json(self: Pin<&mut RulesModel>, json: &QString);

        /// Start the live outbound feed (Task 13): subscribe to the bridge's
        /// `ServerMessage` broadcast and queue rule-list messages onto the Qt
        /// thread. No-op when the bridge isn't running. Called from QML
        /// `Component.onCompleted`.
        #[qinvokable]
        #[cxx_name = "startBridgeFeed"]
        fn start_bridge_feed(self: Pin<&mut RulesModel>);

        /// Set a rule's enabled flag (emits `UpdateRule` with the rule's full
        /// payload, `enabled` set to the given value, every other field
        /// preserved). The desired value, not a flip: see
        /// `RulesStore::rule_json_with_enabled`. Returns its request id, or
        /// "" when nothing was sent.
        #[qinvokable]
        #[cxx_name = "setEnabled"]
        fn set_enabled(self: Pin<&mut RulesModel>, name: &QString, enabled: bool) -> QString;

        /// Delete a rule by name (emits `DeleteRule`). Returns its request
        /// id, or "" when nothing was sent.
        #[qinvokable]
        #[cxx_name = "deleteRule"]
        fn delete_rule(self: Pin<&mut RulesModel>, name: &QString) -> QString;

        /// Look up a rule by name (Little-Snitch-parity rule-match
        /// diagnostics' "Show rule" jump, invoked from `ConnectionsPage.qml`'s
        /// inspector once the Rules tab is on screen). Returns a JSON object
        /// describing the rule and its precedence position — the same
        /// shape `RulesPage.qml`'s inspector already renders from, so it can
        /// just re-populate its `inspect*` properties and open the sheet —
        /// or an empty string if no rule by that name is known yet (e.g. the
        /// live feed hasn't delivered a `SetRules` since the connection was
        /// decided).
        #[qinvokable]
        #[cxx_name = "selectRuleByName"]
        fn select_rule_by_name(self: Pin<&mut RulesModel>, name: &QString) -> QString;

        /// Analyze the rules for ones that can never decide a connection
        /// (`rules::insights::shadow`), on a worker thread. Findings show on
        /// the rows until the rule list changes. Reads the list; changes
        /// nothing.
        #[qinvokable]
        fn analyze(self: Pin<&mut RulesModel>);

        /// Current, read-only Rule Health findings.
        #[qinvokable]
        #[cxx_name = "healthJson"]
        fn health_json(self: &RulesModel) -> QString;

        #[qinvokable]
        #[cxx_name = "ruleScheduleJson"]
        fn rule_schedule_json(self: &RulesModel) -> QString;

        /// Rule-match simulator (Little-Snitch-parity "Simulate" panel on
        /// `RulesPage.qml`): evaluate a candidate connection against the
        /// currently cached rules the way opensnitchd v1.8.0 does (see
        /// `rules::simulator`'s module docs for exactly what is and isn't
        /// reproduced). `form_json` is the sheet's fields as typed, one JSON
        /// object (`rules::simulator::SimulationForm`); a blank advanced
        /// field means unknown. Pure, synchronous, in-memory evaluation over
        /// already-cached data — never touches the network or the Qt event
        /// loop's async machinery. It runs on the calling (UI) thread and
        /// compiles each regular expression it meets, which for a very large
        /// pattern takes a fraction of a second.
        /// Returns a JSON-encoded `rules::simulator::SimulationResult`, or an
        /// empty string if `form_json` isn't a form.
        #[qinvokable]
        #[cxx_name = "simulate"]
        fn simulate(self: &RulesModel, form_json: &QString) -> QString;

        /// A rule for the rule editor (P2.1): `rules::editor_view::Editable`
        /// as JSON (its wire form, and why Edit isn't available, empty when
        /// it is), or empty for an unknown name.
        #[qinvokable]
        #[cxx_name = "editableRuleJson"]
        fn editable_rule_json(self: &RulesModel, name: &QString) -> QString;

        /// A copy of a cached rule for the rule editor (R02): like
        /// `editableRuleJson`, with the rule's `name` already a new unique
        /// one, and `notEditable` worded for Clone. Read-only: nothing is
        /// created. Empty for an unknown name.
        #[qinvokable]
        #[cxx_name = "cloneableRuleJson"]
        fn cloneable_rule_json(self: &RulesModel, name: &QString) -> QString;
    }

    unsafe extern "RustQt" {
        #[inherit]
        #[cxx_name = "beginResetModel"]
        unsafe fn begin_reset_model(self: Pin<&mut RulesModel>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        unsafe fn end_reset_model(self: Pin<&mut RulesModel>);

        #[inherit]
        fn index(self: &RulesModel, row: i32, column: i32, parent: &QModelIndex) -> QModelIndex;

        #[inherit]
        #[cxx_name = "dataChanged"]
        fn data_changed(
            self: Pin<&mut RulesModel>,
            top_left: &QModelIndex,
            bottom_right: &QModelIndex,
            roles: &QList_i32,
        );
    }

    impl cxx_qt::Threading for RulesModel {}
}

/// Rust-side state for [`qobject::RulesModel`].
#[derive(Default)]
pub struct RulesModelRust {
    schedule_session: Option<u64>,
    store: RulesStore,
    count: i32,
    legacy_host_only_count: i32,
    hits: RuleHitsView,
    hits_info_json: QString,
    not_shown_text: QString,
    count_hint_text: QString,
    listed: bool,
    /// Whether a `RulesNotShown` arrived: from then on only it says whether
    /// there is a list (PR #106 review N8).
    says_listed: bool,
    analysis: AnalysisState,
    analysis_json: QString,
    command_notes_json: QString,
    command_notes_text: QString,
    /// The page's toggles and deletes waiting for a result (#152).
    commands: CommandNotes,
    /// What the live session's daemon refuses (`DaemonPolicy`).
    daemon_policy: PolicyContext,
}

impl qobject::RulesModel {
    fn row_count(&self, _parent: &QModelIndex) -> i32 {
        self.store.len() as i32
    }

    unsafe fn data(&self, index: &QModelIndex, role: i32) -> QVariant {
        let row = index.row() as usize;
        let Some(rule) = self.store.row(row) else {
            return QVariant::default();
        };
        match role {
            ROLE_NAME => QVariant::from(&QString::from(&rule.name)),
            ROLE_DISPLAY_NAME => QVariant::from(&QString::from(rule.shown_name())),
            ROLE_READ_ONLY_REASON => QVariant::from(&QString::from(
                rule.read_only_reason.as_deref().unwrap_or_default(),
            )),
            ROLE_DELETABLE => QVariant::from(&rule.can_delete()),
            ROLE_TOGGLEABLE => QVariant::from(&rule.can_toggle()),
            // Flagged: all apps (#44), or an unidentified program (#64).
            ROLE_APPLIES_TO_ALL_APPS => QVariant::from(&rule.flagged()),
            ROLE_FLAG_BADGE => QVariant::from(&QString::from(rule.flag_badge())),
            ROLE_SOURCE_LABEL => QVariant::from(&QString::from(rule.source().label())),
            ROLE_SECTION_LABEL => QVariant::from(&QString::from(
                &crate::rules::sections::section_label(&self.store, row).unwrap_or_default(),
            )),
            ROLE_ALL_APPS_HINT => {
                QVariant::from(&QString::from(&rule.all_apps_hint().unwrap_or_default()))
            }
            ROLE_HITS_COUNTED..=ROLE_HITS_NOTE => self.hits_data(rule, role),
            ROLE_HIT_BADGE_KIND..=ROLE_SHADOW_BY | ROLE_OVERLAP_KIND..=ROLE_OVERLAP_BY => {
                self.insight_data(rule, role)
            }
            ROLE_ENABLED => QVariant::from(&rule.enabled),
            ROLE_HOW_IT_DECIDES => {
                QVariant::from(&QString::from(crate::rules::deciding::how_it_decides(rule)))
            }
            ROLE_ACTION => QVariant::from(&QString::from(&rule.action_label())),
            ROLE_DURATION => QVariant::from(&QString::from(&rule.duration)),
            ROLE_OPERATOR_SUMMARY => QVariant::from(&QString::from(&rule.operator_summary())),
            ROLE_PRECEDENCE => QVariant::from(&(row as i32)),
            ROLE_SOURCE => QVariant::from(&QString::from(rule.source().key())),
            ROLE_BLOCKLIST_ID => QVariant::from(&QString::from(&rule.source().blocklist_id())),
            ROLE_NOT_LOADED_REASON => QVariant::from(&QString::from(
                crate::rules::daemon_refusal::not_loaded_reason(rule, self.daemon_policy)
                    .unwrap_or_default(),
            )),
            _ => QVariant::default(),
        }
    }

    fn role_names(&self) -> QHash<QHashPair_i32_QByteArray> {
        let mut roles = QHash::<QHashPair_i32_QByteArray>::default();
        roles.insert(ROLE_NAME, QByteArray::from("name"));
        roles.insert(ROLE_DISPLAY_NAME, QByteArray::from("displayName"));
        roles.insert(ROLE_READ_ONLY_REASON, QByteArray::from("readOnlyReason"));
        roles.insert(ROLE_DELETABLE, QByteArray::from("deletable"));
        roles.insert(ROLE_TOGGLEABLE, QByteArray::from("toggleable"));
        roles.insert(ROLE_ENABLED, QByteArray::from("enabled"));
        // Named `ruleAction` (not `action`) because `Controls.ItemDelegate`
        // (an `AbstractButton` subclass) already declares a built-in `action`
        // property (for binding a `QQuickAction`) — reusing that name here
        // silently breaks delegate component creation with no diagnostic.
        roles.insert(ROLE_ACTION, QByteArray::from("ruleAction"));
        roles.insert(ROLE_DURATION, QByteArray::from("duration"));
        roles.insert(ROLE_OPERATOR_SUMMARY, QByteArray::from("operatorSummary"));
        roles.insert(ROLE_PRECEDENCE, QByteArray::from("precedence"));
        roles.insert(ROLE_SOURCE, QByteArray::from("source"));
        roles.insert(ROLE_BLOCKLIST_ID, QByteArray::from("blocklistId"));
        roles.insert(
            ROLE_APPLIES_TO_ALL_APPS,
            QByteArray::from("appliesToAllApps"),
        );
        roles.insert(ROLE_ALL_APPS_HINT, QByteArray::from("allAppsHint"));
        roles.insert(ROLE_HITS_COUNTED, QByteArray::from("hitsCounted"));
        roles.insert(ROLE_HIT_COUNT, QByteArray::from("hitCount"));
        roles.insert(ROLE_LAST_HIT_MS, QByteArray::from("lastHitMs"));
        roles.insert(ROLE_HITS_NOTE, QByteArray::from("hitsNote"));
        roles.insert(ROLE_HIT_BADGE_KIND, QByteArray::from("hitBadgeKind"));
        roles.insert(ROLE_HIT_BADGE_MS, QByteArray::from("hitBadgeMs"));
        roles.insert(ROLE_SHADOW_KIND, QByteArray::from("shadowKind"));
        roles.insert(ROLE_SHADOW_TEXT, QByteArray::from("shadowText"));
        roles.insert(ROLE_SHADOW_BY, QByteArray::from("shadowBy"));
        roles.insert(ROLE_OVERLAP_KIND, QByteArray::from("overlapKind"));
        roles.insert(ROLE_OVERLAP_TEXT, QByteArray::from("overlapText"));
        roles.insert(ROLE_OVERLAP_BY, QByteArray::from("overlapBy"));
        roles.insert(ROLE_HOW_IT_DECIDES, QByteArray::from("howItDecides"));
        roles.insert(ROLE_FLAG_BADGE, QByteArray::from("flagBadge"));
        roles.insert(ROLE_SOURCE_LABEL, QByteArray::from("sourceLabel"));
        roles.insert(ROLE_SECTION_LABEL, QByteArray::from("sectionLabel"));
        roles.insert(ROLE_NOT_LOADED_REASON, QByteArray::from("notLoadedReason"));
        roles
    }

    /// The insight roles of one row (`rules::insights::row`).
    fn insight_data(&self, rule: &crate::rules::row_store::Rule, role: i32) -> QVariant {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        let row = row_insights(rule, &self.hits, &self.analysis, now_ms);
        match role {
            ROLE_HIT_BADGE_KIND => QVariant::from(&QString::from(row.hit_badge_kind)),
            ROLE_HIT_BADGE_MS => QVariant::from(&row.hit_badge_ms),
            ROLE_SHADOW_KIND => QVariant::from(&QString::from(row.shadow_kind)),
            ROLE_SHADOW_TEXT => QVariant::from(&QString::from(&row.shadow_text)),
            ROLE_OVERLAP_KIND => QVariant::from(&QString::from(row.overlap_kind)),
            ROLE_OVERLAP_TEXT => QVariant::from(&QString::from(&row.overlap_text)),
            ROLE_OVERLAP_BY => QVariant::from(&QString::from(&row.overlap_by)),
            _ => QVariant::from(&QString::from(&row.shadow_by)),
        }
    }

    /// The hit-count roles of one row. `hitsCounted` is false (and the count
    /// and time zero) whenever there is no count to stand behind; `hitsNote`
    /// says why for a rule that can't be counted.
    fn hits_data(&self, rule: &crate::rules::row_store::Rule, role: i32) -> QVariant {
        let hits = self.hits.for_rule(rule);
        match role {
            ROLE_HITS_COUNTED => QVariant::from(&matches!(hits, RowHits::Counted { .. })),
            ROLE_HIT_COUNT => QVariant::from(&hits.count_for_model()),
            ROLE_LAST_HIT_MS => QVariant::from(&match hits {
                RowHits::Counted {
                    last_hit_unix_ms, ..
                } => last_hit_unix_ms as f64,
                _ => 0.0,
            }),
            _ => QVariant::from(&QString::from(hits.note())),
        }
    }

    fn apply_server_message_json(self: Pin<&mut Self>, json: &QString) {
        match serde_json::from_str::<ServerMessage>(&json.to_string()) {
            Ok(msg) => self.apply_server_message(msg),
            Err(e) => tracing::warn!(error = %e, "RulesModel: bad ServerMessage JSON"),
        }
    }

    fn set_enabled(self: Pin<&mut Self>, name: &QString, enabled: bool) -> QString {
        let name = name.to_string();
        let Some(rule) = self.store.rule_json_with_enabled(&name, enabled) else {
            tracing::warn!(
                name_len = name.len(),
                "RulesModel: setEnabled for an unknown or read-only rule, ignored"
            );
            return QString::default();
        };
        let applied = Applied::Enabled(enabled);
        self.send_command(&name.clone(), applied, |request_id| {
            ClientMessage::UpdateRule {
                rule_id: name,
                rule,
                request_id: Some(request_id),
                reply: None,
            }
        })
    }

    fn delete_rule(self: Pin<&mut Self>, name: &QString) -> QString {
        let name = name.to_string();
        if !self.store.is_deletable(&name) {
            tracing::warn!(
                name_len = name.len(),
                "RulesModel: deleteRule for an unknown or read-only rule, ignored"
            );
            return QString::default();
        }
        self.send_command(&name.clone(), Applied::Absent, |request_id| {
            ClientMessage::DeleteRule {
                rule_id: name,
                request_id: Some(request_id),
                reply: None,
            }
        })
    }

    /// Emit the command about rule `name` that `message` builds under a new
    /// request id, waiting for its result; that rule's note goes. `applied`:
    /// the rule once the command applies. Returns the id.
    fn send_command(
        mut self: Pin<&mut Self>,
        name: &str,
        applied: Applied,
        message: impl FnOnce(String) -> ClientMessage,
    ) -> QString {
        let request_id = crate::rule_commands::next_request_id("rules");
        let shown = self
            .store
            .find_by_name(name)
            .map_or(name, |rule| rule.shown_name())
            .to_string();
        let before = Self::rule_state(&self.store, name);
        let forgot = self.as_mut().rust_mut().commands.sent(
            request_id.clone(),
            name,
            &shown,
            before,
            applied,
        );
        if forgot {
            self.as_mut().publish_command_notes();
        }
        self.emit_client(message(request_id.clone()));
        QString::from(&request_id)
    }

    fn select_rule_by_name(self: Pin<&mut Self>, name: &QString) -> QString {
        let name = name.to_string();
        match crate::rules::row_store::found_rule_json(&self.store, &name) {
            Some(json) => QString::from(&json),
            None => QString::from(""),
        }
    }

    fn simulate(&self, form_json: &QString) -> QString {
        let form = match serde_json::from_str::<SimulationForm>(&form_json.to_string()) {
            Ok(form) => form,
            Err(e) => {
                tracing::warn!(error = %e, "RulesModel: bad simulate form JSON");
                return QString::from("");
            }
        };
        let input = crate::rules::simulator::SimulationInput {
            refuse_source_network: self.daemon_policy.refuse_source_network,
            ..form.to_input()
        };
        let result = crate::rules::simulator::simulate(&self.store, &input);
        match serde_json::to_string(&result) {
            Ok(json) => QString::from(&json),
            Err(e) => {
                tracing::error!(error = %e, "RulesModel: simulate result serialize failed");
                QString::from("")
            }
        }
    }

    fn editable_rule_json(&self, name: &QString) -> QString {
        crate::rules::editor_view::editable_in(&self.store, &name.to_string())
            .and_then(|editable| serde_json::to_string(&editable).ok())
            .map(|json| QString::from(&json))
            .unwrap_or_default()
    }

    fn cloneable_rule_json(&self, name: &QString) -> QString {
        crate::rules::duplicate::cloneable_in(&self.store, &name.to_string())
            .and_then(|editable| serde_json::to_string(&editable).ok())
            .map(|json| QString::from(&json))
            .unwrap_or_default()
    }

    fn start_bridge_feed(self: Pin<&mut Self>) {
        let Some(handles) = crate::bridge_runtime::handles() else {
            tracing::warn!("RulesModel: bridge not running; live feed disabled");
            return;
        };
        let qt_thread = self.qt_thread();
        // A disconnect or new session sends no frame: re-read the runtime's
        // policy on every link change so a gone daemon's notes don't stay.
        let (link_thread, link_handles) = (qt_thread.clone(), handles.clone());
        let mut link_rx = crate::bridge_runtime::link_wake::subscribe();
        handles.runtime().spawn(async move {
            while link_rx.changed().await.is_ok() {
                // Read at apply time on the Qt thread: an earlier read could go stale.
                let handles = link_handles.clone();
                if link_thread
                    .queue(move |qobject| qobject.set_daemon_policy(handles.daemon_policy()))
                    .is_err()
                {
                    break;
                }
            }
        });
        let session_handles = handles.clone();
        crate::bridge_dispatch::spawn_feed_until(
            &handles,
            crate::result_feed::gone(&qt_thread),
            "RulesModel",
            interests_rules_and_results,
            move |connection_id, msg, json| {
                let snapshot = matches!(msg, ServerMessage::SetRules { .. });
                let session_handles = session_handles.clone();
                let _ = qt_thread.queue(move |mut qobject| {
                    if !session_handles.is_current_session(connection_id) {
                        return;
                    }
                    qobject.as_mut().note_session(connection_id);
                    if snapshot {
                        qobject.as_mut().rust_mut().schedule_session = Some(connection_id);
                    }
                    // Kept by the runtime: sent once, maybe before this feed.
                    qobject
                        .as_mut()
                        .set_daemon_policy(session_handles.daemon_policy());
                    qobject.apply_server_message_json(&QString::from(&json));
                });
            },
        );
    }
}

/// The rules feed's messages, and rule command results. One feed keeps them
/// in the order the bridge sent them, but notes don't rely on it: the
/// bridge doesn't promise a list before its result (`rules::command_notes`).
fn interests_rules_and_results(msg: &ServerMessage) -> bool {
    crate::bridge_dispatch::interests_rules(msg)
        || crate::rule_commands::interests_rule_results(msg)
        || crate::bridge_dispatch::interests_daemon_policy(msg)
}

impl qobject::RulesModel {
    /// A message from bridge session `connection_id` is about to be applied:
    /// hit counts, waits and notes of an earlier session are forgotten first.
    fn note_session(mut self: Pin<&mut Self>, connection_id: u64) {
        if self
            .as_mut()
            .rust_mut()
            .commands
            .note_session(connection_id)
        {
            self.as_mut().publish_command_notes();
        }
        if self.as_mut().rust_mut().hits.note_session(connection_id) {
            self.refresh_hits();
        }
    }

    /// The rule `name` as the list shows it, to tell a later change.
    fn rule_state(store: &RulesStore, name: &str) -> RuleState {
        store
            .find_by_name(name)
            .and_then(|rule| serde_json::to_string(rule).ok())
    }

    fn publish_command_notes(mut self: Pin<&mut Self>) {
        let json = serde_json::to_string(self.commands.notes()).unwrap_or_default();
        let text = self.commands.text();
        self.as_mut().set_command_notes_json(QString::from(&json));
        self.as_mut().set_command_notes_text(QString::from(&text));
    }

    /// Re-reads the hit-count roles of every row and the summary.
    fn refresh_hits(mut self: Pin<&mut Self>) {
        let info = QString::from(&self.hits.info_json());
        self.as_mut().set_hits_info_json(info);
        let rows = self.store.len() as i32;
        if rows == 0 {
            return;
        }
        let first = self.index(0, 0, &QModelIndex::default());
        let last = self.index(rows - 1, 0, &QModelIndex::default());
        let mut roles = QList::<i32>::default();
        for role in [
            ROLE_HITS_COUNTED,
            ROLE_HIT_COUNT,
            ROLE_LAST_HIT_MS,
            ROLE_HITS_NOTE,
            ROLE_HIT_BADGE_KIND,
            ROLE_HIT_BADGE_MS,
        ] {
            roles.append(role);
        }
        self.as_mut().data_changed(&first, &last, &roles);
    }

    fn publish_analysis(mut self: Pin<&mut Self>) {
        let json = QString::from(&self.analysis.summary_json());
        self.as_mut().set_analysis_json(json);
    }

    /// The analysis finished (or went stale): show it on the rows, then say
    /// so in the summary, so a reader of the summary never sees older rows.
    fn finish_analysis(mut self: Pin<&mut Self>, generation: u64, analysis: Analysis) {
        self.as_mut()
            .rust_mut()
            .analysis
            .finish(generation, analysis);
        self.as_mut().refresh_findings();
        self.as_mut().publish_analysis();
    }

    /// Re-reads the finding roles of every row.
    fn refresh_findings(mut self: Pin<&mut Self>) {
        let rows = self.store.len() as i32;
        if rows == 0 {
            return;
        }
        let first = self.index(0, 0, &QModelIndex::default());
        let last = self.index(rows - 1, 0, &QModelIndex::default());
        let mut roles = QList::<i32>::default();
        for role in [
            ROLE_SHADOW_KIND,
            ROLE_SHADOW_TEXT,
            ROLE_SHADOW_BY,
            ROLE_OVERLAP_KIND,
            ROLE_OVERLAP_TEXT,
            ROLE_OVERLAP_BY,
        ] {
            roles.append(role);
        }
        self.as_mut().data_changed(&first, &last, &roles);
    }

    fn health_json(&self) -> QString {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        let rules = if self.listed { self.store.rules() } else { &[] };
        QString::from(&crate::rules::insights::health::health_json(
            rules,
            &self.hits,
            &self.analysis,
            now_ms,
        ))
    }

    fn rule_schedule_json(&self) -> QString {
        if !self.listed || !crate::policy_schedule::current(self.schedule_session) {
            return QString::default();
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok());
        let Some(now) = now else {
            return QString::default();
        };
        let report = crate::policy_schedule::timed_rules(
            self.store.rules(),
            now,
            !self.not_shown_text.to_string().is_empty() || !self.count_hint_text.to_string().is_empty(),
        );
        QString::from(&report.to_string())
    }

    fn analyze(mut self: Pin<&mut Self>) {
        let Some(run) = self.as_mut().rust_mut().analysis.start() else {
            return;
        };
        // Starting drops the findings of the last run.
        self.as_mut().refresh_findings();
        self.as_mut().publish_analysis();
        let rules = self.store.rules().to_vec();
        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            // `None`: the rule list changed meanwhile and nobody wants this.
            let Some((generation, analysis)) = run.execute(&rules) else {
                return;
            };
            let _ = qt_thread.queue(move |qobject| qobject.finish_analysis(generation, analysis));
        });
    }

    /// What the daemon refuses changed: re-read the rows' notes about it.
    fn set_daemon_policy(mut self: Pin<&mut Self>, policy: PolicyContext) {
        if self.daemon_policy == policy {
            return;
        }
        self.as_mut().rust_mut().daemon_policy = policy;
        let rows = self.store.len() as i32;
        if rows > 0 {
            let first = self.index(0, 0, &QModelIndex::default());
            let last = self.index(rows - 1, 0, &QModelIndex::default());
            let mut roles = QList::<i32>::default();
            roles.append(ROLE_NOT_LOADED_REASON);
            self.as_mut().data_changed(&first, &last, &roles);
        }
    }

    pub fn apply_server_message(mut self: Pin<&mut Self>, msg: ServerMessage) {
        // The runtime's policy when it runs (a frame it dropped changes nothing).
        let live = crate::bridge_runtime::handles().map(|h| h.daemon_policy());
        if let Some(policy) = crate::rules::daemon_refusal::policy_after(&msg, live) {
            return self.set_daemon_policy(policy);
        }
        if let ServerMessage::RuleCommandResult { .. } = msg {
            let finished = {
                let this = self.as_mut().rust_mut().get_mut();
                let store = &this.store;
                this.commands
                    .on_message(&msg, |name| Self::rule_state(store, name))
            };
            if let Some(changed) = finished {
                if changed {
                    self.as_mut().publish_command_notes();
                }
                self.as_mut().command_finished();
            }
            return;
        }
        // Counts change every few seconds on a busy system: only the count
        // roles are refreshed, never a model reset, which would throw away
        // the list's scroll position.
        if self.as_mut().rust_mut().hits.apply(&msg) {
            self.refresh_hits();
            return;
        }
        if let Some(text) = crate::rules::not_shown::not_shown_text(&msg) {
            self.as_mut().set_not_shown_text(QString::from(&text));
            if let Some(hint) = crate::rules::not_shown::count_hint_text(&msg) {
                self.as_mut().set_count_hint_text(QString::from(hint));
            }
            if let ServerMessage::RulesNotShown { listed, .. } = msg {
                self.as_mut().rust_mut().says_listed = true;
                self.as_mut().set_listed(listed);
            }
            return;
        }
        if matches!(msg, ServerMessage::SetRules { .. }) && !self.says_listed {
            // An older bridge sends a list only once it has one. A newer one
            // follows every list with `RulesNotShown`, which says; so a
            // withdrawal's empty list never shows "No rules yet" (N8).
            self.as_mut().set_listed(true);
        }
        let changed = {
            unsafe {
                self.as_mut().begin_reset_model();
            }
            let changed = self.as_mut().rust_mut().store.apply(&msg);
            // Findings are about the list they were computed from: they go
            // with it, inside the reset, so no view ever reads them against
            // a list they weren't computed from.
            if changed {
                self.as_mut().rust_mut().analysis.rules_changed();
            }
            unsafe {
                self.as_mut().end_reset_model();
            }
            changed
        };
        self.as_mut().publish_analysis();
        if changed {
            let dropped = {
                let this = self.as_mut().rust_mut().get_mut();
                let store = &this.store;
                this.commands
                    .rules_changed(|name| Self::rule_state(store, name))
            };
            if dropped {
                self.as_mut().publish_command_notes();
            }
            let n = self.store.len() as i32;
            self.as_mut().set_count(n);
            let flagged = self.store.legacy_host_only_count() as i32;
            self.as_mut().set_legacy_host_only_count(flagged);
        }
    }

    fn emit_client(mut self: Pin<&mut Self>, msg: ClientMessage) {
        match serde_json::to_string(&msg) {
            Ok(json) => self.as_mut().rule_change_requested(QString::from(&json)),
            Err(e) => tracing::error!(error = %e, "RulesModel: client message serialize failed"),
        }
    }
}

#[cfg(test)]
mod role_tests {
    /// Every role id is distinct (a range arm such as
    /// `ROLE_HIT_BADGE_KIND..=ROLE_SHADOW_BY` would otherwise swallow
    /// another role silently), and so is every role name.
    #[test]
    fn role_ids_and_names_are_unique() {
        let source = include_str!("rules_model.rs");
        let ids: Vec<&str> = source
            .lines()
            .filter_map(|line| line.strip_prefix("const ROLE_"))
            .filter_map(|rest| rest.split("i32 = ").nth(1))
            .map(|value| value.trim_end_matches(';'))
            .collect();
        assert!(ids.len() >= 30, "found {} role ids", ids.len());
        let unique: std::collections::BTreeSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "duplicate role ids: {ids:?}");
        let body = source
            .split("fn role_names(&self)")
            .nth(1)
            .and_then(|rest| rest.split("\n    }\n").next())
            .expect("role_names");
        let names: Vec<&str> = body
            .split("QByteArray::from(\"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .collect();
        assert_eq!(names.len(), ids.len(), "every role has a name");
        let unique: std::collections::BTreeSet<_> = names.iter().collect();
        assert_eq!(unique.len(), names.len(), "duplicate role names");
    }
}
