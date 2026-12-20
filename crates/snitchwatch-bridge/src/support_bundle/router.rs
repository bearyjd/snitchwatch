use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::Value;
use tokio::time::Instant;

use crate::{
    profiles::audit_writer::AuditHandle,
    ws_messages::{ClientMessage, ServerMessage, SupportBundleOutcome as Outcome},
    Corr,
};

use super::section::{AuditSummary, Unavailable};

const TIMEOUT: Duration = Duration::from_secs(5);
type UidCounts = Arc<Mutex<HashMap<Option<u32>, usize>>>;
type Builder = dyn Fn(Option<AuditSummary>) -> Result<Value, Unavailable> + Send + Sync;

pub struct SupportBundleRouter {
    uids: UidCounts,
    audit: Option<AuditHandle>,
    build: Arc<Builder>,
}

struct UidSlot {
    uid: Option<u32>,
    counts: UidCounts,
}

impl UidSlot {
    fn reserve(counts: &UidCounts, uid: Option<u32>) -> Option<Self> {
        let mut guarded = counts.lock().ok()?;
        let count = guarded.entry(uid).or_default();
        if *count >= 2 {
            return None;
        }
        *count += 1;
        Some(Self {
            uid,
            counts: counts.clone(),
        })
    }
}

impl Drop for UidSlot {
    fn drop(&mut self) {
        if let Ok(mut counts) = self.counts.lock() {
            if let Some(count) = counts.get_mut(&self.uid) {
                *count -= 1;
                if *count == 0 {
                    counts.remove(&self.uid);
                }
            }
        }
    }
}

impl SupportBundleRouter {
    pub fn new(
        audit: Option<AuditHandle>,
        build: impl Fn(Option<AuditSummary>) -> Result<Value, Unavailable> + Send + Sync + 'static,
    ) -> Self {
        Self {
            uids: Arc::default(),
            audit,
            build: Arc::new(build),
        }
    }

    /// The inbound pump reserves admission and a private reply slot. All
    /// snapshot work is performed off the pump.
    pub fn try_route(&self, message: ClientMessage, corr: &Corr) -> Option<ClientMessage> {
        let ClientMessage::SupportBundle {
            request_id,
            sender_uid,
            reply,
        } = message
        else {
            return Some(message);
        };
        let reply = reply?;
        let permit = reply.try_reserve_slot()?;
        let slots = reply.try_bundle_slot().and_then(|connection| {
            UidSlot::reserve(&self.uids, sender_uid).map(|uid| (connection, uid))
        });
        let Some(slots) = slots else {
            permit.send(ServerMessage::SupportBundle {
                request_id,
                outcome: Outcome::Busy,
            });
            return None;
        };

        let deadline = Instant::now() + TIMEOUT;
        let build = self.build.clone();
        let audit = self.audit.clone();
        let corr = corr.clone();
        tokio::spawn(async move {
            let result = tokio::time::timeout_at(deadline, async move {
                let audit = match audit {
                    Some(handle) => {
                        let Ok(pending) = handle.support_summary() else {
                            return Outcome::Unavailable;
                        };
                        let Ok(summary) = pending.wait().await else {
                            return Outcome::Unavailable;
                        };
                        Some(summary)
                    }
                    None => None,
                };
                if Instant::now() >= deadline {
                    return Outcome::Unavailable;
                }
                // A started blocking job cannot be aborted. The two slots
                // move into it and survive the timeout until it really ends.
                match tokio::task::spawn_blocking(move || {
                    let _slots = slots;
                    build(audit)
                })
                .await
                {
                    Ok(Ok(section)) if Instant::now() < deadline => Outcome::Section { section },
                    _ => Outcome::Unavailable,
                }
            })
            .await
            .unwrap_or(Outcome::Unavailable);
            tracing::debug!(corr = %corr, conn = corr.conn(), "completed support bundle request");
            permit.send(ServerMessage::SupportBundle {
                request_id,
                outcome: result,
            });
        });
        None
    }
}

#[cfg(test)]
#[path = "router_tests.rs"]
mod tests;
