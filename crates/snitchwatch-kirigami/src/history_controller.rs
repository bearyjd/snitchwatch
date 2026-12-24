//! The history UI owns one page and a bounded trail of opaque cursors.
use std::pin::Pin;
use std::sync::atomic::AtomicU64;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use serde_json::{json, Value};
use snitchwatch_bridge::ws_messages::{ClientMessage, ServerMessage, HISTORY_CONSENT_TEXT_ID};
use tokio::sync::broadcast;

use crate::bridge_runtime::ReceivedServerMessage;
use crate::history_clear::{
    clear_result, lost_reply_notice, retention_request, unconfirmed_notice, Op, Previews, Purpose,
};
use crate::history_scoped::{self, Preview as ScopedPreview, Scope};
use crate::history_search::{event_keys, Applied, Failure, Next, Search, TOO_SLOW_TEXT};

const PAGE_SIZE: usize = 50;
const NEWER_LIMIT: usize = 32;
// The desktop process has one bridge client. Keep large private history
// replies out of its shared stream of live connection and prompt updates.
static HISTORY_REPLIES: LazyLock<broadcast::Sender<ReceivedServerMessage>> =
    LazyLock::new(|| broadcast::channel(4).0);

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(bool, available)]
        #[qproperty(bool, busy)]
        #[qproperty(bool, can_newer, cxx_name = "canNewer")]
        #[qproperty(bool, can_older, cxx_name = "canOlder")]
        #[qproperty(QString, status_json, cxx_name = "statusJson")]
        #[qproperty(QString, page_json, cxx_name = "pageJson")]
        #[qproperty(QString, evidence_json, cxx_name = "evidenceJson")]
        #[qproperty(QString, delete_json, cxx_name = "deleteJson")]
        #[qproperty(bool, control_available, cxx_name = "controlAvailable")]
        #[qproperty(QString, clear_json, cxx_name = "clearJson")]
        #[qproperty(bool, scoped_available, cxx_name = "scopedAvailable")]
        #[qproperty(QString, scoped_json, cxx_name = "scopedJson")]
        #[qproperty(i32, retention_continuation, cxx_name = "retentionContinuation")]
        #[qproperty(QString, notice)]
        #[qproperty(bool, filter_available, cxx_name = "filterAvailable")]
        #[qproperty(QString, search_json, cxx_name = "searchJson")]
        type HistoryController = super::HistoryControllerRust;

        #[qinvokable]
        fn start(self: Pin<&mut HistoryController>);
        #[qinvokable]
        fn poll(self: Pin<&mut HistoryController>);
        #[qinvokable]
        fn refresh(self: Pin<&mut HistoryController>);
        #[qinvokable]
        fn newer(self: Pin<&mut HistoryController>);
        #[qinvokable]
        fn older(self: Pin<&mut HistoryController>) -> bool;
        #[qinvokable]
        fn enable(self: Pin<&mut HistoryController>);
        #[qinvokable]
        fn disable(self: Pin<&mut HistoryController>);
        #[qinvokable]
        #[cxx_name = "previewDelete"]
        fn preview_delete(self: Pin<&mut HistoryController>);
        #[qinvokable]
        #[cxx_name = "confirmDelete"]
        fn confirm_delete(self: Pin<&mut HistoryController>);
        #[qinvokable]
        #[cxx_name = "cancelDelete"]
        fn cancel_delete(self: Pin<&mut HistoryController>);
        #[qinvokable]
        #[cxx_name = "previewClear"]
        fn preview_clear(self: Pin<&mut HistoryController>);
        #[qinvokable]
        #[cxx_name = "confirmClear"]
        fn confirm_clear(self: Pin<&mut HistoryController>);
        #[qinvokable]
        #[cxx_name = "cancelClear"]
        fn cancel_clear(self: Pin<&mut HistoryController>);
        #[qinvokable]
        #[cxx_name = "setRetention"]
        fn raise_retention(self: Pin<&mut HistoryController>, days: i32);
        #[qinvokable]
        #[cxx_name = "previewRangeDelete"]
        fn preview_range_delete(self: Pin<&mut HistoryController>, from_ms: i64, to_ms: i64);
        #[qinvokable]
        #[cxx_name = "previewRetentionReduction"]
        fn preview_retention_reduction(self: Pin<&mut HistoryController>, days: i32);
        #[qinvokable]
        #[cxx_name = "confirmScoped"]
        fn confirm_scoped(self: Pin<&mut HistoryController>);
        #[qinvokable]
        #[cxx_name = "cancelScoped"]
        fn cancel_scoped(self: Pin<&mut HistoryController>);
        #[qinvokable]
        fn evidence(self: Pin<&mut HistoryController>, row: i32);
        #[qinvokable]
        fn suspend(self: Pin<&mut HistoryController>);
        #[qinvokable]
        #[cxx_name = "savedInvestigations"]
        fn saved_investigations(self: &HistoryController) -> QString;
        #[qinvokable]
        #[cxx_name = "saveInvestigation"]
        fn save_investigation(
            self: &HistoryController,
            name: &QString,
            query: &QString,
            range: &QString,
            from_ms: i64,
            to_ms: i64,
        ) -> QString;
        #[qinvokable]
        #[cxx_name = "removeInvestigation"]
        fn remove_investigation(self: &HistoryController, name: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "reopenInvestigation"]
        fn reopen_investigation(self: Pin<&mut HistoryController>, name: &QString) -> QString;

        /// Server-side search, only on a bridge with `historyFilterV1`
        /// (`filterAvailable`); a no-op otherwise. `range` is "hour", "day",
        /// "week", "all" or "custom" (then `from_ms`/`to_ms`, to exclusive).
        /// Edits are sent 300 ms after the last one.
        #[qinvokable]
        #[cxx_name = "setSearch"]
        fn set_search(
            self: Pin<&mut HistoryController>,
            text: &QString,
            range: &QString,
            from_ms: i64,
            to_ms: i64,
        );
    }

    impl cxx_qt::Threading for HistoryController {}
}

#[derive(Default)]
pub struct HistoryControllerRust {
    available: bool,
    busy: bool,
    can_newer: bool,
    can_older: bool,
    status_json: QString,
    page_json: QString,
    delete_json: QString,
    control_available: bool,
    clear_json: QString,
    scoped_available: bool,
    scoped_json: QString,
    scoped_preview: Option<ScopedPreview>,
    retention_continuation: i32,
    evidence_json: QString,
    event_keys: Vec<Value>,
    notice: QString,
    filter_available: bool,
    search_json: QString,
    active: bool,
    feed_started: bool,
    session: Option<u64>,
    pending: Option<(String, Instant)>,
    pending_op: Op,
    previews: Previews,
    /// Shown once the status reply that follows a change has arrived: asking
    /// for the status clears the notice.
    held_notice: Option<String>,
    cursor: Option<Value>,
    older_cursor: Option<Value>,
    newer_cursors: Vec<Option<Value>>,
    generation: Option<String>,
    refresh_needed: bool,
    /// Server-side search state (H03-3b); see `history_search`.
    search: Search,
    /// The id of the `historyQuery` in flight, if the pending request is one.
    query_id: Option<String>,
    /// The cursor of the last `historyQuery` sent, for the busy retry.
    last_cursor: Option<Value>,
}

pub(crate) fn route_history_reply(message: ReceivedServerMessage) -> Option<ReceivedServerMessage> {
    if interests(&message.message) {
        let _ = HISTORY_REPLIES.send(message);
        None
    } else {
        Some(message)
    }
}

fn interests(message: &ServerMessage) -> bool {
    matches!(
        message,
        ServerMessage::HistoryInvalidated { .. }
            | ServerMessage::HistoryResult { .. }
            | ServerMessage::HistoryControlResult { .. }
    )
}

impl qobject::HistoryController {
    fn start(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().active = true;
        if !self.feed_started {
            if let Some(handles) = crate::bridge_runtime::handles() {
                let qt = self.qt_thread();
                let incoming = handles.clone();
                let lagged = handles.clone();
                let reset_qt = qt.clone();
                let rx = HISTORY_REPLIES.subscribe();
                let (gone, runtime) = (crate::result_feed::gone(&qt), handles.runtime());
                runtime.spawn(crate::bridge_dispatch::run_feed_until(
                    gone,
                    rx,
                    move || {
                        if let Some(session) = lagged.history_session() {
                            let guard = lagged.clone();
                            let _ = reset_qt.queue(move |mut object| {
                                if guard.is_current_session(session)
                                    && object.active
                                    && object.session == Some(session)
                                {
                                    // The dropped reply may have been a Clear's or a
                                    // retention change's: say so rather than refresh over it.
                                    let mut this = object.as_mut().rust_mut();
                                    let op = std::mem::take(&mut this.pending_op);
                                    let held = this.held_notice.take();
                                    this.pending = None;
                                    this.held_notice = lost_reply_notice(&op, held);
                                    object.as_mut().set_busy(false);
                                    object.invalidate_view();
                                }
                            });
                        }
                        Ok(())
                    },
                    "HistoryController",
                    interests,
                    move |session, _, text| {
                        let guard = incoming.clone();
                        let _ = qt.queue(move |object| {
                            if guard.is_current_session(session) {
                                object.deliver(session, &text);
                            }
                        });
                    },
                ));
                self.as_mut().rust_mut().feed_started = true;
            }
        }
        self.poll();
    }

    /// The page, its cursors and what the search said about it.
    fn clear_pages(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().search.clear_result();
        self.as_mut().clear_view();
        self.publish_search();
    }

    fn clear_view(mut self: Pin<&mut Self>) {
        let mut this = self.as_mut().rust_mut();
        this.cursor = None;
        this.older_cursor = None;
        this.newer_cursors.clear();
        this.event_keys.clear();
        self.as_mut().set_page_json(QString::default());
        self.as_mut().set_evidence_json(QString::default());
        self.as_mut().set_can_newer(false);
        self.set_can_older(false);
    }

    fn invalidate_view(mut self: Pin<&mut Self>) {
        let mut this = self.as_mut().rust_mut();
        this.generation = None;
        this.refresh_needed = true;
        self.as_mut().set_status_json(QString::default());
        self.as_mut().clear_pages();
        self.discard_previews();
    }

    fn suspend(mut self: Pin<&mut Self>) {
        let mut this = self.as_mut().rust_mut();
        this.active = false;
        this.session = None;
        this.pending = None;
        if matches!(this.pending_op, Op::Scoped(_)) {
            this.held_notice = Some(history_scoped::UNCONFIRMED.to_owned());
        }
        this.pending_op = Op::Other;
        this.generation = None;
        this.refresh_needed = false;
        this.search.reset();
        this.query_id = None;
        self.as_mut().set_filter_available(false);
        self.as_mut().set_available(false);
        self.as_mut().set_busy(false);
        self.as_mut().set_status_json(QString::default());
        self.as_mut().set_notice(QString::default());
        self.as_mut().clear_pages();
        self.as_mut().set_control_available(false);
        self.as_mut().set_scoped_available(false);
        self.discard_previews();
    }

    fn poll(mut self: Pin<&mut Self>) {
        if !self.active {
            return;
        }
        let handles = crate::bridge_runtime::handles();
        let session = handles.as_ref().and_then(|h| h.history_session());
        if self.session != session {
            let mut this = self.as_mut().rust_mut();
            this.session = session;
            this.pending = None;
            let was_scoped = matches!(this.pending_op, Op::Scoped(_));
            this.pending_op = Op::Other;
            if was_scoped {
                this.held_notice = Some(history_scoped::UNCONFIRMED.to_owned());
            }
            let notice = this.held_notice.clone();
            this.generation = None;
            this.refresh_needed = false;
            self.as_mut().set_busy(false);
            self.as_mut().set_available(session.is_some());
            // Capabilities belong to the session: Clear and retention need
            // the bridge to have advertised `historyControlV1` on this one.
            let control = session.is_some()
                && handles.as_ref().and_then(|h| h.history_control_session()) == session;
            self.as_mut().set_control_available(control);
            let scoped = session.is_some()
                && handles
                    .as_ref()
                    .and_then(|h| h.history_scoped_delete_session())
                    == session;
            self.as_mut().set_scoped_available(scoped);
            // `filter` and `range` go only to a bridge that advertised them.
            let filter = session.is_some()
                && handles.as_ref().and_then(|h| h.history_filter_session()) == session;
            self.as_mut().rust_mut().search.set_capable(filter);
            self.as_mut().set_filter_available(filter);
            self.as_mut().set_status_json(QString::default());
            self.as_mut().set_notice(QString::default());
            self.as_mut().clear_pages();
            self.as_mut().discard_previews();
            if session.is_some() {
                self.as_mut().refresh();
            }
            if let Some(notice) = notice {
                self.as_mut().set_notice(QString::from(notice));
            }
        } else if self
            .pending
            .as_ref()
            .is_some_and(|(_, time)| time.elapsed() > Duration::from_secs(15))
        {
            let mut this = self.as_mut().rust_mut();
            let op = std::mem::take(&mut this.pending_op);
            let held = this.held_notice.take();
            this.pending = None;
            self.as_mut().set_busy(false);
            let notice = unconfirmed_notice(&op, held.as_deref());
            if matches!(op, Op::Scoped(_)) {
                self.as_mut().refresh_scoped_status(notice);
            } else {
                self.as_mut().set_notice(QString::from(notice));
            }
        }
        if self
            .scoped_preview
            .as_ref()
            .is_some_and(|preview| !preview.live())
        {
            self.as_mut().cancel_scoped();
            self.as_mut()
                .set_notice(QString::from("The removal preview expired. Preview again."));
        }
        if self.refresh_needed && !self.busy && session.is_some() {
            self.refresh();
        }
    }

    fn send(self: Pin<&mut Self>, wire: Value) -> bool {
        self.send_op(wire, Op::Other)
    }

    fn send_op(self: Pin<&mut Self>, wire: Value, op: Op) -> bool {
        self.send_request(wire, op, false)
    }

    /// `supersede`: send even though a request is pending, which the new one
    /// replaces (its reply, under another id, is then dropped).
    fn send_request(mut self: Pin<&mut Self>, mut wire: Value, op: Op, supersede: bool) -> bool {
        if !self.active || (self.busy && !supersede) {
            return false;
        }
        let Some((handles, session)) = crate::bridge_runtime::handles()
            .and_then(|handles| handles.history_session().map(|session| (handles, session)))
        else {
            return false;
        };
        if self.session != Some(session) {
            return false;
        }
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let id = crate::request_session::next("history-ui", &NEXT_ID);
        wire["requestId"] = json!(id);
        let sent = serde_json::from_value::<ClientMessage>(wire)
            .is_ok_and(|msg| handles.try_send_for_session(session, msg).is_ok());
        if sent {
            let mut this = self.as_mut().rust_mut();
            this.pending = Some((id, Instant::now()));
            this.pending_op = op;
            self.as_mut().set_notice(QString::default());
            self.set_busy(true);
        } else {
            self.set_notice(QString::from(
                "The bridge could not accept the history request.",
            ));
        }
        sent
    }

    fn refresh(mut self: Pin<&mut Self>) {
        self.as_mut().cancel_scoped();
        self.request_status();
    }

    fn request_status(mut self: Pin<&mut Self>) -> bool {
        let sent = self.as_mut().send(json!({"action": "historyStatus"}));
        if sent {
            self.as_mut().rust_mut().refresh_needed = false;
            self.as_mut().clear_pages();
            self.discard_previews();
        }
        sent
    }

    fn query(self: Pin<&mut Self>, cursor: Option<Value>) -> bool {
        self.query_from(cursor, false)
    }

    /// A user action: a new scope, Older or Newer. Resets the search's
    /// auto-continue budget; `supersede` replaces a query in flight.
    fn query_from(mut self: Pin<&mut Self>, cursor: Option<Value>, supersede: bool) -> bool {
        if !self.search.allowed(Instant::now()) {
            self.set_notice(QString::from(TOO_SLOW_TEXT));
            return false;
        }
        self.as_mut().rust_mut().search.begin_action();
        let sent = self.as_mut().send_query(cursor.clone(), supersede);
        if sent {
            self.as_mut().rust_mut().cursor = cursor;
        }
        sent
    }

    /// One `historyQuery`, scoped by the search when the bridge allows it.
    fn send_query(mut self: Pin<&mut Self>, cursor: Option<Value>, supersede: bool) -> bool {
        let mut request = json!({"action": "historyQuery", "limit": PAGE_SIZE});
        if let Some(cursor) = &cursor {
            request["cursor"] = cursor.clone();
        }
        if self.as_mut().rust_mut().search.apply(&mut request) == Applied::Blocked {
            self.publish_search();
            return false;
        }
        if self.as_mut().send_request(request, Op::Other, supersede) {
            let mut this = self.as_mut().rust_mut();
            this.query_id = this.pending.as_ref().map(|(id, _)| id.clone());
            this.last_cursor = cursor;
            this.event_keys.clear();
            self.as_mut().set_evidence_json(QString::default());
            self.set_page_json(QString::default());
            return true;
        }
        false
    }

    fn newer(mut self: Pin<&mut Self>) {
        if let Some(cursor) = self.newer_cursors.last().cloned() {
            if self.as_mut().query(cursor) {
                self.as_mut().rust_mut().newer_cursors.pop();
            }
        }
    }

    fn older(mut self: Pin<&mut Self>) -> bool {
        let Some(cursor) = self.older_cursor.clone() else {
            return false;
        };
        let current = self.cursor.clone();
        if self.as_mut().query(Some(cursor)) {
            let mut this = self.as_mut().rust_mut();
            if this.newer_cursors.len() == NEWER_LIMIT {
                this.newer_cursors.remove(0);
            }
            this.newer_cursors.push(current);
            true
        } else {
            false
        }
    }

    fn enable(mut self: Pin<&mut Self>) {
        self.as_mut()
            .send(json!({"action": "historyEnable", "consentTextId": HISTORY_CONSENT_TEXT_ID}));
    }

    fn disable(mut self: Pin<&mut Self>) {
        self.as_mut().send(json!({"action": "historyDisable"}));
    }

    fn preview_delete(mut self: Pin<&mut Self>) {
        self.as_mut().discard_previews();
        self.as_mut().send_op(
            json!({"action": "historyPreview"}),
            Op::Preview(Purpose::Delete),
        );
    }

    fn confirm_delete(mut self: Pin<&mut Self>) {
        let token = self.as_mut().rust_mut().previews.take(Purpose::Delete);
        self.as_mut().set_delete_json(QString::default());
        if let Some(token) = token {
            self.as_mut()
                .send(json!({"action": "historyDelete", "token": token}));
        }
    }

    fn cancel_delete(mut self: Pin<&mut Self>) {
        self.as_mut()
            .rust_mut()
            .previews
            .discard_for(Purpose::Delete);
        self.set_delete_json(QString::default());
    }

    fn discard_previews(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().previews.discard();
        self.as_mut().set_delete_json(QString::default());
        self.as_mut().set_clear_json(QString::default());
        self.cancel_scoped();
    }

    fn preview_clear(mut self: Pin<&mut Self>) {
        self.as_mut().discard_previews();
        if !self.control_available {
            self.set_notice(QString::from(
                "This bridge does not offer history controls. Nothing was cleared.",
            ));
            return;
        }
        self.send_op(
            json!({"action": "historyPreview"}),
            Op::Preview(Purpose::Clear),
        );
    }

    /// Sends `historyClear` only for the token of a live Clear preview, once.
    fn confirm_clear(mut self: Pin<&mut Self>) {
        let token = self.as_mut().rust_mut().previews.take(Purpose::Clear);
        self.as_mut().set_clear_json(QString::default());
        let sent = token.is_some_and(|token| {
            self.as_mut()
                .send_op(json!({"action": "historyClear", "token": token}), Op::Clear)
        });
        if !sent {
            self.set_notice(QString::from(
                "Nothing was cleared: there was no live preview to confirm, or the request could not be sent. Preview again.",
            ));
        }
    }

    fn cancel_clear(mut self: Pin<&mut Self>) {
        self.as_mut()
            .rust_mut()
            .previews
            .discard_for(Purpose::Clear);
        self.set_clear_json(QString::default());
    }

    fn raise_retention(self: Pin<&mut Self>, days: i32) {
        let status = self.status();
        if !self.control_available {
            self.set_notice(QString::from(
                "This bridge does not offer history controls. Retention was not changed.",
            ));
            return;
        }
        match retention_request(&status, days) {
            Ok(wire) => {
                let days = days as u16;
                self.send_op(wire, Op::Retention(days));
            }
            Err(why) => self.set_notice(QString::from(why)),
        }
    }

    fn scoped_session_ready(&self) -> bool {
        self.scoped_available
            && self.active
            && self.generation.is_some()
            && self.session.is_some()
            && crate::bridge_runtime::handles().and_then(|h| h.history_scoped_delete_session())
                == self.session
            && self.status()["enabled"] == true
    }

    fn status(&self) -> Value {
        serde_json::from_str(&self.status_json.to_string()).unwrap_or(Value::Null)
    }

    fn preview_range_delete(mut self: Pin<&mut Self>, from_ms: i64, to_ms: i64) {
        let Some(scope) = Scope::range(from_ms, to_ms) else {
            self.as_mut().cancel_scoped();
            self.set_notice(QString::from(
                "Enter an increasing UTC range with an end at or before now.",
            ));
            return;
        };
        self.request_scoped_preview(scope);
    }

    fn preview_retention_reduction(mut self: Pin<&mut Self>, days: i32) {
        let Some(scope) = Scope::retention(days, &self.status(), self.retention_continuation)
        else {
            self.as_mut().cancel_scoped();
            self.set_notice(QString::from(
                "Choose a shorter retention than the current setting.",
            ));
            return;
        };
        self.request_scoped_preview(scope);
    }

    fn request_scoped_preview(mut self: Pin<&mut Self>, scope: Scope) {
        if !self.scoped_session_ready() || self.busy {
            self.as_mut().cancel_scoped();
            self.set_notice(QString::from(
                "Scoped history controls are not ready. Refresh before previewing removal.",
            ));
            return;
        }
        self.as_mut().discard_previews();
        self.send_op(scope.preview_request(), Op::Preview(Purpose::Scoped(scope)));
    }

    fn confirm_scoped(mut self: Pin<&mut Self>) {
        let preview = self.as_mut().rust_mut().scoped_preview.take();
        self.as_mut().set_scoped_json(QString::default());
        let ready = self.scoped_session_ready() && !self.busy;
        let sent = ready
            && preview.filter(ScopedPreview::live).is_some_and(|preview| {
                let sent = self.as_mut().send_op(
                    preview.scope.confirm_request(preview.token),
                    Op::Scoped(preview.scope),
                );
                if sent {
                    if let Scope::Retention { days } = preview.scope {
                        self.as_mut().set_retention_continuation(i32::from(days));
                    }
                }
                sent
            });
        if !sent {
            self.set_notice(QString::from(
                "No removal was confirmed. Preview again to review the current history.",
            ));
        }
    }

    fn cancel_scoped(mut self: Pin<&mut Self>) {
        let mut this = self.as_mut().rust_mut();
        this.scoped_preview = None;
        if matches!(this.pending_op, Op::Preview(Purpose::Scoped(_))) {
            this.pending = None;
            this.pending_op = Op::Other;
            self.as_mut().set_busy(false);
        }
        self.set_scoped_json(QString::default());
    }

    fn refresh_scoped_status(mut self: Pin<&mut Self>, notice: String) {
        self.as_mut().invalidate_view();
        self.as_mut().rust_mut().held_notice = Some(notice.clone());
        self.as_mut().request_status();
        self.set_notice(QString::from(notice));
    }

    fn evidence(mut self: Pin<&mut Self>, row: i32) {
        self.as_mut().set_evidence_json(QString::default());
        if let Some(event) = usize::try_from(row)
            .ok()
            .and_then(|i| self.event_keys.get(i))
            .cloned()
        {
            self.as_mut()
                .send(json!({"action": "historyEvidence", "event": event}));
        }
    }

    fn deliver(mut self: Pin<&mut Self>, session: u64, text: &str) {
        let Ok(reply) = serde_json::from_str::<Value>(text) else {
            return;
        };
        if !self.active || Some(session) != self.session {
            return;
        }
        if reply["action"] == "historyInvalidated" {
            if reply["generation"].as_str() != self.generation.as_deref() {
                self.invalidate_view();
            }
            return;
        }
        if !self
            .pending
            .as_ref()
            .is_some_and(|(id, _)| reply["requestId"].as_str() == Some(id))
        {
            return;
        }
        let was_query =
            self.query_id.as_deref() == self.pending.as_ref().map(|(id, _)| id.as_str());
        let op = std::mem::take(&mut self.as_mut().rust_mut().pending_op);
        let sent_at = self
            .as_mut()
            .rust_mut()
            .pending
            .take()
            .map(|(_, time)| time);
        self.as_mut().set_busy(false);
        if let Op::Scoped(scope) = op {
            let result = history_scoped::outcome(&reply);
            if let Scope::Retention { days } = scope {
                self.as_mut()
                    .set_retention_continuation(if result.may_continue {
                        i32::from(days)
                    } else {
                        0
                    });
            }
            self.refresh_scoped_status(result.text);
            return;
        }
        if let Op::Preview(Purpose::Scoped(scope)) = op {
            if self.scoped_session_ready() && reply["outcome"] == "previewed" {
                if let Some((preview, shown)) =
                    sent_at.and_then(|at| ScopedPreview::from_reply(scope, at, &reply))
                {
                    self.as_mut().rust_mut().scoped_preview = Some(preview);
                    self.set_scoped_json(QString::from(shown.to_string()));
                    return;
                }
            }
            if let Scope::Retention { days } = scope {
                if self.retention_continuation == i32::from(days)
                    && reply["outcome"] == "unavailable"
                {
                    self.as_mut().set_retention_continuation(0);
                }
            }
            self.set_notice(QString::from(history_scoped::preview_notice(&reply)));
            return;
        }
        if op == Op::Clear {
            let result = clear_result(&reply);
            if result.refresh && self.as_mut().request_status() {
                self.as_mut().rust_mut().held_notice = Some(result.notice);
            } else {
                self.set_notice(QString::from(result.notice));
            }
            return;
        }
        if let (Op::Retention(days), Some("updated")) = (op, reply["outcome"].as_str()) {
            self.as_mut().rust_mut().held_notice =
                Some(format!("History retention raised to {days} days."));
        }
        match reply["outcome"].as_str() {
            Some("status" | "updated") if reply["status"].is_object() => {
                let status = &reply["status"];
                self.as_mut().clear_pages();
                self.as_mut().rust_mut().generation =
                    status["generation"].as_str().map(str::to_owned);
                self.as_mut().rust_mut().refresh_needed = false;
                self.as_mut()
                    .set_status_json(QString::from(status.to_string()));
                if status["enabled"] == true {
                    self.as_mut().query(None);
                }
                let held = self.as_mut().rust_mut().held_notice.take();
                if let Some(held) = held {
                    self.set_notice(QString::from(held));
                }
            }
            Some("page")
                if reply["page"]["generation"].as_str() == self.generation.as_deref()
                    && self.generation.is_some() =>
            {
                let page = &reply["page"];
                // A zero-match page of a scoped search is not shown: the bridge's
                // own cursor (digest included) asks for the next one. If that
                // cannot be sent, this page is shown as it is.
                if was_query {
                    let next = self.as_mut().rust_mut().search.on_page(page);
                    if let Next::Continue(cursor) = next {
                        if self.as_mut().send_query(Some(cursor), false) {
                            return;
                        }
                    }
                }
                // Evidence names an event by its own row, never by `next_cursor`.
                self.as_mut().rust_mut().event_keys = event_keys(page);
                self.as_mut().rust_mut().older_cursor = page["next_cursor"]
                    .as_object()
                    .map(|_| page["next_cursor"].clone());
                let can_older = self.older_cursor.is_some();
                let can_newer = !self.newer_cursors.is_empty();
                self.as_mut().set_can_older(can_older);
                self.as_mut().set_can_newer(can_newer);
                self.as_mut().set_page_json(QString::from(page.to_string()));
                self.publish_search();
            }
            Some("evidence")
                if self.generation.is_some()
                    && reply["generation"].as_str() == self.generation.as_deref() =>
            {
                self.set_evidence_json(QString::from(reply["evidence"].to_string()))
            }
            Some("previewed")
                if self.generation.is_some()
                    && reply["token"].is_string()
                    && matches!(op, Op::Preview(_)) =>
            {
                let token = reply["token"].clone();
                match op {
                    Op::Preview(Purpose::Delete) => {
                        self.as_mut()
                            .rust_mut()
                            .previews
                            .hold(Purpose::Delete, token);
                        self.set_delete_json(QString::from(reply.to_string()));
                    }
                    _ => {
                        self.as_mut()
                            .rust_mut()
                            .previews
                            .hold(Purpose::Clear, token);
                        // The token stays in Rust; the page gets what it shows.
                        let shown = json!({
                            "count": reply["count"], "fromMs": reply["fromMs"],
                            "toMs": reply["toMs"], "approxBytes": reply["approxBytes"],
                            "leftover": reply["leftover"],
                        });
                        self.set_clear_json(QString::from(shown.to_string()));
                    }
                }
            }
            Some("deleted") => {
                self.refresh();
            }
            outcome => {
                // A scoped search's own refusals: a busy bridge is asked once
                // more, the rest have their own words.
                let scoped = match outcome {
                    Some(outcome) if was_query => self
                        .as_mut()
                        .rust_mut()
                        .search
                        .on_failure(outcome, Instant::now()),
                    _ => Failure::AsToday,
                };
                if let Failure::Retry(delay) = scoped {
                    self.after_retry(delay);
                    return;
                }
                self.as_mut().clear_view();
                self.as_mut().publish_search();
                let held = self.as_mut().rust_mut().held_notice.take();
                let notice = match outcome {
                    Some("retentionNeedsEviction") => "Shortening retention needs the bridge to evict old history safely, which it cannot do yet. Retention was not changed.",
                    Some("busy") => "The history service is busy. Refresh to try again.",
                    Some("staleGeneration" | "page" | "staleToken" | "changed") => "History changed. Refresh before continuing.",
                    Some("outcomeUnknown" | "incomplete" | "dataLeft" | "rollbackFailed") => "The bridge could not confirm complete removal. Refresh to inspect the current state.",
                    Some("off") => "History recording is off.",
                    _ => "The bridge could not complete the history request.",
                };
                let notice = match scoped {
                    Failure::Notice(text) => text,
                    _ => notice,
                };
                // A failed status check must not hide what the change did.
                self.set_notice(QString::from(match held {
                    Some(held) => format!("{held} {notice}"),
                    None => notice.to_owned(),
                }));
            }
        }
    }
}

mod investigations;
mod search;

#[cfg(test)]
#[path = "history_controller/tests.rs"]
mod tests;
