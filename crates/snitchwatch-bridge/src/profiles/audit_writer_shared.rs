//! What the producers and the writer share (see `audit_writer.rs`).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex as StdMutex, MutexGuard};

use tokio::sync::{watch, Notify};

use super::audit_writer::{NetworksAnswer, Pending, MAX_DISABLE_WAITERS};

pub(super) struct Waiter {
    epoch: u64,
    uid: Option<u32>,
    tx: watch::Sender<Option<NetworksAnswer>>,
}

pub(super) fn lock<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What producers and the writer share.
pub(crate) struct Shared {
    pub(super) producer: StdMutex<()>,
    pub(super) epoch: AtomicU64,
    pub(super) next_seq: AtomicU64,
    pub(super) off_epoch: AtomicU64,
    pub(super) off_wake: Notify,
    pub(super) mirror: AtomicBool,
    pub(super) dropped_pending: AtomicU64,
    pub(super) dropped_since_load: AtomicU64,
    pub(super) waiters: StdMutex<Vec<Waiter>>,
}

impl Shared {
    pub(crate) fn new(next_seq: u64, mirror: bool) -> Self {
        Self {
            producer: StdMutex::new(()),
            epoch: AtomicU64::new(0),
            next_seq: AtomicU64::new(next_seq.max(1)),
            off_epoch: AtomicU64::new(0),
            off_wake: Notify::new(),
            mirror: AtomicBool::new(mirror),
            dropped_pending: AtomicU64::new(0),
            dropped_since_load: AtomicU64::new(0),
            waiters: StdMutex::new(Vec::new()),
        }
    }

    /// Registers a disable. A full list coalesces onto its newest entry,
    /// which then answers once `epoch` is applied.
    pub(crate) fn register_waiter(&self, epoch: u64, uid: Option<u32>) -> Pending<NetworksAnswer> {
        // The writer answers only waiters it can see, so a disable registers
        // before it publishes its epoch; otherwise the writer could apply
        // and answer in between and strand this waiter.
        debug_assert!(
            self.off_epoch.load(Ordering::SeqCst) < epoch,
            "a disable registers its waiter before publishing its epoch"
        );
        let mut waiters = lock(&self.waiters);
        if waiters.len() >= MAX_DISABLE_WAITERS {
            if let Some(newest) = waiters.last_mut() {
                newest.epoch = epoch;
                newest.uid = uid;
                return Pending::Shared(newest.tx.subscribe());
            }
        }
        let (tx, rx) = watch::channel(None);
        waiters.push(Waiter { epoch, uid, tx });
        Pending::Shared(rx)
    }

    #[cfg(test)]
    pub(crate) fn waiter_count(&self) -> usize {
        lock(&self.waiters).len()
    }

    /// The uid of the newest waiter the application of `applied` answers.
    pub(super) fn newest_uid_up_to(&self, applied: u64) -> Option<u32> {
        let waiters = lock(&self.waiters);
        waiters
            .iter()
            .rfind(|w| w.epoch <= applied)
            .and_then(|w| w.uid)
    }

    /// Answers the waiters whose own epoch is at most `applied`; later ones
    /// stay queued for the next application.
    pub(crate) fn answer_waiters(&self, applied: u64, answer: &NetworksAnswer) {
        let mut waiters = lock(&self.waiters);
        let (done, later): (Vec<_>, Vec<_>) = waiters.drain(..).partition(|w| w.epoch <= applied);
        *waiters = later;
        drop(waiters);
        for waiter in done {
            waiter.tx.send_replace(Some(answer.clone()));
        }
    }
}
