//! The history UI owns one page and a bounded trail of opaque cursors.
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use serde_json::{json, Value};
use snitchwatch_bridge::ws_messages::{ClientMessage, ServerMessage, HISTORY_CONSENT_TEXT_ID};
use tokio::sync::broadcast;

use crate::bridge_runtime::ReceivedServerMessage;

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
        #[qproperty(QString, notice)]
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
        fn evidence(self: Pin<&mut HistoryController>, row: i32);
        #[qinvokable]
        fn suspend(self: Pin<&mut HistoryController>);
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
    evidence_json: QString,
    event_keys: Vec<Value>,
    notice: QString,
    active: bool,
    feed_started: bool,
    session: Option<u64>,
    pending: Option<(String, Instant)>,
    cursor: Option<Value>,
    older_cursor: Option<Value>,
    newer_cursors: Vec<Option<Value>>,
    delete_token: Option<Value>,
    generation: Option<String>,
    refresh_needed: bool,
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
                                    object.as_mut().rust_mut().pending = None;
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

    fn clear_pages(mut self: Pin<&mut Self>) {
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
        self.cancel_delete();
    }

    fn suspend(mut self: Pin<&mut Self>) {
        let mut this = self.as_mut().rust_mut();
        this.active = false;
        this.session = None;
        this.pending = None;
        this.generation = None;
        this.refresh_needed = false;
        self.as_mut().set_available(false);
        self.as_mut().set_busy(false);
        self.as_mut().set_status_json(QString::default());
        self.as_mut().set_notice(QString::default());
        self.as_mut().clear_pages();
        self.cancel_delete();
    }

    fn poll(mut self: Pin<&mut Self>) {
        if !self.active {
            return;
        }
        let session = crate::bridge_runtime::handles().and_then(|h| h.history_session());
        if self.session != session {
            let mut this = self.as_mut().rust_mut();
            this.session = session;
            this.pending = None;
            this.generation = None;
            this.refresh_needed = false;
            self.as_mut().set_busy(false);
            self.as_mut().set_available(session.is_some());
            self.as_mut().set_status_json(QString::default());
            self.as_mut().set_notice(QString::default());
            self.as_mut().clear_pages();
            self.as_mut().cancel_delete();
            if session.is_some() {
                self.as_mut().refresh();
            }
        } else if self
            .pending
            .as_ref()
            .is_some_and(|(_, time)| time.elapsed() > Duration::from_secs(15))
        {
            self.as_mut().rust_mut().pending = None;
            self.as_mut().set_busy(false);
            self.as_mut().set_notice(QString::from(
                "The bridge did not confirm the request. Refresh to check its current state.",
            ));
        }
        if self.refresh_needed && !self.busy && session.is_some() {
            self.refresh();
        }
    }

    fn send(mut self: Pin<&mut Self>, mut wire: Value) -> bool {
        if !self.active || self.busy {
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
            self.as_mut().rust_mut().pending = Some((id, Instant::now()));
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
        if self.as_mut().send(json!({"action": "historyStatus"})) {
            self.as_mut().rust_mut().refresh_needed = false;
            self.as_mut().clear_pages();
            self.cancel_delete();
        }
    }

    fn query(mut self: Pin<&mut Self>, cursor: Option<Value>) -> bool {
        let mut request = json!({"action": "historyQuery", "limit": PAGE_SIZE});
        if let Some(cursor) = &cursor {
            request["cursor"] = cursor.clone();
        }
        if self.as_mut().send(request) {
            self.as_mut().rust_mut().cursor = cursor;
            self.as_mut().set_evidence_json(QString::default());
            self.as_mut().rust_mut().event_keys.clear();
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
        self.as_mut().cancel_delete();
        self.as_mut().send(json!({"action": "historyPreview"}));
    }

    fn confirm_delete(mut self: Pin<&mut Self>) {
        let token = self.as_mut().rust_mut().delete_token.take();
        self.as_mut().set_delete_json(QString::default());
        if let Some(token) = token {
            self.as_mut()
                .send(json!({"action": "historyDelete", "token": token}));
        }
    }

    fn cancel_delete(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().delete_token = None;
        self.set_delete_json(QString::default());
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
        self.as_mut().rust_mut().pending = None;
        self.as_mut().set_busy(false);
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
                    self.query(None);
                }
            }
            Some("page")
                if reply["page"]["generation"].as_str() == self.generation.as_deref()
                    && self.generation.is_some() =>
            {
                let page = &reply["page"];
                let keys = page["events"].as_array().into_iter().flatten().map(|event| json!({
                    "generation": page["generation"], "tsMs": event["ts_ms"], "id": event["id"]
                })).collect();
                self.as_mut().rust_mut().event_keys = keys;
                self.as_mut().rust_mut().older_cursor = page["next_cursor"]
                    .as_object()
                    .map(|_| page["next_cursor"].clone());
                let can_older = self.older_cursor.is_some();
                let can_newer = !self.newer_cursors.is_empty();
                self.as_mut().set_can_older(can_older);
                self.as_mut().set_can_newer(can_newer);
                self.set_page_json(QString::from(page.to_string()));
            }
            Some("evidence")
                if self.generation.is_some()
                    && reply["generation"].as_str() == self.generation.as_deref() =>
            {
                self.set_evidence_json(QString::from(reply["evidence"].to_string()))
            }
            Some("previewed") if self.generation.is_some() && reply["token"].is_string() => {
                self.as_mut().rust_mut().delete_token = Some(reply["token"].clone());
                self.set_delete_json(QString::from(reply.to_string()));
            }
            Some("deleted") => {
                self.refresh();
            }
            outcome => {
                self.as_mut().clear_pages();
                let notice = match outcome {
                    Some("busy") => "The history service is busy. Refresh to try again.",
                    Some("staleGeneration" | "page" | "staleToken" | "changed") => "History changed. Refresh before continuing.",
                    Some("outcomeUnknown" | "incomplete" | "dataLeft" | "rollbackFailed") => "The bridge could not confirm complete removal. Refresh to inspect the current state.",
                    Some("off") => "History recording is off.",
                    _ => "The bridge could not complete the history request.",
                };
                self.set_notice(QString::from(notice));
            }
        }
    }
}
