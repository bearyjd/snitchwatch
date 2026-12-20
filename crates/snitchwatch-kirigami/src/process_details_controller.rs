//! Private process details for one inspector selection and service session.
use std::{
    pin::Pin,
    sync::{atomic::AtomicU64, LazyLock},
    time::{Duration, Instant},
};

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use snitchwatch_bridge::{
    process_details::{Settings, CONSENT_TEXT_ID},
    ws_messages::{ClientMessage, ProcessDetailsOutcome as Outcome, ServerMessage},
};
use tokio::sync::broadcast;

use crate::bridge_runtime::ReceivedServerMessage;

const TIMEOUT: Duration = Duration::from_secs(8);
static NEXT: AtomicU64 = AtomicU64::new(1);
static REPLIES: LazyLock<broadcast::Sender<ReceivedServerMessage>> =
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
        #[qproperty(bool, enabled)]
        #[qproperty(bool, settings_known, cxx_name = "settingsKnown")]
        #[qproperty(bool, settings_busy, cxx_name = "settingsBusy")]
        #[qproperty(bool, details_busy, cxx_name = "detailsBusy")]
        #[qproperty(bool, consent_open, cxx_name = "consentOpen")]
        #[qproperty(QString, settings_notice, cxx_name = "settingsNotice")]
        #[qproperty(QString, details_notice, cxx_name = "detailsNotice")]
        #[qproperty(QString, details_json, cxx_name = "detailsJson")]
        #[qproperty(QString, details_row, cxx_name = "detailsRow")]
        type ProcessDetailsController = super::ProcessDetailsControllerRust;

        #[qinvokable]
        fn start(self: Pin<&mut ProcessDetailsController>);
        #[qinvokable]
        fn poll(self: Pin<&mut ProcessDetailsController>);
        #[qinvokable]
        fn refresh(self: Pin<&mut ProcessDetailsController>);
        #[qinvokable]
        #[cxx_name = "selectRow"]
        fn select_row(self: Pin<&mut ProcessDetailsController>, row: &QString, source: &QString);
        #[qinvokable]
        #[cxx_name = "openConsent"]
        fn open_consent(self: Pin<&mut ProcessDetailsController>);
        #[qinvokable]
        #[cxx_name = "confirmConsent"]
        fn confirm_consent(self: Pin<&mut ProcessDetailsController>);
        #[qinvokable]
        #[cxx_name = "cancelConsent"]
        fn cancel_consent(self: Pin<&mut ProcessDetailsController>);
        #[qinvokable]
        fn disable(self: Pin<&mut ProcessDetailsController>);
    }

    impl cxx_qt::Threading for ProcessDetailsController {}
}

#[derive(Default)]
pub struct ProcessDetailsControllerRust {
    available: bool,
    enabled: bool,
    settings_known: bool,
    settings_busy: bool,
    details_busy: bool,
    consent_open: bool,
    settings_notice: QString,
    details_notice: QString,
    details_json: QString,
    details_row: QString,
    started: bool,
    session: Option<u64>,
    consent_session: Option<u64>,
    selection: Option<String>,
    settings_pending: Option<Pending>,
    details_pending: Option<Pending>,
    disable_not_saved: bool,
}

struct Pending {
    id: String,
    selection: Option<String>,
    sent: Instant,
    disabling: bool,
}

impl Pending {
    fn matches(&self, id: &str, selection: Option<&str>) -> bool {
        self.id == id && self.selection.as_deref() == selection
    }

    fn expired(&self) -> bool {
        self.sent.elapsed() >= TIMEOUT
    }
}

fn row_session(source: &str) -> Option<u64> {
    source.strip_suffix(':')?.parse().ok()
}

pub(crate) fn route_process_details_reply(
    message: ReceivedServerMessage,
) -> Option<ReceivedServerMessage> {
    if matches!(&message.message, ServerMessage::ProcessDetails { .. }) {
        let _ = REPLIES.send(message);
        None
    } else {
        Some(message)
    }
}

fn send(session: u64, message: ClientMessage) -> Option<Pending> {
    let handles = crate::bridge_runtime::handles()?;
    let id = message.request_id()?.to_owned();
    let disabling = matches!(&message, ClientMessage::ProcessDetailsDisable { .. });
    let selection = match &message {
        ClientMessage::ProcessDetails { row_id, .. } => Some(row_id.clone()),
        _ => None,
    };
    handles.try_send_for_session(session, message).ok()?;
    Some(Pending {
        id,
        selection,
        sent: Instant::now(),
        disabling,
    })
}

fn request_id() -> String {
    crate::request_session::next("pd", &NEXT)
}

fn settings_notice(settings: &Settings, disable_not_saved: bool) -> String {
    if disable_not_saved {
        "Process details are off and cleared in this session. The change was not saved, so capture may resume after restarting the bridge.".to_owned()
    } else if settings.persistent {
        String::new()
    } else if settings.enabled {
        "Process details are enabled for this session. The setting was not saved.".to_owned()
    } else {
        "Process details are off. No saved setting is available.".to_owned()
    }
}

impl qobject::ProcessDetailsController {
    fn start(mut self: Pin<&mut Self>) {
        if crate::demo::enabled() {
            self.as_mut().set_available(true);
            self.as_mut().set_enabled(true);
            self.set_settings_known(true);
            return;
        }
        if self.started {
            return;
        }
        let Some(handles) = crate::bridge_runtime::handles() else {
            return;
        };
        self.as_mut().rust_mut().started = true;
        let mut replies = REPLIES.subscribe();
        let mut link = crate::bridge_runtime::link_wake::subscribe();
        let qt = self.qt_thread();
        handles.runtime().spawn(async move {
            loop {
                let queued = tokio::select! {
                    reply = replies.recv() => match reply {
                        Ok(message) => qt.queue(move |object| object.deliver(message)),
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    changed = link.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        qt.queue(|object| object.poll())
                    }
                };
                if queued.is_err() {
                    break;
                }
            }
        });
        self.poll();
    }

    fn poll(mut self: Pin<&mut Self>) {
        if crate::demo::enabled() {
            return;
        }
        let session =
            crate::bridge_runtime::handles().and_then(|handles| handles.process_details_session());
        if session != self.session {
            {
                let mut this = self.as_mut().rust_mut();
                this.session = session;
                this.settings_pending = None;
                this.selection = None;
                this.disable_not_saved = false;
            }
            self.as_mut().cancel_consent();
            self.as_mut().clear_details();
            self.as_mut().set_available(session.is_some());
            self.as_mut().set_settings_known(false);
            self.as_mut().set_enabled(false);
            self.as_mut().set_settings_busy(false);
            self.as_mut().set_settings_notice(QString::default());
            self.as_mut().refresh();
        }

        if self.settings_pending.as_ref().is_some_and(Pending::expired) {
            self.as_mut().rust_mut().settings_pending = None;
            self.as_mut().set_settings_busy(false);
            self.as_mut().set_settings_known(false);
            self.as_mut().clear_details();
            self.as_mut().set_settings_notice(QString::from(
                "The bridge did not confirm the setting. Refresh to check it.",
            ));
        }
        if self.details_pending.as_ref().is_some_and(Pending::expired) {
            self.as_mut().clear_details();
            self.set_details_notice(QString::from(
                "The bridge did not answer the process details request.",
            ));
        }
    }

    fn refresh(mut self: Pin<&mut Self>) {
        if self.settings_pending.is_some() {
            return;
        }
        self.as_mut()
            .send_settings(ClientMessage::ProcessDetailsSettings {
                request_id: request_id(),
                reply: None,
            });
    }

    fn send_settings(mut self: Pin<&mut Self>, message: ClientMessage) {
        let Some(session) = self.session else {
            return;
        };
        let pending = send(session, message);
        let queued = pending.is_some();
        self.as_mut().rust_mut().settings_pending = pending;
        self.as_mut().set_settings_busy(queued);
        if !queued {
            self.set_settings_notice(QString::from("Could not send the request to the bridge."));
        }
    }

    fn select_row(mut self: Pin<&mut Self>, row: &QString, source: &QString) {
        let row = row.to_string();
        let demo = crate::demo::enabled();
        let same_source = demo
            || self
                .session
                .is_some_and(|id| row_session(&source.to_string()) == Some(id));
        let next = (same_source && !row.is_empty()).then_some(row);
        if next == self.selection {
            return;
        }
        self.as_mut().clear_details();
        self.as_mut().rust_mut().selection = next;
        if demo {
            if let Some(row) = self.selection.clone().filter(|_| self.enabled) {
                if let Some(detail) = crate::demo::process_details(&row) {
                    self.as_mut().set_details_row(QString::from(&row));
                    self.set_details_json(QString::from(detail.to_string()));
                }
            }
        } else {
            self.request_details();
        }
    }

    fn request_details(mut self: Pin<&mut Self>) {
        let (Some(session), Some(row_id)) = (self.session, self.selection.clone()) else {
            return;
        };
        if !self.enabled || !self.settings_known || self.settings_pending.is_some() {
            return;
        }
        let pending = send(
            session,
            ClientMessage::ProcessDetails {
                request_id: request_id(),
                row_id,
                sender_uid: None,
                reply: None,
            },
        );
        let queued = pending.is_some();
        self.as_mut().rust_mut().details_pending = pending;
        self.as_mut().set_details_busy(queued);
        if !queued {
            self.set_details_notice(QString::from("Could not request process details."));
        }
    }

    fn clear_details(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().details_pending = None;
        self.as_mut().set_details_json(QString::default());
        self.as_mut().set_details_row(QString::default());
        self.as_mut().set_details_busy(false);
        self.set_details_notice(QString::default());
    }

    fn open_consent(mut self: Pin<&mut Self>) {
        if self.enabled || !self.settings_known || self.settings_busy {
            return;
        }
        if let Some(session) = self.session {
            self.as_mut().rust_mut().consent_session = Some(session);
            self.set_consent_open(true);
        }
    }

    fn cancel_consent(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().consent_session = None;
        self.set_consent_open(false);
    }

    fn confirm_consent(mut self: Pin<&mut Self>) {
        let reviewed = self.consent_session;
        self.as_mut().cancel_consent();
        self.as_mut().poll();
        if reviewed.is_none() || reviewed != self.session || self.settings_busy {
            return;
        }
        self.send_settings(ClientMessage::ProcessDetailsEnable {
            request_id: request_id(),
            consent_text_id: CONSENT_TEXT_ID.to_owned(),
            sender_uid: None,
            reply: None,
        });
    }

    fn disable(mut self: Pin<&mut Self>) {
        self.as_mut().poll();
        if !self.enabled || self.settings_busy {
            return;
        }
        self.as_mut().clear_details();
        self.send_settings(ClientMessage::ProcessDetailsDisable {
            request_id: request_id(),
            reply: None,
        });
    }

    fn deliver(mut self: Pin<&mut Self>, incoming: ReceivedServerMessage) {
        let session =
            crate::bridge_runtime::handles().and_then(|handles| handles.process_details_session());
        if session != self.session || session != Some(incoming.connection_id) {
            return;
        }
        let ServerMessage::ProcessDetails {
            request_id,
            outcome,
        } = incoming.message
        else {
            return;
        };
        if self
            .settings_pending
            .as_ref()
            .is_some_and(|pending| pending.matches(&request_id, None))
        {
            let disabling = self
                .settings_pending
                .as_ref()
                .is_some_and(|pending| pending.disabling);
            self.as_mut().rust_mut().settings_pending = None;
            self.as_mut().set_settings_busy(false);
            if let Outcome::Settings { settings } = outcome {
                self.apply_settings(settings, disabling);
            } else {
                self.set_settings_notice(QString::from(
                    "The bridge did not confirm the setting. Refresh to check it.",
                ));
            }
            return;
        }
        if !self.enabled
            || !self.settings_known
            || !self
                .details_pending
                .as_ref()
                .is_some_and(|pending| pending.matches(&request_id, self.selection.as_deref()))
        {
            return;
        }
        self.as_mut().rust_mut().details_pending = None;
        self.as_mut().set_details_busy(false);
        match outcome {
            Outcome::Details { details } => {
                if let (Some(row), Ok(json)) =
                    (self.selection.clone(), serde_json::to_string(&details))
                {
                    self.as_mut().set_details_row(QString::from(&row));
                    self.set_details_json(QString::from(&json));
                }
            }
            Outcome::Off => {
                self.as_mut().set_enabled(false);
                self.as_mut().clear_details();
                self.refresh();
            }
            Outcome::NotRetained => self.set_details_notice(QString::from(
                "Details were not retained for this connection.",
            )),
            Outcome::Busy => self.set_details_notice(QString::from(
                "The bridge is busy. Select the connection again to retry.",
            )),
            _ => self.set_details_notice(QString::from("Process details are unavailable.")),
        }
    }

    fn apply_settings(mut self: Pin<&mut Self>, settings: Settings, disabling: bool) {
        let should_fetch = settings.enabled && (!self.enabled || self.details_json.is_empty());
        let disable_not_saved =
            !settings.enabled && !settings.persistent && (disabling || self.disable_not_saved);
        self.as_mut().rust_mut().disable_not_saved = disable_not_saved;
        let mut notice = settings_notice(&settings, disable_not_saved);
        if settings.enabled {
            if let Some(uid) = settings.consent.and_then(|consent| consent.accepted_by_uid) {
                if !notice.is_empty() {
                    notice.push(' ');
                }
                notice.push_str(&format!("Enabled by user ID {uid}."));
            }
        } else {
            self.as_mut().clear_details();
            self.as_mut().cancel_consent();
        }
        self.as_mut().set_settings_known(true);
        self.as_mut().set_enabled(settings.enabled);
        self.as_mut().set_settings_notice(QString::from(&notice));
        if should_fetch && self.details_pending.is_none() {
            self.request_details();
        }
    }
}

#[cfg(test)]
#[path = "process_details_controller/tests.rs"]
mod tests;
