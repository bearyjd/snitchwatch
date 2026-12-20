//! The controller's side of the server-side search (H03-3b): the invokable,
//! the debounce and busy-retry timers, and the published status. The
//! decisions are `history_search::Search`'s (unit tested without Qt); this is
//! the glue that carries them out.
use std::pin::Pin;
use std::time::Duration;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QDateTime, QString};
use serde_json::Value;

use super::qobject::HistoryController;
use crate::history_search::{choice_from, BUSY_TEXT, DEBOUNCE};

impl HistoryController {
    pub(super) fn publish_search(mut self: Pin<&mut Self>) {
        let json = self.search.to_json(&local_time);
        let text = if json.is_null() {
            QString::default()
        } else {
            QString::from(json.to_string())
        };
        self.as_mut().set_search_json(text);
    }

    /// Run `run` after `delay`. `epoch` says whether it is still wanted when
    /// it fires: `Search` hands out one per edit and one per retry.
    fn after(self: Pin<&mut Self>, delay: Duration, epoch: u64, run: fn(Pin<&mut Self>, u64)) {
        if let Some(handles) = crate::bridge_runtime::handles() {
            let qt = self.qt_thread();
            handles.runtime().spawn(async move {
                tokio::time::sleep(delay).await;
                let _ = qt.queue(move |object| run(object, epoch));
            });
        }
    }

    /// Ask the same request again shortly (a `busy` bridge).
    pub(super) fn after_retry(mut self: Pin<&mut Self>, delay: Duration) {
        let epoch = self.as_mut().rust_mut().search.arm_retry();
        self.after(delay, epoch, Self::retry_query);
    }

    pub(crate) fn set_search(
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
            let epoch = self.as_mut().rust_mut().search.arm_debounce();
            self.after(DEBOUNCE, epoch, Self::search_settled);
        }
    }

    /// The debounce ran out: the last edit is the scope, and the page starts
    /// again from the newest event, with no cursor.
    fn search_settled(mut self: Pin<&mut Self>, epoch: u64) {
        if !self.active || !self.search.debounce_due(epoch) {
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
        if !self.active || !self.search.debounce_due(epoch) {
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
            let epoch = self.as_mut().rust_mut().search.arm_debounce();
            self.after(DEBOUNCE, epoch, Self::restart_search);
            return;
        }
        self.as_mut().clear_pages();
        // The new query supersedes the one in flight: no cancel message.
        self.query_from(None, true);
    }

    fn retry_query(mut self: Pin<&mut Self>, epoch: u64) {
        if !self.active || !self.search.retry_due(epoch) {
            return;
        }
        let cursor = self.last_cursor.clone();
        if !self.as_mut().send_query(cursor, false) {
            self.set_notice(QString::from(BUSY_TEXT));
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
