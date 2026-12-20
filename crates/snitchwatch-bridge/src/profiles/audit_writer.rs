//! The audit writer: one task that owns the ring and the file (P07-1c; spec
//! `2026-12-19-p07-profile-transition-audit-log.md`, "Write path").
//!
//! Producers hold an [`AuditHandle`]. A record is offered with `try_reserve`
//! on a bounded channel (32) and is dropped, and counted, when it is full.
//! Clear and network recording on go on a separate priority channel (4) and
//! are answered `Busy` when it is full; network recording **off** never is: it
//! raises `off_epoch` and wakes the writer, which checks `off_epoch` before
//! every other source. Page reads have their own channel (8).
//!
//! Every producer operation is one critical section under the handle's std
//! mutex (never held across an `await` or I/O): it draws the epoch and the
//! seq, and flips the network mirror only after the command was accepted. The
//! epoch lives in memory only (a seq-to-epoch map here, never in the file or
//! in [`Record`]).
//!
//! The writer is the authority on `network`: a record keeps it only when
//! recording is on **and** its epoch is at least `on_epoch`. A Clear raises
//! `drop_floor`, discarding records built before it and keeping those built
//! after. A disable strips `network` from everything and deletes nothing.
//! An enable older than the last applied disable is a no-op (issue #485 H).
//! All file I/O runs in `spawn_blocking`. Logs name only error kinds.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tracing::error;

use super::audit_writer_shared::lock;
pub(crate) use super::audit_writer_shared::Shared;
use crate::profiles::audit::{AuditStore, Kind, NetworkIds, Page, Record, Ring, Trigger};

pub const RECORD_CHANNEL: usize = 32;
pub const PRIORITY_CHANNEL: usize = 4;
pub const READ_CHANNEL: usize = 8;
/// Disable waiters kept at once, whatever the number of connections.
pub const MAX_DISABLE_WAITERS: usize = 16;

pub const CLEAR_FAILED_REASON: &str = "the saved profile history couldn't be cleared";
pub const ERASE_FAILED_REASON: &str = "the saved network names couldn't be erased";

/// Wall-clock milliseconds; injectable so tests need no real time.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(|| chrono::Utc::now().timestamp_millis())
}

/// The outcome of a Clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClearAnswer {
    pub cleared: bool,
    pub reason: Option<&'static str>,
}

/// The network recording setting after a command. `erased` is `Some` after a
/// disable and `None` after an enable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworksAnswer {
    pub settings: NetworkIds,
    pub erased: Option<bool>,
    pub reason: Option<&'static str>,
}

/// A page of the log with the state the reply reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageReply {
    pub page: Page,
    pub persistent: bool,
    pub reason: Option<&'static str>,
    pub dropped_since_load: u64,
    pub network_ids: NetworkIds,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offered {
    Queued,
    /// The record channel was full; the record is counted and dropped.
    Dropped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The channel is full; nothing was changed.
    Busy,
    Gone,
}

/// The writer task has ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriterGone;

/// An answer on its way: await it under the caller's own timeout.
pub enum Pending<T> {
    One(oneshot::Receiver<T>),
    Shared(watch::Receiver<Option<T>>),
}

impl<T: Clone> Pending<T> {
    pub async fn wait(self) -> Result<T, WriterGone> {
        match self {
            Self::One(rx) => rx.await.map_err(|_| WriterGone),
            Self::Shared(mut rx) => {
                let seen = rx.wait_for(Option::is_some).await.map_err(|_| WriterGone)?;
                seen.clone().ok_or(WriterGone)
            }
        }
    }

    /// The answer if it has already arrived.
    pub fn try_get(&mut self) -> Option<T> {
        match self {
            Self::One(rx) => rx.try_recv().ok(),
            Self::Shared(rx) => rx.borrow().clone(),
        }
    }
}

struct Queued {
    epoch: u64,
    record: Record,
}

enum Command {
    Clear {
        epoch: u64,
        record: Record,
        reply: oneshot::Sender<ClearAnswer>,
    },
    Enable {
        epoch: u64,
        consent_text_id: String,
        accepted_ms: i64,
        uid: Option<u32>,
        reply: oneshot::Sender<NetworksAnswer>,
    },
}

enum ReadRequest {
    Page {
        before_seq: Option<u64>,
        limit: usize,
        reply: oneshot::Sender<PageReply>,
    },
    SupportSummary(oneshot::Sender<crate::support_bundle::section::AuditSummary>),
}

/// The producer side of the writer. Cheap to clone.
#[derive(Clone)]
pub struct AuditHandle {
    shared: Arc<Shared>,
    clock: Clock,
    records: mpsc::Sender<Queued>,
    priority: mpsc::Sender<Command>,
    reads: mpsc::Sender<ReadRequest>,
}

pub(crate) struct Receivers {
    records: mpsc::Receiver<Queued>,
    priority: mpsc::Receiver<Command>,
    reads: mpsc::Receiver<ReadRequest>,
}

fn refused<T>(e: TrySendError<T>) -> Refused {
    match e {
        TrySendError::Full(_) => Refused::Busy,
        TrySendError::Closed(_) => Refused::Gone,
    }
}

impl AuditHandle {
    pub(super) fn now_ms(&self) -> i64 {
        (self.clock)()
    }

    /// Offers `record` (its `seq` and `droppedBefore` are set here). Never
    /// waits.
    pub fn record(&self, mut record: Record) -> Result<Offered, WriterGone> {
        let shared = &self.shared;
        let _producer = lock(&shared.producer);
        let permit = match self.records.try_reserve() {
            Ok(permit) => permit,
            Err(TrySendError::Full(())) => {
                shared.dropped_pending.fetch_add(1, Ordering::SeqCst);
                shared.dropped_since_load.fetch_add(1, Ordering::SeqCst);
                return Ok(Offered::Dropped);
            }
            Err(TrySendError::Closed(())) => return Err(WriterGone),
        };
        record.seq = shared.next_seq.fetch_add(1, Ordering::SeqCst);
        if !shared.mirror.load(Ordering::SeqCst) {
            record.network = None;
        }
        let carried = shared.dropped_pending.load(Ordering::SeqCst);
        record.dropped_before = (carried > 0).then_some(carried);
        permit.send(Queued {
            epoch: shared.epoch.load(Ordering::SeqCst),
            record,
        });
        // Reset only once the record that carries the count is queued.
        shared.dropped_pending.fetch_sub(carried, Ordering::SeqCst);
        Ok(Offered::Queued)
    }

    /// Clears the log. `Busy` (nothing changed) when the priority channel is
    /// full.
    pub fn clear(&self, uid: Option<u32>) -> Result<Pending<ClearAnswer>, Refused> {
        let shared = &self.shared;
        let _producer = lock(&shared.producer);
        let permit = self.priority.try_reserve().map_err(refused)?;
        let epoch = shared.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        // Both drop counters reset here, under the producer mutex that every
        // other change to them holds, so a reset can't land between
        // `record()`'s read and its subtraction. A drop after this point is
        // a loss after the Clear and stays reported.
        shared.dropped_pending.store(0, Ordering::SeqCst);
        shared.dropped_since_load.store(0, Ordering::SeqCst);
        let record = Record {
            seq: shared.next_seq.fetch_add(1, Ordering::SeqCst),
            at_ms: (self.clock)(),
            kind: Kind::Cleared,
            from: None,
            to: None,
            trigger: Trigger::Manual,
            network: None,
            actor_uid: uid,
            enforcement: None,
            dropped_before: None,
        };
        let (reply, rx) = oneshot::channel();
        permit.send(Command::Clear {
            epoch,
            record,
            reply,
        });
        Ok(Pending::One(rx))
    }

    /// Turns network recording on. `Busy` (epoch, seq and mirror untouched)
    /// when the priority channel is full; the mirror flips after the command
    /// is queued.
    pub fn enable_networks(
        &self,
        uid: Option<u32>,
        consent_text_id: &str,
    ) -> Result<Pending<NetworksAnswer>, Refused> {
        let shared = &self.shared;
        let _producer = lock(&shared.producer);
        let permit = self.priority.try_reserve().map_err(refused)?;
        let epoch = shared.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let (reply, rx) = oneshot::channel();
        permit.send(Command::Enable {
            epoch,
            consent_text_id: consent_text_id.to_string(),
            accepted_ms: (self.clock)(),
            uid,
            reply,
        });
        shared.mirror.store(true, Ordering::SeqCst);
        Ok(Pending::One(rx))
    }

    /// Turns network recording off and erases the stored ids. Never refused
    /// for room.
    pub fn disable_networks(
        &self,
        uid: Option<u32>,
    ) -> Result<Pending<NetworksAnswer>, WriterGone> {
        let shared = &self.shared;
        let _producer = lock(&shared.producer);
        if self.records.is_closed() {
            return Err(WriterGone);
        }
        let epoch = shared.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let pending = shared.register_waiter(epoch, uid);
        shared.off_epoch.fetch_max(epoch, Ordering::SeqCst);
        shared.mirror.store(false, Ordering::SeqCst);
        shared.off_wake.notify_one();
        Ok(pending)
    }

    /// Asks for a page. `Busy` when the read channel is full.
    pub fn read(
        &self,
        before_seq: Option<u64>,
        limit: usize,
    ) -> Result<Pending<PageReply>, Refused> {
        let permit = self.reads.try_reserve().map_err(refused)?;
        let (reply, rx) = oneshot::channel();
        permit.send(ReadRequest::Page {
            before_seq,
            limit,
            reply,
        });
        Ok(Pending::One(rx))
    }

    pub(crate) fn support_summary(&self) -> Result<Pending<crate::support_bundle::section::AuditSummary>, Refused> {
        let permit = self.reads.try_reserve().map_err(refused)?;
        let (reply, rx) = oneshot::channel();
        permit.send(ReadRequest::SupportSummary(reply));
        Ok(Pending::One(rx))
    }

    /// Records dropped for a full channel since the bridge started.
    pub fn dropped_since_load(&self) -> u64 {
        self.shared.dropped_since_load.load(Ordering::SeqCst)
    }

    /// The producers' copy of "network ids are on" (an optimisation only).
    pub fn network_mirror(&self) -> bool {
        self.shared.mirror.load(Ordering::SeqCst)
    }

    pub fn epoch(&self) -> u64 {
        self.shared.epoch.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }
}

/// Starts the writer over `store`. The task ends when every handle is gone.
pub fn spawn(store: AuditStore, clock: Clock) -> (AuditHandle, JoinHandle<()>) {
    let (handle, writer, receivers) = build(store, clock);
    (handle, tokio::spawn(writer.run(receivers)))
}

#[cfg(feature = "audit-writer-test-seams")]
#[doc(hidden)]
pub fn spawn_with_gates(
    store: AuditStore,
    clock: Clock,
    gates: super::audit_writer_gates::Gates,
) -> (AuditHandle, JoinHandle<()>) {
    let (handle, mut writer, receivers) = build(store, clock);
    writer.gates = gates;
    (handle, tokio::spawn(writer.run(receivers)))
}

pub(crate) fn build(store: AuditStore, clock: Clock) -> (AuditHandle, Writer, Receivers) {
    let shared = Arc::new(Shared::new(
        store.ring().next_seq(),
        store.ring().network_ids().enabled,
    ));
    let (records, records_rx) = mpsc::channel(RECORD_CHANNEL);
    let (priority, priority_rx) = mpsc::channel(PRIORITY_CHANNEL);
    let (reads, reads_rx) = mpsc::channel(READ_CHANNEL);
    let handle = AuditHandle {
        shared: shared.clone(),
        clock: clock.clone(),
        records,
        priority,
        reads,
    };
    let receivers = Receivers {
        records: records_rx,
        priority: priority_rx,
        reads: reads_rx,
    };
    (handle, Writer::new(store, shared, clock), receivers)
}

pub(crate) struct Writer {
    store: AuditStore,
    shared: Arc<Shared>,
    clock: Clock,
    /// Records read from the channel and not yet in the ring.
    pending: Vec<Queued>,
    /// The epoch of each record in the ring (absent: loaded from the file, 0).
    epochs: HashMap<u64, u64>,
    drop_floor: u64,
    on_epoch: u64,
    applied_off_epoch: u64,
    dead: bool,
    #[cfg(any(test, feature = "audit-writer-test-seams"))]
    pub(crate) gates: super::audit_writer_gates::Gates,
}

impl Writer {
    pub(crate) fn new(mut store: AuditStore, shared: Arc<Shared>, clock: Clock) -> Self {
        // A file with recording off holds no network names, whatever its
        // records say (defence in depth against an edited file).
        if !store.ring().network_ids().enabled {
            store.ring_mut().strip_network_all();
        }
        Self {
            store,
            shared,
            clock,
            pending: Vec::new(),
            epochs: HashMap::new(),
            drop_floor: 0,
            on_epoch: 0,
            applied_off_epoch: 0,
            dead: false,
            #[cfg(any(test, feature = "audit-writer-test-seams"))]
            gates: Default::default(),
        }
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

    fn keeps_network(&self, epoch: u64) -> bool {
        self.store.ring().network_ids().enabled && epoch >= self.on_epoch
    }

    /// Moves the records read so far into the ring: those below the drop
    /// floor are dropped, `network` goes unless the keep rule holds.
    pub(crate) fn merge_pending(&mut self) {
        let now = self.now();
        for Queued { epoch, mut record } in std::mem::take(&mut self.pending) {
            if epoch < self.drop_floor {
                continue;
            }
            if !self.keeps_network(epoch) {
                record.network = None;
            }
            let seq = record.seq;
            if self.store.ring_mut().insert_by_seq(record, now) {
                self.epochs.insert(seq, epoch);
            }
        }
        let live: HashSet<u64> = self.store.ring().records().iter().map(|r| r.seq).collect();
        self.epochs.retain(|seq, _| live.contains(seq));
    }

    /// Clear at epoch `epoch`: raises the floor (never lowers it), keeps the
    /// records built at or after it, inserts the `cleared` record by seq.
    pub(crate) fn apply_clear(&mut self, epoch: u64, record: Record) {
        self.drop_floor = self.drop_floor.max(epoch);
        let floor = self.drop_floor;
        self.pending.retain(|q| q.epoch >= floor);
        let epochs = &self.epochs;
        self.store
            .ring_mut()
            .retain(|r| epochs.get(&r.seq).copied().unwrap_or(0) >= floor);
        self.merge_pending();
        if epoch >= floor {
            let (seq, now) = (record.seq, self.now());
            if self.store.ring_mut().insert_by_seq(record, now) {
                self.epochs.insert(seq, epoch);
            }
        }
    }

    /// Network recording off, applied up to `applied`: nothing is deleted
    /// except, on a file that could not be read, what that file held. That
    /// file's replacement gets a `cleared` record; it is only staged here:
    /// the ring from before it is returned so a failed write can take it
    /// back out (nothing was cleared then).
    pub(crate) fn apply_disable(&mut self, applied: u64, uid: Option<u32>) -> Option<Ring> {
        self.applied_off_epoch = self.applied_off_epoch.max(applied);
        let mut ids = self.store.ring().network_ids().clone();
        ids.enabled = false;
        self.store.ring_mut().set_network_ids(ids);
        self.store.ring_mut().strip_network_all();
        for queued in &mut self.pending {
            queued.record.network = None;
        }
        self.merge_pending();
        if !self.store.read_blocked() {
            return None;
        }
        let before = self.store.ring().clone();
        let seq = self.shared.next_seq.fetch_add(1, Ordering::SeqCst);
        let now = self.now();
        let record = Record {
            seq,
            at_ms: now,
            kind: Kind::Cleared,
            from: None,
            to: None,
            trigger: Trigger::Manual,
            network: None,
            actor_uid: uid,
            enforcement: None,
            dropped_before: None,
        };
        if self.store.ring_mut().insert_by_seq(record, now) {
            self.epochs.insert(seq, applied);
        }
        Some(before)
    }

    /// Network recording on at `epoch`. `changed` is false for the no-op of
    /// an enable older than a disable, applied or published.
    pub(crate) fn apply_enable(
        &mut self,
        epoch: u64,
        consent_text_id: String,
        accepted_ms: i64,
        uid: Option<u32>,
    ) -> (NetworksAnswer, bool) {
        // Also a no-op when a newer disable is published but not applied
        // yet: it would overtake this enable the moment the writer got to it.
        let changed =
            epoch >= self.applied_off_epoch && epoch > self.shared.off_epoch.load(Ordering::SeqCst);
        if changed {
            self.store.ring_mut().set_network_ids(NetworkIds {
                enabled: true,
                consent_text_id: Some(consent_text_id),
                accepted_ms: Some(accepted_ms),
                accepted_by_uid: uid,
            });
            self.on_epoch = self.on_epoch.max(epoch);
        }
        let answer = NetworksAnswer {
            settings: self.store.ring().network_ids().clone(),
            erased: None,
            reason: None,
        };
        (answer, changed)
    }

    #[cfg(test)]
    pub(crate) fn drop_floor(&self) -> u64 {
        self.drop_floor
    }

    #[cfg(test)]
    pub(crate) fn push_pending(&mut self, epoch: u64, record: Record) {
        self.pending.push(Queued { epoch, record });
    }

    #[cfg(test)]
    pub(crate) fn store(&self) -> &AuditStore {
        &self.store
    }

    /// Runs `work` on the store in `spawn_blocking`.
    async fn blocking<R: Default + Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut AuditStore, i64) -> R + Send + 'static,
    ) -> R {
        let mut store = std::mem::replace(&mut self.store, AuditStore::in_memory());
        let now = self.now();
        #[cfg(any(test, feature = "audit-writer-test-seams"))]
        let gate = self.gates.in_write.clone();
        let joined = tokio::task::spawn_blocking(move || {
            #[cfg(any(test, feature = "audit-writer-test-seams"))]
            if let Some(gate) = gate {
                gate.pass_blocking();
            }
            let out = work(&mut store, now);
            (store, out)
        })
        .await;
        match joined {
            Ok((store, out)) => {
                self.store = store;
                out
            }
            Err(_) => {
                error!("the profile history writer's file task failed; stopping it");
                self.dead = true;
                R::default()
            }
        }
    }

    async fn save(&mut self) {
        self.blocking(|store, now| store.save(now)).await;
    }

    async fn save_replacing(&mut self) -> bool {
        self.blocking(|store, now| store.save_replacing(now).is_ok())
            .await
    }

    /// Applies a disable that is due: reads `off_epoch` first, strips and
    /// writes, then answers the waiters that value covers.
    async fn apply_off_if_due(&mut self) {
        let applied = self.shared.off_epoch.load(Ordering::SeqCst);
        if applied <= self.applied_off_epoch {
            return;
        }
        if self.dead {
            // The real store is gone: nothing was erased, say so.
            self.applied_off_epoch = applied;
            let answer = self.erase_answer(false);
            self.shared.answer_waiters(applied, &answer);
            return;
        }
        let uid = self.shared.newest_uid_up_to(applied);
        let staged = self.apply_disable(applied, uid);
        let erased = self.save_replacing().await;
        if let (false, Some(before)) = (erased, staged) {
            *self.store.ring_mut() = before;
            self.merge_pending(); // forgets the staged record's epoch
        }
        let answer = self.erase_answer(erased);
        self.shared.answer_waiters(applied, &answer);
    }

    fn erase_answer(&self, erased: bool) -> NetworksAnswer {
        NetworksAnswer {
            settings: self.store.ring().network_ids().clone(),
            erased: Some(erased),
            reason: (!erased).then_some(ERASE_FAILED_REASON),
        }
    }

    async fn command(&mut self, command: Command) {
        #[cfg(any(test, feature = "audit-writer-test-seams"))]
        if let Some(gate) = self.gates.before_command.clone() {
            gate.pass().await;
        }
        // A level check, not a wake-up: a disable registered while this
        // command was in hand must be applied before it.
        self.apply_off_if_due().await;
        if self.dead {
            // The file task failed: the store in hand is an empty
            // placeholder, so nothing here may report success.
            match command {
                Command::Clear { reply, .. } => {
                    let _ = reply.send(ClearAnswer {
                        cleared: false,
                        reason: Some(CLEAR_FAILED_REASON),
                    });
                }
                Command::Enable { reply, .. } => {
                    let _ = reply.send(NetworksAnswer {
                        settings: NetworkIds::default(),
                        erased: None,
                        reason: None,
                    });
                }
            }
            return;
        }
        match command {
            Command::Clear {
                epoch,
                record,
                reply,
            } => {
                self.apply_clear(epoch, record);
                let cleared = self.save_replacing().await;
                let _ = reply.send(ClearAnswer {
                    cleared,
                    reason: (!cleared).then_some(CLEAR_FAILED_REASON),
                });
            }
            Command::Enable {
                epoch,
                consent_text_id,
                accepted_ms,
                uid,
                reply,
            } => {
                let (answer, changed) = self.apply_enable(epoch, consent_text_id, accepted_ms, uid);
                if changed {
                    self.merge_pending();
                    self.save().await;
                }
                let _ = reply.send(answer);
            }
        }
    }

    /// Merges what has been read and writes once.
    async fn flush(&mut self) {
        self.apply_off_if_due().await;
        if self.dead {
            return;
        }
        if !self.pending.is_empty() {
            self.merge_pending();
            self.save().await;
        }
    }

    /// `first` was just read: coalesce the queue, apply what is due and
    /// queued as commands (so a record built after one sees it), then write.
    async fn take_records(&mut self, first: Queued, receivers: &mut Receivers) {
        self.pending.push(first);
        #[cfg(any(test, feature = "audit-writer-test-seams"))]
        if let Some(gate) = self.gates.after_record.clone() {
            gate.pass().await;
        }
        // One batch at most, so a busy producer can't delay the write and
        // the disable check; the rest is read on the next turn.
        while self.pending.len() < RECORD_CHANNEL {
            let Ok(queued) = receivers.records.try_recv() else {
                break;
            };
            self.pending.push(queued);
        }
        while let Ok(command) = receivers.priority.try_recv() {
            self.command(command).await;
        }
        self.flush().await;
    }

    fn serve(&self, request: ReadRequest) {
        match request {
            ReadRequest::Page { before_seq, limit, reply } => {
                let page = self.store.ring().page(before_seq, limit);
                let _ = reply.send(PageReply {
                    page,
                    persistent: self.store.persistent(),
                    reason: self.store.reason(),
                    dropped_since_load: self.shared.dropped_since_load.load(Ordering::SeqCst),
                    network_ids: self.store.ring().network_ids().clone(),
                });
            }
            ReadRequest::SupportSummary(reply) => {
                let now = self.now();
                let from = now.saturating_sub(86_400_000);
                let transitions_24h = self.store.ring().records().iter().filter(|record| {
                    (from..=now).contains(&record.at_ms)
                        && matches!(record.kind, super::audit::Kind::Activated | super::audit::Kind::Deactivated)
                }).count() as u64;
                let _ = reply.send(crate::support_bundle::section::AuditSummary {
                    persistent: self.store.persistent(),
                    transitions_24h,
                });
            }
        }
    }

    /// Reads what the handles queued before the last one went away, then
    /// writes it.
    async fn drain(&mut self, receivers: &mut Receivers) {
        while let Ok(queued) = receivers.records.try_recv() {
            self.pending.push(queued);
        }
        while let Ok(command) = receivers.priority.try_recv() {
            self.command(command).await;
        }
        while let Ok(request) = receivers.reads.try_recv() {
            self.serve(request);
        }
        self.flush().await;
    }

    /// The writer's future. The closing guard exists before the first poll,
    /// so even a task aborted before it ever ran releases its waiters.
    pub(crate) fn run(
        mut self,
        receivers: Receivers,
    ) -> impl std::future::Future<Output = ()> + Send {
        let shared = self.shared.clone();
        let mut closing = Closing {
            shared: shared.clone(),
            receivers,
        };
        async move {
            loop {
                #[cfg(any(test, feature = "audit-writer-test-seams"))]
                if let Some(gate) = self.gates.top.clone() {
                    gate.pass().await;
                }
                if self.dead {
                    break;
                }
                self.apply_off_if_due().await;
                let receivers = &mut closing.receivers;
                // The disable wake-up is last so a stream of disables can't
                // keep every other source waiting; the apply above has already
                // handled whatever was due.
                tokio::select! {
                    biased;
                    command = receivers.priority.recv() => match command {
                        Some(command) => self.command(command).await,
                        None => break,
                    },
                    queued = receivers.records.recv() => match queued {
                        Some(queued) => self.take_records(queued, receivers).await,
                        None => break,
                    },
                    request = receivers.reads.recv() => match request {
                        Some(request) => self.serve(request),
                        None => break,
                    },
                    () = shared.off_wake.notified() => {}
                }
            }
            self.drain(&mut closing.receivers).await;
        }
    }
}

/// Owned by the running writer. However the writer ends (even aborted), it
/// refuses new work and drops the disable waiters, which then see
/// [`WriterGone`]. Closing happens under the producer mutex, so a disable
/// either registered before it (and is dropped here) or sees the channel
/// closed.
struct Closing {
    shared: Arc<Shared>,
    receivers: Receivers,
}

impl Drop for Closing {
    fn drop(&mut self) {
        let _producer = lock(&self.shared.producer);
        self.receivers.records.close();
        self.receivers.priority.close();
        self.receivers.reads.close();
        lock(&self.shared.waiters).clear();
    }
}

#[cfg(test)]
#[path = "audit_writer_review_tests.rs"]
mod review_tests;
#[cfg(test)]
#[path = "audit_writer_task_tests.rs"]
mod task_tests;
#[cfg(test)]
#[path = "audit_writer_tests.rs"]
mod tests;
