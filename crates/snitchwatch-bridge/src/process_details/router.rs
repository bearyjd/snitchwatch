//! Private request routing. Reads use the bounded in-memory store. A single
//! ordered, bounded worker saves settings without blocking the inbound pump.
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::{mpsc, OwnedSemaphorePermit};
use tokio::task::JoinHandle;

use super::{Lookup, ProcessDetails, CONSENT_TEXT_ID};
use crate::ws_messages::{ClientMessage, ProcessDetailsOutcome as Outcome, ServerMessage};
use crate::Corr;

pub struct ProcessDetailsRouter {
    store: Arc<ProcessDetails>,
    settings: mpsc::Sender<Update>,
}

enum Request {
    Details(String, Option<u32>),
    Settings,
    Enable(String, Option<u32>),
    Disable,
}

struct Update {
    request: Request,
    request_id: String,
    reply: mpsc::OwnedPermit<ServerMessage>,
    _slot: OwnedSemaphorePermit,
    corr: Corr,
}

impl ProcessDetailsRouter {
    pub fn spawn(store: Arc<ProcessDetails>) -> (Self, JoinHandle<()>) {
        let (settings, mut pending) = mpsc::channel::<Update>(8);
        let handle = store.clone();
        let task = tokio::spawn(async move {
            while let Some(update) = pending.recv().await {
                let store = handle.clone();
                let Update {
                    request,
                    request_id,
                    reply,
                    _slot,
                    corr,
                } = update;
                let outcome = tokio::task::spawn_blocking(move || save_settings(&store, request))
                    .await
                    .unwrap_or_else(|_| Outcome::Settings {
                        settings: handle.settings(),
                    });
                tracing::debug!(corr = %corr, conn = corr.conn(), "completed process-details settings request");
                reply.send(ServerMessage::ProcessDetails {
                    request_id,
                    outcome,
                });
            }
        });
        (Self { store, settings }, task)
    }

    pub fn try_route(&self, message: ClientMessage, corr: &Corr) -> Option<ClientMessage> {
        let (request_id, reply, request) = match message {
            ClientMessage::ProcessDetails {
                request_id,
                row_id,
                sender_uid,
                reply,
            } => (request_id, reply, Request::Details(row_id, sender_uid)),
            ClientMessage::ProcessDetailsSettings { request_id, reply } => {
                (request_id, reply, Request::Settings)
            }
            ClientMessage::ProcessDetailsEnable {
                request_id,
                consent_text_id,
                sender_uid,
                reply,
            } => (
                request_id,
                reply,
                Request::Enable(consent_text_id, sender_uid),
            ),
            ClientMessage::ProcessDetailsDisable { request_id, reply } => {
                (request_id, reply, Request::Disable)
            }
            other => return Some(other),
        };
        let reply = reply?;
        let permit = reply.try_reserve_slot()?;
        let Some(slot) = reply.try_process_details_slot() else {
            permit.send(ServerMessage::ProcessDetails {
                request_id,
                outcome: Outcome::Busy,
            });
            return None;
        };
        let outcome = match request {
            Request::Details(row_id, uid) => match self.store.lookup(&row_id, uid) {
                Lookup::Off => Outcome::Off,
                Lookup::NotRetained => Outcome::NotRetained,
                Lookup::Details(details) => Outcome::Details { details },
            },
            Request::Settings => Outcome::Settings {
                settings: self.store.settings(),
            },
            Request::Enable(_, _) | Request::Disable => {
                if let Err(error) = self.settings.try_send(Update {
                    request,
                    request_id,
                    reply: permit,
                    _slot: slot,
                    corr: corr.clone(),
                }) {
                    let Update {
                        reply, request_id, ..
                    } = error.into_inner();
                    reply.send(ServerMessage::ProcessDetails {
                        request_id,
                        outcome: Outcome::Busy,
                    });
                }
                return None;
            }
        };
        permit.send(ServerMessage::ProcessDetails {
            request_id,
            outcome,
        });
        None
    }
}

fn save_settings(store: &ProcessDetails, request: Request) -> Outcome {
    let result = match request {
        Request::Enable(text_id, uid) if text_id == CONSENT_TEXT_ID => {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_millis() as i64);
            store.enable(&text_id, uid, now)
        }
        Request::Disable => store.disable(),
        _ => return Outcome::InvalidRequest,
    };
    if result.is_err() {
        tracing::warn!("could not save process-details settings");
    }
    let mut settings = store.settings();
    if result.is_err() {
        settings.persistent = false;
    }
    Outcome::Settings { settings }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ws_messages::ReplyTo;

    fn disable(id: &str, reply: Option<ReplyTo>) -> ClientMessage {
        ClientMessage::ProcessDetailsDisable {
            request_id: id.to_owned(),
            reply,
        }
    }

    #[test]
    fn settings_work_requires_a_reply_slot_and_is_bounded_per_connection() {
        let (settings, mut updates) = mpsc::channel(16);
        let router = ProcessDetailsRouter {
            store: Arc::new(ProcessDetails::load(None)),
            settings,
        };
        let corr = Corr::internal("test");
        let (tx, mut answers) = mpsc::channel(9);
        let reply = ReplyTo::new(tx);
        assert!(router.try_route(disable("missing", None), &corr).is_none());
        assert!(updates.try_recv().is_err());

        for index in 0..8 {
            router.try_route(
                disable(&format!("pending-{index}"), Some(reply.clone())),
                &corr,
            );
        }
        router.try_route(disable("busy", Some(reply.clone())), &corr);
        assert!(matches!(
            answers.try_recv().unwrap(),
            ServerMessage::ProcessDetails { request_id, outcome: Outcome::Busy }
                if request_id == "busy"
        ));
        assert_eq!(updates.len(), 8);
        drop(updates.try_recv().unwrap());
        router.try_route(disable("after-release", Some(reply)), &corr);
        assert_eq!(updates.len(), 8);
    }
}
