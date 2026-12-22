//! The per-connection reply channel, re-exported from `ws_messages`.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

use super::ServerMessage;
use crate::executable_evidence::{IdentitySession, Operation, Report, Snapshot};

const MAX_PROFILE_AUDIT_IN_FLIGHT: usize = 4;

pub(crate) struct BundleSlot(Arc<AtomicUsize>);

impl Drop for BundleSlot {
    fn drop(&mut self) {
        self.0.store(0, Ordering::Relaxed);
    }
}

pub(crate) struct ProfileAuditSlot(Arc<AtomicUsize>);

impl Drop for ProfileAuditSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A channel back to one WebSocket connection, stamped on rule import and
/// export requests by `ws_server` so their answers reach only the GUI that
/// asked. Never serialized. Clones share the connection's "stopped reading"
/// mark, so a GUI that stops reading is waited on once, not per request.
#[derive(Clone)]
pub struct ReplyTo {
    tx: tokio::sync::mpsc::Sender<ServerMessage>,
    stalled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    audit_in_flight: Arc<AtomicUsize>,
    bundle_in_flight: Arc<AtomicUsize>,
    process_details_in_flight: Arc<tokio::sync::Semaphore>,
    executable_identity: Arc<Mutex<IdentitySession>>,
}

impl ReplyTo {
    /// One connection's channel (call once per connection, then clone).
    pub fn new(tx: tokio::sync::mpsc::Sender<ServerMessage>) -> Self {
        Self {
            tx,
            stalled: std::sync::Arc::default(),
            audit_in_flight: Arc::default(),
            bundle_in_flight: Arc::default(),
            process_details_in_flight: Arc::new(tokio::sync::Semaphore::new(8)),
            executable_identity: Arc::default(),
        }
    }

    /// Store or compare the bridge's evidence on this connection only.
    pub fn finish_executable_check(&self, snapshot: Snapshot, operation: Operation) -> Report {
        self.executable_identity
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .finish(snapshot, operation)
    }

    /// Deliver `message`, waiting for room; `false` when the connection is
    /// gone.
    pub async fn send(&self, message: ServerMessage) -> bool {
        // Artifacts use ExportSession's one expiring slot exclusively.
        if matches!(&message, ServerMessage::CacheSummaryExport { .. }) {
            return false;
        }
        self.tx.send(message).await.is_ok()
    }

    /// Deliver `message` only if there is room now.
    pub fn try_send(&self, message: ServerMessage) -> bool {
        if matches!(&message, ServerMessage::CacheSummaryExport { .. }) {
            return false;
        }
        self.tx.try_send(message).is_ok()
    }

    /// Reserve a private result before taking work out of the socket pump.
    pub(crate) fn try_reserve_slot(&self) -> Option<tokio::sync::mpsc::OwnedPermit<ServerMessage>> {
        self.tx.clone().try_reserve_owned().ok()
    }

    #[allow(deprecated)] // The release builder predates AtomicUsize::try_update.
    pub(crate) fn try_profile_audit_slot(&self) -> Option<ProfileAuditSlot> {
        self.audit_in_flight
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                (count < MAX_PROFILE_AUDIT_IN_FLIGHT).then_some(count + 1)
            })
            .ok()?;
        Some(ProfileAuditSlot(self.audit_in_flight.clone()))
    }

    pub(crate) fn try_bundle_slot(&self) -> Option<BundleSlot> {
        self.bundle_in_flight.compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed).ok()?;
        Some(BundleSlot(self.bundle_in_flight.clone()))
    }

    pub(crate) fn try_process_details_slot(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        self.process_details_in_flight.clone().try_acquire_owned().ok()
    }

    /// Whether the connection was found not reading its answers.
    pub fn stalled(&self) -> bool {
        self.stalled.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn mark_stalled(&self) {
        self.stalled
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// The connection took an answer again: it is reading after all.
    pub fn clear_stalled(&self) {
        self.stalled
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

impl std::fmt::Debug for ReplyTo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReplyTo")
    }
}

impl PartialEq for ReplyTo {
    fn eq(&self, other: &Self) -> bool {
        self.tx.same_channel(&other.tx)
    }
}
