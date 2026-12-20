//! The history UI owns one page and a bounded trail of opaque cursors.
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QDateTime, QString};
use serde_json::{json, Value};
use snitchwatch_bridge::ws_messages::{ClientMessage, ServerMessage, HISTORY_CONSENT_TEXT_ID};
use tokio::sync::broadcast;

use crate::bridge_runtime::ReceivedServerMessage;
use crate::history_clear::{
    clear_result, lost_reply_notice, retention_request, unconfirmed_notice, Op, Previews, Purpose,
};
use crate::history_search::{
    choice_from, event_keys, Applied, Failure, Next, Search, BUSY_TEXT, DEBOUNCE, TOO_SLOW_TEXT,
};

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
        fn evidence(self: Pin<&mut HistoryController>, row: i32);
        #[qinvokable]
        fn suspend(self: Pin<&mut HistoryController>);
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
    /// Bumped by every user action and every timer it arms, so a timer that
    /// was overtaken does nothing.
    search_epoch: u64,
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
                handles.runtime().spawn(crate::bridge_dispatch::run_feed(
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
        this.pending_op = Op::Other;
        this.held_notice = None;
        this.generation = None;
        this.refresh_needed = false;
        this.search = Search::default();
        this.search_epoch += 1;
        this.query_id = None;
        self.as_mut().set_filter_available(false);
        self.as_mut().set_available(false);
        self.as_mut().set_busy(false);
        self.as_mut().set_status_json(QString::default());
        self.as_mut().set_notice(QString::default());
        self.as_mut().clear_pages();
        self.as_mut().set_control_available(false);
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
            this.pending_op = Op::Other;
            this.held_notice = None;
            this.generation = None;
            this.refresh_needed = false;
            self.as_mut().set_busy(false);
            self.as_mut().set_available(session.is_some());
            // Capabilities belong to the session: Clear and retention need
            // the bridge to have advertised `historyControlV1` on this one.
            let control = session.is_some()
                && handles.as_ref().and_then(|h| h.history_control_session()) == session;
            self.as_mut().set_control_available(control);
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
            self.as_mut()
                .set_notice(QString::from(unconfirmed_notice(&op, held.as_deref())));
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
        let id = format!("history-ui-{}", NEXT_ID.fetch_add(1, Ordering::Relaxed));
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

    fn refresh(self: Pin<&mut Self>) {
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
        self.as_mut().rust_mut().search_epoch += 1;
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

    fn publish_search(mut self: Pin<&mut Self>) {
        let json = self.search.to_json(&local_time);
        let text = if json.is_null() {
            QString::default()
        } else {
            QString::from(json.to_string())
        };
        self.as_mut().set_search_json(text);
    }

    /// Run `run` after `delay`, unless a later user action or timer overtakes
    /// it (they bump the epoch).
    fn after(mut self: Pin<&mut Self>, delay: Duration, run: fn(Pin<&mut Self>, u64)) {
        let epoch = {
            let mut this = self.as_mut().rust_mut();
            this.search_epoch += 1;
            this.search_epoch
        };
        if let Some(handles) = crate::bridge_runtime::handles() {
            let qt = self.qt_thread();
            handles.runtime().spawn(async move {
                tokio::time::sleep(delay).await;
                let _ = qt.queue(move |object| run(object, epoch));
            });
        }
    }

    fn set_search(
        mut self: Pin<&mut Self>,
        text: &QString,
        range: &QString,
        from_ms: i64,
        to_ms: i64,
    ) {
        if !self.filter_available {
            return;
        }
        let choice = choice_from(&range.to_string(), from_ms, to_ms);
        let edited = self
            .as_mut()
            .rust_mut()
            .search
            .edit(&text.to_string(), choice);
        self.as_mut().publish_search();
        if edited {
            self.after(DEBOUNCE, Self::search_settled);
        }
    }

    /// The debounce ran out: the last edit is the scope, and the page starts
    /// again from the newest event, with no cursor.
    fn search_settled(mut self: Pin<&mut Self>, epoch: u64) {
        if epoch != self.search_epoch || !self.active {
            return;
        }
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as i64);
        let changed = self.as_mut().rust_mut().search.commit(now_ms);
        self.as_mut().publish_search();
        if changed {
            self.restart_search(epoch);
        }
    }

    fn restart_search(mut self: Pin<&mut Self>, epoch: u64) {
        if epoch != self.search_epoch || !self.active {
            return;
        }
        let enabled = serde_json::from_str::<Value>(&self.status_json.to_string())
            .is_ok_and(|status| status["enabled"] == true);
        // Before the status arrives the status reply starts the query itself.
        if self.generation.is_none() || !enabled {
            return;
        }
        let query_pending = self.query_id.is_some()
            && self.query_id.as_deref() == self.pending.as_ref().map(|(id, _)| id.as_str());
        if self.busy && !query_pending {
            // A status, clear or preview is in flight: never replace that.
            self.after(DEBOUNCE, Self::restart_search);
            return;
        }
        self.as_mut().clear_pages();
        // The new query supersedes the one in flight: no cancel message.
        self.query_from(None, true);
    }

    fn retry_query(mut self: Pin<&mut Self>, epoch: u64) {
        if epoch != self.search_epoch || !self.active {
            return;
        }
        let cursor = self.last_cursor.clone();
        if !self.as_mut().send_query(cursor, false) {
            self.set_notice(QString::from(BUSY_TEXT));
        }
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
        self.set_clear_json(QString::default());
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
        let status =
            serde_json::from_str::<Value>(&self.status_json.to_string()).unwrap_or(Value::Null);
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
        self.as_mut().rust_mut().pending = None;
        self.as_mut().set_busy(false);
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
                    self.after(delay, Self::retry_query);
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

/// `ms` in Qt's local time, "yyyy-MM-dd HH:mm".
fn local_time(ms: i64) -> String {
    let mut local = QDateTime::current_date_time();
    local.set_msecs_since_epoch(ms);
    let date = local.date().format(&QString::from("yyyy-MM-dd"));
    let time = local.time().format(&QString::from("HH:mm"));
    format!("{date} {time}")
}

#[cfg(test)]
#[path = "history_controller/tests.rs"]
mod tests;
