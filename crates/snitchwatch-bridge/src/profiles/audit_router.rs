//! Private profile audit replies. Writer waits never run on the message pump.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::audit::{MAX_AGE_DAYS, MAX_RECORDS};
use super::audit_writer::{AuditHandle, NetworksAnswer, Pending, Refused};
use crate::ws_messages::{
    ClientMessage, ProfileAuditConsent, ProfileAuditOutcome as Outcome, ServerMessage,
    PROFILE_AUDIT_NETWORKS_CONSENT_TEXT_ID,
};
use crate::Corr;

const TIMEOUT: Duration = Duration::from_secs(5);

pub struct ProfileAuditRouter {
    writer: AuditHandle,
    mutating_uids: Arc<Mutex<HashSet<Option<u32>>>>,
}

struct MutationSlot {
    uids: Arc<Mutex<HashSet<Option<u32>>>>,
    uid: Option<u32>,
}

impl Drop for MutationSlot {
    fn drop(&mut self) {
        self.uids.lock().unwrap().remove(&self.uid);
    }
}

enum Command {
    Read(Option<u64>, usize),
    Clear(Option<u32>),
    Networks(Option<u32>, bool),
}

impl ProfileAuditRouter {
    pub fn new(writer: AuditHandle) -> Self {
        Self {
            writer,
            mutating_uids: Arc::default(),
        }
    }

    /// Queue work only when the asking connection has reserved its own reply.
    pub fn try_route(&self, message: ClientMessage, corr: &Corr) -> Option<ClientMessage> {
        let action = message.action();
        let (request_id, reply, command) = match message {
            ClientMessage::ProfileAudit {
                request_id,
                before_seq,
                limit,
                reply,
            } => (request_id, reply, Command::Read(before_seq, limit)),
            ClientMessage::ProfileAuditClear {
                request_id,
                sender_uid,
                reply,
            } => (request_id, reply, Command::Clear(sender_uid)),
            ClientMessage::ProfileAuditNetworks {
                request_id,
                enabled,
                sender_uid,
                reply,
                ..
            } => (request_id, reply, Command::Networks(sender_uid, enabled)),
            other => return Some(other),
        };

        let reply = reply?;
        let permit = reply.try_reserve_slot()?;
        let Some(in_flight) = reply.try_profile_audit_slot() else {
            permit.send(ServerMessage::ProfileAudit {
                request_id,
                outcome: Outcome::Busy,
            });
            return None;
        };
        let mutation = match command {
            Command::Clear(uid) | Command::Networks(uid, true) => {
                if !self.mutating_uids.lock().unwrap().insert(uid) {
                    permit.send(ServerMessage::ProfileAudit {
                        request_id,
                        outcome: Outcome::Busy,
                    });
                    return None;
                }
                Some(MutationSlot {
                    uids: self.mutating_uids.clone(),
                    uid,
                })
            }
            _ => None,
        };
        let writer = self.writer.clone();
        let corr = corr.clone();
        tokio::spawn(async move {
            let work = command.run(&writer);
            tokio::pin!(work);
            let (outcome, queued_mutation) =
                match tokio::time::timeout(TIMEOUT, work.as_mut()).await {
                    Ok(outcome) => {
                        drop(mutation);
                        (outcome, None)
                    }
                    Err(_) => (Outcome::Unavailable, mutation),
                };
            tracing::debug!(corr = %corr, conn = corr.conn(), action, "completed profile audit request");
            drop(in_flight);
            permit.send(ServerMessage::ProfileAudit {
                request_id,
                outcome,
            });
            if let Some(_uid_slot) = queued_mutation {
                // The writer still owns the queued mutation after a client
                // timeout. Release this UID only when the writer answers or exits.
                let _ = work.await;
            }
        });
        None
    }
}

impl Command {
    async fn run(self, writer: &AuditHandle) -> Outcome {
        match self {
            Self::Read(before_seq, limit) => {
                answer(writer.read(before_seq, limit), |reply| Outcome::Page {
                    records: reply.page.records,
                    next_before_seq: reply.page.next_before_seq,
                    persistent: reply.persistent,
                    reason: reply.reason.map(str::to_owned),
                    dropped_since_load: reply.dropped_since_load,
                    records_kept: MAX_RECORDS,
                    max_age_days: MAX_AGE_DAYS,
                })
                .await
            }
            Self::Clear(uid) => {
                answer(writer.clear(uid), |reply| Outcome::Cleared {
                    cleared: reply.cleared,
                    reason: reply.reason.map(str::to_owned),
                })
                .await
            }
            Self::Networks(uid, true) => {
                answer(
                    writer.enable_networks(uid, PROFILE_AUDIT_NETWORKS_CONSENT_TEXT_ID),
                    networks,
                )
                .await
            }
            Self::Networks(uid, false) => {
                answer(
                    writer.disable_networks(uid).map_err(|_| Refused::Gone),
                    networks,
                )
                .await
            }
        }
    }
}

async fn answer<T: Clone>(
    pending: Result<Pending<T>, Refused>,
    outcome: impl FnOnce(T) -> Outcome,
) -> Outcome {
    match pending {
        Ok(pending) => pending
            .wait()
            .await
            .map(outcome)
            .unwrap_or(Outcome::Unavailable),
        Err(Refused::Gone) => Outcome::Unavailable,
        Err(Refused::Busy) => Outcome::Busy,
    }
}

fn networks(reply: NetworksAnswer) -> Outcome {
    let settings = reply.settings;
    let consent =
        settings
            .consent_text_id
            .zip(settings.accepted_ms)
            .map(|(text_id, accepted_ms)| ProfileAuditConsent {
                text_id,
                accepted_ms,
                accepted_by_uid: settings.accepted_by_uid,
            });
    Outcome::Networks {
        enabled: settings.enabled,
        consent,
        erased: reply.erased,
        reason: reply.reason.map(str::to_owned),
    }
}

#[cfg(test)]
#[path = "audit_router_tests.rs"]
mod tests;
