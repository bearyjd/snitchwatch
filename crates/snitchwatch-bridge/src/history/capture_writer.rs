//! The capture writer thread's loop: commit pinned batches, beat, expire,
//! flush, and end the session. A child of [`super`] (it works on [`Shared`]'s
//! private state); split out only to keep `capture.rs` under its size limit.

use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use super::super::capture_stats::add;
use super::super::durable::{DurableError, PinnedBatch};
use super::super::gaps;
use super::super::ledger::LedgerLimits;
use super::super::measure::estimate_bytes;
use super::super::pinned_queue::Message;
use super::super::pins::PinId;
use super::super::retention::{Pause, Schedule};
use super::super::session::SessionEnd;
use super::super::writer::{Engine, WriteError};
use super::Shared;

/// How long the writer waits on a lock held by another connection.
const WRITER_BUSY_TIMEOUT: Duration = Duration::from_millis(250);
/// Wait before the one retry of a failed batch, doubling per lost batch.
const RETRY_BACKOFF_MIN: Duration = Duration::from_millis(100);
const RETRY_BACKOFF_MAX: Duration = Duration::from_secs(2);
/// A failing writer logs at most this often.
const ERROR_LOG_EVERY: Duration = Duration::from_secs(30);
/// After close the writer drains for at most this long; the rest is lost.
const SHUTDOWN_DRAIN: Duration = Duration::from_secs(2);
/// An expiry pass gives way after this long (the next one carries on), so it
/// never holds the writer from its queue, or from a shutdown, for longer.
const EXPIRY_PASS_LIMIT: Duration = Duration::from_secs(1);
/// How long the writer sleeps while something has to be polled: a session
/// start to retry, or a closed queue that a late producer may still reach.
const POLL: Duration = Duration::from_millis(200);

/// What the writer thread keeps between batches.
struct Loop {
    limits: LedgerLimits,
    pulse: gaps::Pulse,
    /// Wait before the one retry of a failed batch.
    backoff: Duration,
    last_logged: Option<Instant>,
    /// Set while eviction cannot make room (D5).
    pause: Pause,
    expiry: Schedule,
}

/// Eviction could not make room: the pause, not a transient write error.
fn is_cap(error: &DurableError) -> bool {
    matches!(error, DurableError::Write(WriteError::Cap))
}

impl Shared {
    /// The writer thread: commit pinned batches until the queue is closed and
    /// empty, or, once closed, until [`SHUTDOWN_DRAIN`] has passed; every
    /// [`CaptureConfig::heartbeat_every`] beat if anything needs it (see
    /// [`gaps::Pulse::beat`]); expire aged events; then flush the loss tallies
    /// and end the session. Between those it sleeps until a message arrives.
    pub(super) fn run_writer(&self, mut engine: Engine, rx: Receiver<Message>, mut began: bool) {
        let rows = engine.budget().rows_per_txn as usize;
        // A short lock wait: a locked database costs a batch, not the thread.
        let _ = engine.connection().busy_timeout(WRITER_BUSY_TIMEOUT);
        let mut st = self.new_loop(&engine);
        self.seed_admission(&engine);
        while let Some(batch) = self.queue.pop_batch(&rx, rows, self.sleep_for(&st, began)) {
            #[cfg(test)]
            self.turns.fetch_add(1, Ordering::SeqCst);
            if self.queue.is_closed() {
                let limit = *self
                    .drain_deadline
                    .get_or_init(|| Instant::now() + SHUTDOWN_DRAIN);
                if Instant::now() >= limit {
                    self.abandon(batch, &rx);
                    break;
                }
            }
            if !began {
                let started_ms = self.registry.now();
                if let Err(e) = engine.begin_session_at(&self.registry, &st.limits, started_ms) {
                    // Nothing is committed (not even a heartbeat) over the
                    // previous session; what is queued is lost, loudly.
                    log_rate_limited(&mut st.last_logged, &e, batch_events(&batch));
                    self.lost_batch(batch);
                    continue;
                }
                let _ = self.live_session_start_ms.set(started_ms);
                began = true;
            }
            self.housekeeping(&mut engine, &mut st);
            if !batch.items.is_empty() {
                self.write(&mut engine, batch, &mut st);
                self.give_back(&mut engine);
            }
        }
        self.finish(&mut engine, &st.limits, began, &mut st.pulse);
    }

    /// How long the writer may sleep for want of a message: until its next
    /// tick or expiry pass. It polls instead before the session began, while
    /// draining, when a wake could be lost, and when a deadline is already
    /// due (a zero interval would spin).
    fn sleep_for(&self, st: &Loop, began: bool) -> Duration {
        if !began || self.queue.is_closed() || !self.queue.keeps_wakes() {
            return POLL;
        }
        let next = st.pulse.remaining().min(st.expiry.remaining());
        if next.is_zero() {
            POLL
        } else {
            next
        }
    }

    /// When an expiry pass gives way: the queue is closed (shutdown is
    /// waiting) or `deadline` has passed.
    pub(in crate::history) fn expiry_stop(&self, deadline: Instant) -> impl Fn() -> bool + '_ {
        move || self.queue.is_closed() || Instant::now() >= deadline
    }

    fn new_loop(&self, engine: &Engine) -> Loop {
        Loop {
            limits: LedgerLimits::from_budget(engine.budget()),
            pulse: gaps::Pulse::new(
                self.heartbeat_every,
                self.idle_beat_every,
                self.registry.now(),
            ),
            backoff: RETRY_BACKOFF_MIN,
            last_logged: None,
            pause: Pause::new(self.pause_min, self.pause_max),
            expiry: Schedule::new(self.expiry_every, Instant::now()),
        }
    }

    /// Writes one batch as the writer loop would, for a test.
    #[cfg(test)]
    pub(in crate::history) fn write_for_test(&self, engine: &mut Engine, batch: PinnedBatch) {
        let mut st = self.new_loop(engine);
        self.write(engine, batch, &mut st);
    }

    /// Runs the writer loop on this thread over whatever is queued, for a test.
    #[cfg(test)]
    pub(in crate::history) fn run_writer_for_test(&self, engine: Engine) {
        let rx = self.queue.take_receiver().expect("not yet taken");
        self.run_writer(engine, rx, false);
    }

    /// Admission's ledger starts from what the store holds, not from zero.
    fn seed_admission(&self, engine: &Engine) {
        match engine.event_bytes() {
            Ok(held) => {
                let mut admission = self.admission.lock().unwrap_or_else(|e| e.into_inner());
                for (process, bytes) in held {
                    admission.seed_bytes(Some(&process), bytes);
                }
            }
            Err(e) => tracing::warn!(error = %e, "history could not read what it already holds"),
        }
    }

    /// Between batches: the heartbeat, an age-expiry pass when one is due,
    /// and giving admission back the bytes eviction removed.
    fn housekeeping(&self, engine: &mut Engine, st: &mut Loop) {
        if st.pulse.due() {
            let beat = st
                .pulse
                .beat(engine, &self.registry, &st.limits, &self.losses);
            match beat {
                Ok(true) => add(&self.counters.heartbeats, 1),
                Ok(false) => {}
                Err(e) => log_rate_limited(&mut st.last_logged, &e, 0),
            }
        }
        let due = st.expiry.due(Instant::now());
        #[cfg(test)]
        let due = self.force_expiry.swap(false, Ordering::SeqCst) || due;
        if due {
            let jumped = st.pulse.take_jumped();
            let stop = self.expiry_stop(Instant::now() + EXPIRY_PASS_LIMIT);
            match engine.expire_aged_until(self.registry.now(), jumped, &mut || stop()) {
                Ok(pass) => {
                    if pass.skipped_for_jump {
                        add(&self.counters.expiry_skipped, 1);
                    }
                    add(&self.counters.expiry_passes, 1);
                }
                Err(e) => log_rate_limited(&mut st.last_logged, &e, 0),
            }
        }
        self.give_back(engine);
    }

    /// Gives admission back the bytes eviction removed.
    fn give_back(&self, engine: &mut Engine) {
        let released = engine.take_released();
        if !released.is_empty() {
            let mut admission = self.admission.lock().unwrap_or_else(|e| e.into_inner());
            for (process, bytes) in released {
                admission.release_bytes(Some(&process), bytes);
            }
        }
    }

    /// Writes one batch: one retry of a transient failure; recording pauses
    /// (with doubling backoff) when eviction cannot make room, and a batch
    /// that arrives during the pause is lost without another attempt.
    fn write(&self, engine: &mut Engine, batch: PinnedBatch, st: &mut Loop) {
        if st.pause.active(Instant::now()) {
            return self.lose_to_cap(batch);
        }
        let mut result = engine.commit_pinned(&batch, &self.registry);
        if result.as_ref().is_err_and(|e| !is_cap(e)) {
            // Once closed there is no time to wait: the retry is immediate.
            if !self.queue.is_closed() {
                std::thread::sleep(st.backoff);
            }
            result = engine.commit_pinned(&batch, &self.registry);
        }
        let events = batch_events(&batch);
        match result {
            Ok(_) => {
                add(&self.counters.written, events);
                st.backoff = RETRY_BACKOFF_MIN;
                if st.pause.reset() {
                    self.counters.cap_paused.store(false, Ordering::Relaxed);
                }
            }
            Err(e) if is_cap(&e) => {
                let delay = st.pause.enter(Instant::now());
                self.counters.cap_paused.store(true, Ordering::Relaxed);
                log_rate_limited(
                    &mut st.last_logged,
                    &format_args!("{e}; retrying in {delay:?}"),
                    events,
                );
                self.lose_to_cap(batch);
            }
            Err(e) => {
                self.lost_batch(batch);
                log_rate_limited(&mut st.last_logged, &e, events);
                st.backoff = (st.backoff * 2).min(RETRY_BACKOFF_MAX);
            }
        }
    }

    /// A batch lost to the pause: a plain `write-failed` tally, counted as
    /// the cap in live state (owner decision 2026-11-24, item 5).
    fn lose_to_cap(&self, batch: PinnedBatch) {
        add(&self.counters.lost_cap, batch_events(&batch));
        self.lost_batch(batch);
    }

    /// The queue is closed and drained: flush every tally (an open daemon
    /// gap ends now) and end the session. A failure leaves the pins held, so
    /// the next start still reconstructs a gap from the watermark.
    fn finish(
        &self,
        engine: &mut Engine,
        limits: &LedgerLimits,
        began: bool,
        pulse: &mut gaps::Pulse,
    ) {
        // Never began: ending would close the previous session as this one's.
        if !began && engine.begin_session(&self.registry, limits).is_err() {
            tracing::error!("history never started its session; the previous one stays open");
            return;
        }
        let disabling = self.disabling.load(Ordering::Acquire);
        let kind = if disabling {
            SessionEnd::Disabled
        } else {
            SessionEnd::Clean
        };
        self.gap_pending_guards(disabling);
        if let Err(e) = pulse.close(engine, &self.registry, limits, &self.losses, kind) {
            tracing::error!(error = %e, "history shutdown could not record its gaps");
        }
    }

    /// Every prompt still pending becomes one tally (so one gap row, from
    /// the earliest arrival, counting the prompts) and its pin is released
    /// when that row commits, with the session end (#420, W1).
    pub(super) fn gap_pending_guards(&self, disabling: bool) {
        let pending = self.pending.drain();
        if pending.is_empty() {
            return;
        }
        self.with_losses(|losses, registry| {
            let tally = if disabling {
                &mut losses.disabled
            } else {
                &mut losses.write_failed
            };
            for (pin, _arrival) in pending {
                tally.record_pinned(registry, 1, pin, None);
            }
        });
    }

    /// The batch could not be written: count it, give its admission bytes
    /// back, and tally it as `write-failed` under its oldest pin, which holds
    /// the watermark until the tally is a gap row (W1).
    fn lost_batch(&self, batch: PinnedBatch) {
        let lost = batch_events(&batch);
        add(&self.counters.lost_write, lost);
        for item in &batch.items {
            self.refund(&item.event, estimate_bytes(&item.event));
        }
        if let Some(oldest) = self.release_all_but_oldest(batch.pins) {
            self.lose(|l| &mut l.write_failed, lost, Some(oldest));
        }
    }

    /// Shutdown ran out of time: everything still queued is lost.
    fn abandon(&self, batch: PinnedBatch, rx: &Receiver<Message>) {
        let (mut items, mut pins) = (batch.items, batch.pins);
        for (item, pin) in rx.try_iter().flatten() {
            items.push(item);
            pins.push(pin);
        }
        self.lost_batch(PinnedBatch { items, pins });
    }

    /// Releases `pins` but the one that arrived first, which it returns.
    fn release_all_but_oldest(&self, mut pins: Vec<PinId>) -> Option<PinId> {
        let arrival = |p: &PinId| self.registry.arrival_of(p).unwrap_or(i64::MAX);
        let i = (0..pins.len()).min_by_key(|&i| arrival(&pins[i]))?;
        let oldest = pins.swap_remove(i);
        let refs: Vec<&PinId> = pins.iter().collect();
        let _ = self.registry.release_all(&refs);
        Some(oldest)
    }
}

/// A failing writer logs at most once per [`ERROR_LOG_EVERY`].
fn log_rate_limited(last: &mut Option<Instant>, error: &dyn std::fmt::Display, lost: u64) {
    if last.is_none_or(|t| t.elapsed() >= ERROR_LOG_EVERY) {
        *last = Some(Instant::now());
        tracing::error!(%error, lost, "history write failed");
    }
}

fn batch_events(batch: &PinnedBatch) -> u64 {
    batch
        .items
        .iter()
        .map(|i| u64::from(i.event.repeat_count))
        .sum()
}
