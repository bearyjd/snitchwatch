//! Private profile audit replies. Writer waits never run on the message pump.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::audit::{NetworkIds, MAX_AGE_DAYS, MAX_RECORDS};
use super::audit_writer::{AuditHandle, ClearAnswer, NetworksAnswer, PageReply, Pending, Refused};
use super::ProfilesManager;
use crate::ws_messages::{
    ClientMessage, ProfileAuditConsent, ProfileAuditNetworkSettings,
    ProfileAuditOutcome as Outcome, ServerMessage, PROFILE_AUDIT_NETWORKS_CONSENT_TEXT_ID,
};
use crate::Corr;
use tokio::time::{timeout_at, Instant};

const TIMEOUT: Duration = Duration::from_secs(5);

pub struct ProfileAuditRouter {
    writer: AuditHandle,
    profiles: Arc<ProfilesManager>,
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

enum Submitted {
    Read(Pending<PageReply>),
    Clear(Pending<ClearAnswer>),
    Networks(Pending<NetworksAnswer>),
}

impl ProfileAuditRouter {
    pub fn new(writer: AuditHandle, profiles: Arc<ProfilesManager>) -> Self {
        Self {
            writer,
            profiles,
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
        let profiles = self.profiles.clone();
        let corr = corr.clone();
        let deadline = Instant::now() + TIMEOUT;
        tokio::spawn(async move {
            let submitted = command.submit(&writer, &profiles, deadline).await;
            let queued = submitted.is_ok();
            let work = async {
                match submitted {
                    Ok(submitted) => submitted.answer().await,
                    Err(Refused::Gone) => Outcome::Unavailable,
                    Err(Refused::Busy) => Outcome::Busy,
                }
            };
            tokio::pin!(work);
            let (outcome, queued_mutation) = match timeout_at(deadline, work.as_mut()).await {
                Ok(outcome) => {
                    drop(mutation);
                    (outcome, None)
                }
                Err(_) if queued => (Outcome::Unavailable, mutation),
                Err(_) => {
                    drop(mutation);
                    (Outcome::Unavailable, None)
                }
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
    async fn submit(
        self,
        writer: &AuditHandle,
        profiles: &ProfilesManager,
        deadline: Instant,
    ) -> Result<Submitted, Refused> {
        // Order Clear and consent changes with the same switch lock as
        // transition records. It covers submission only, never the writer wait.
        let _switch = if matches!(self, Self::Read(..)) {
            None
        } else {
            let guard = timeout_at(deadline, profiles.switch_lock.lock())
                .await
                .map_err(|_| Refused::Gone)?;
            if Instant::now() >= deadline {
                return Err(Refused::Gone);
            }
            Some(guard)
        };
        match self {
            Self::Read(before_seq, limit) => writer.read(before_seq, limit).map(Submitted::Read),
            Self::Clear(uid) => {
                let pending = writer.clear(uid)?;
                profiles.cancel_enforcement_audit();
                Ok(Submitted::Clear(pending))
            }
            Self::Networks(uid, true) => writer
                .enable_networks(uid, PROFILE_AUDIT_NETWORKS_CONSENT_TEXT_ID)
                .map(Submitted::Networks),
            Self::Networks(uid, false) => writer
                .disable_networks(uid)
                .map(Submitted::Networks)
                .map_err(|_| Refused::Gone),
        }
    }
}

impl Submitted {
    async fn answer(self) -> Outcome {
        match self {
            Self::Read(pending) => pending.wait().await.map(|reply| Outcome::Page {
                records: reply.page.records,
                next_before_seq: reply.page.next_before_seq,
                persistent: reply.persistent,
                reason: reply.reason.map(str::to_owned),
                dropped_since_load: reply.dropped_since_load,
                records_kept: MAX_RECORDS,
                max_age_days: MAX_AGE_DAYS,
                network_settings: Some(network_settings(reply.network_ids)),
            }),
            Self::Clear(pending) => pending.wait().await.map(|reply| Outcome::Cleared {
                cleared: reply.cleared,
                reason: reply.reason.map(str::to_owned),
            }),
            Self::Networks(pending) => pending.wait().await.map(networks),
        }
        .unwrap_or(Outcome::Unavailable)
    }
}

fn network_settings(settings: NetworkIds) -> ProfileAuditNetworkSettings {
    let consent =
        settings
            .consent_text_id
            .zip(settings.accepted_ms)
            .map(|(text_id, accepted_ms)| ProfileAuditConsent {
                text_id,
                accepted_ms,
                accepted_by_uid: settings.accepted_by_uid,
            });
    ProfileAuditNetworkSettings {
        enabled: settings.enabled,
        consent,
    }
}

fn networks(reply: NetworksAnswer) -> Outcome {
    let ProfileAuditNetworkSettings { enabled, consent } = network_settings(reply.settings);
    Outcome::Networks {
        enabled,
        consent,
        erased: reply.erased,
        reason: reply.reason.map(str::to_owned),
    }
}

#[cfg(test)]
#[path = "audit_router_tests.rs"]
mod tests;
