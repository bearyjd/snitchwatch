//! Session-bound state for the Profiles page's private audit panel.

use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use snitchwatch_bridge::profiles::audit::{Record, MAX_AGE_DAYS, MAX_RECORDS};
use snitchwatch_bridge::ws_messages::{
    ClientMessage, ProfileAuditNetworkSettings as NetworkSettings, ProfileAuditOutcome as Outcome,
    PROFILE_AUDIT_NETWORKS_CONSENT_TEXT_ID,
};

const PAGE_SIZE: usize = 50;
const WAIT: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Refresh,
    Older,
    Clear,
    Enable,
    Disable,
}

struct Pending {
    id: String,
    action: Action,
    started: Instant,
    discard: bool,
}

#[derive(Default)]
pub(crate) struct View {
    pub(crate) session: Option<u64>,
    pub(crate) open: bool,
    pub(crate) refresh: bool,
    demo: bool,
    pending: Option<Pending>,
    rows: Vec<Record>,
    next: Option<u64>,
    settings: Option<NetworkSettings>,
    persistent: Option<bool>,
    persistence_reason: Option<String>,
    dropped: bool,
    erase_retry: bool,
    notice: String,
    read_notice: String,
}

impl View {
    pub(crate) fn sync_session(&mut self, session: Option<u64>) -> bool {
        if self.demo || self.session == session {
            return false;
        }
        *self = Self {
            session,
            open: self.open,
            refresh: self.open,
            ..Self::default()
        };
        true
    }

    pub(crate) fn open(&mut self, open: bool) {
        if self.open == open {
            return;
        }
        self.open = open;
        self.refresh = open;
        if open && !self.demo {
            if let Some(pending) = self.pending.as_mut() {
                pending.discard = matches!(pending.action, Action::Refresh | Action::Older);
            }
            self.rows.clear();
            self.next = None;
            self.settings = None;
            self.persistent = None;
            self.persistence_reason = None;
        }
    }

    pub(crate) fn start(&mut self, action: Action, now: Instant) -> Option<ClientMessage> {
        self.session?;
        if !self.open || self.pending.is_some() {
            return None;
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = crate::request_session::next("audit", &NEXT);
        let request_id = id.clone();
        let message = match action {
            Action::Refresh | Action::Older => {
                let before_seq = if action == Action::Older {
                    Some(self.next?)
                } else {
                    None
                };
                ClientMessage::ProfileAudit {
                    request_id,
                    before_seq,
                    limit: PAGE_SIZE,
                    reply: None,
                }
            }
            Action::Clear => ClientMessage::ProfileAuditClear {
                request_id,
                sender_uid: None,
                reply: None,
            },
            Action::Enable | Action::Disable => {
                let enabled = action == Action::Enable;
                let current = self.settings.as_ref()?.enabled;
                if enabled == current && !(self.erase_retry && !enabled) {
                    return None;
                }
                ClientMessage::ProfileAuditNetworks {
                    request_id,
                    enabled,
                    consent_text_id: enabled.then(|| PROFILE_AUDIT_NETWORKS_CONSENT_TEXT_ID.into()),
                    sender_uid: None,
                    reply: None,
                }
            }
        };
        if action == Action::Refresh {
            self.refresh = false;
        }
        self.notice_for(action).clear();
        self.pending = Some(Pending {
            id,
            action,
            started: now,
            discard: false,
        });
        Some(message)
    }

    pub(crate) fn send_failed(&mut self) {
        if let Some(pending) = self.pending.take() {
            *self.notice_for(pending.action) =
                "The bridge could not accept the profile history request.".into();
        }
    }

    pub(crate) fn expire(&mut self, now: Instant) -> bool {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| now.duration_since(p.started) >= WAIT)
        {
            let pending = self.pending.take().unwrap();
            if !pending.discard {
                self.unavailable(pending.action);
            }
            return true;
        }
        false
    }

    pub(crate) fn reply(&mut self, id: &str, outcome: Outcome) -> bool {
        let Some(pending) = self.pending.take_if(|p| p.id == id) else {
            return false;
        };
        if pending.discard {
            return true;
        }
        match outcome {
            Outcome::Page {
                records,
                next_before_seq,
                persistent,
                reason,
                dropped_since_load,
                network_settings,
                ..
            } if matches!(pending.action, Action::Refresh | Action::Older) => {
                if pending.action == Action::Refresh {
                    self.rows.clear();
                } else if self.settings != network_settings {
                    // The consent changed while we were paging. Reread from
                    // the first page instead of combining two writer states.
                    self.rows.clear();
                    self.next = None;
                    self.settings = network_settings;
                    self.refresh = true;
                    return true;
                }
                self.rows.extend(records);
                self.rows.sort_unstable_by_key(|row| std::cmp::Reverse(row.seq));
                self.rows.dedup_by_key(|row| row.seq);
                self.rows.truncate(MAX_RECORDS);
                self.next = next_before_seq.filter(|_| self.rows.len() < MAX_RECORDS);
                self.settings = network_settings;
                self.persistent = Some(persistent);
                self.persistence_reason = reason;
                self.dropped = dropped_since_load > 0;
                if self
                    .settings
                    .as_ref()
                    .is_some_and(|settings| !settings.enabled)
                {
                    self.forget_networks();
                }
            }
            Outcome::Cleared { cleared, reason } if pending.action == Action::Clear => {
                self.rows.clear();
                self.next = None;
                self.dropped = false;
                self.notice = if cleared {
                    "Profile history cleared.".into()
                } else {
                    format!(
                        "History was cleared from memory. {}.",
                        reason
                            .as_deref()
                            .unwrap_or("The saved profile history couldn't be cleared")
                    )
                };
                self.refresh = true;
            }
            Outcome::Networks {
                enabled,
                consent,
                erased,
                reason,
            } if matches!(pending.action, Action::Enable | Action::Disable) => {
                self.settings = Some(NetworkSettings { enabled, consent });
                if !enabled {
                    self.forget_networks();
                }
                self.erase_retry = erased == Some(false);
                self.notice = match erased {
                    Some(true) => {
                        "Network recording is off and saved network names were erased.".into()
                    }
                    Some(false) => format!(
                        "Network recording is off. {}.",
                        reason
                            .as_deref()
                            .unwrap_or("The saved network names couldn't be erased")
                    ),
                    None if enabled => "Network names are now recorded.".into(),
                    None => "Network recording is off.".into(),
                };
                self.refresh = true;
            }
            Outcome::Busy => {
                *self.notice_for(pending.action) = "The bridge is busy. Try again.".into()
            }
            Outcome::InvalidRequest => {
                *self.notice_for(pending.action) =
                    "The bridge refused the profile history request.".into()
            }
            _ => self.unavailable(pending.action),
        }
        true
    }

    fn notice_for(&mut self, action: Action) -> &mut String {
        if matches!(action, Action::Refresh | Action::Older) {
            &mut self.read_notice
        } else {
            &mut self.notice
        }
    }

    fn unavailable(&mut self, action: Action) {
        *self.notice_for(action) = if matches!(action, Action::Refresh | Action::Older) {
            "Profile history could not be loaded.".into()
        } else {
            "The bridge did not confirm the change. Refresh to check its current state.".into()
        };
    }

    fn forget_networks(&mut self) {
        for row in &mut self.rows {
            row.network = None;
        }
    }

    pub(crate) fn snapshot(&self) -> Value {
        let notice = [&self.notice, &self.read_notice]
            .into_iter()
            .filter(|message| !message.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        json!({
            "available": self.session.is_some() || self.demo,
            "session": self.session.map(|id| id.to_string()),
            "demo": self.demo,
            "busy": self.pending.is_some(),
            "rows": self.rows,
            "older": self.next.is_some(),
            "settings": self.settings,
            "persistent": self.persistent,
            "reason": self.persistence_reason,
            "dropped": self.dropped,
            "eraseRetry": self.erase_retry,
            "notice": notice,
            "recordLimit": MAX_RECORDS,
            "ageDays": MAX_AGE_DAYS,
            "localUid": unsafe { libc::geteuid() },
        })
    }

    pub(crate) fn load_demo(&mut self) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let home = json!({"id": "home", "name": "At Home"});
        let office = json!({"id": "office", "name": "Office"});
        self.rows = serde_json::from_value(json!([
            {"seq": 3, "atMs": now.saturating_sub(240_000), "kind": "activated", "trigger": "network",
             "from": office, "to": home},
            {"seq": 2, "atMs": now.saturating_sub(240_000), "kind": "manualChoiceCleared",
             "trigger": "network", "from": office, "droppedBefore": 2},
            {"seq": 1, "atMs": now.saturating_sub(14_400_000), "kind": "startup",
             "trigger": "startup", "to": office}
        ])).expect("valid profile audit demo rows");
        self.demo = true;
        self.persistent = Some(true);
        self.settings = Some(NetworkSettings {
            enabled: false,
            consent: None,
        });
    }
}

#[cfg(test)]
#[path = "audit_view_tests.rs"]
mod tests;
