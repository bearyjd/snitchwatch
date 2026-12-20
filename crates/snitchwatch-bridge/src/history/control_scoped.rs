//! PR 10b: range delete and retention reduction, each **preview, then
//! confirm with a token**. Both remove in place, in chunks, with the writer
//! stopped: every chunk is one transaction that deletes its rows, the
//! snapshots nothing references any more, and writes the `evicted` marker
//! (`Engine::evict_victims_after`), so a crash leaves whole chunks.
//!
//! The order is the gate's (see [`super::control`]): readers quiesced (fail
//! closed), generation advanced, writer stopped, **then** everything is
//! checked again with nothing writing (the set the preview counted is still
//! the set), and only then is anything removed. A retention reduction saves
//! its new limit before the first chunk: a crash or a failed chunk leaves
//! "reduced retention, partly evicted", which the writer's own age expiry
//! finishes, never "rows gone, old limit".
//!
//! Rows accepted after the preview have ids above the token's maximum and
//! are outside the set: they are kept.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::budget::Budget;
use super::control::{ControlGate, Refused};
use super::control_files::{FilesError, StoreDir};
use super::control_preview::{
    scan_events_in, sql, Leftover, Preview, PreviewSession, ScanError, Token, TokenId, TokenScope,
};
use super::control_wire::now_ms;
use super::reader_registry::NotAdmitted;
use super::retention::Victims;
use super::writer::Engine;
use super::{load_state_read_only, open_store, settings, Location, Settings, State};

const DAY_MS: i64 = 86_400_000;

/// Where a scoped removal has got to; reported after each step so a test can
/// kill the process at exactly that point. Production passes a no-op.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScopedStep {
    /// The writer is stopped; nothing has been checked or changed.
    Begin,
    /// Retention only: the new limit is on disk, no row removed yet.
    SettingsSaved,
    /// The n-th chunk committed.
    Chunk(u32),
    /// Every chunk is done; the store is closed.
    Evicted,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Range,
    Retention,
}

fn files(error: FilesError) -> Refused {
    Refused::Files(error.to_string())
}

impl PreviewSession {
    /// Counts what a range delete of `from_ms <= ts_ms < to_ms` would remove.
    pub fn preview_range(&self, from_ms: i64, to_ms: i64) -> Result<Preview, Refused> {
        if from_ms >= to_ms {
            return Err(Refused::Unavailable("the range is empty".into()));
        }
        self.preview_scoped(|_, _| Ok((TokenScope::Range { from_ms, to_ms }, None)))
    }

    /// Counts the events a retention of `days` would evict: those older than
    /// `days`, as of now. The cutoff is fixed in the token.
    ///
    /// `days` equal to the current limit is previewed only to continue a
    /// reduction that stopped partway **in this process** (its limit is
    /// already saved), with the cutoff that reduction froze. A day count that
    /// is no reduction and no continuation reads the wall clock for nothing
    /// but to name what it is about to remove, so it is refused: a clock
    /// that stepped forward must not make "keep 30 days" erase history.
    pub fn preview_retention(&self, days: u16) -> Result<Preview, Refused> {
        let partial = &self.gate.0.partial_reduction;
        self.preview_scoped(|prior, generation| {
            let not_a_reduction = || {
                Refused::Unavailable(format!(
                    "{days} days is not a reduction of {} days",
                    prior.retention_days
                ))
            };
            if !settings::RETENTION_DAYS.contains(&days) || days > prior.retention_days {
                return Err(not_a_reduction());
            }
            let (cutoff_ms, upto) = if days == prior.retention_days {
                // Only as of the generation the stopped run left: any clear,
                // delete, disable, enable or other removal since has ended it,
                // and its cutoff must not name what is stored now. The set
                // stays the one the first preview counted: rows accepted
                // since are above its newest id and are kept.
                match *partial.lock().unwrap_or_else(|e| e.into_inner()) {
                    Some((saved, cutoff, max_id, stopped_at))
                        if saved == days && stopped_at == generation =>
                    {
                        (cutoff, Some(max_id))
                    }
                    _ => return Err(not_a_reduction()),
                }
            } else {
                // A cutoff read from a wall clock that has stepped since the
                // bridge started would call everything old: refuse it.
                self.gate.0.clock.check(now_ms())?;
                (now_ms().saturating_sub(i64::from(days) * DAY_MS), None)
            };
            let scope = TokenScope::Retention {
                cutoff_ms,
                prior_days: prior.retention_days,
                days,
            };
            Ok((scope, upto))
        })
    }

    fn preview_scoped(
        &self,
        scope: impl FnOnce(&Settings, u64) -> Result<(TokenScope, Option<i64>), Refused>,
    ) -> Result<Preview, Refused> {
        self.check_open()?;
        let gate = &self.gate;
        let location = &gate.owned_location()?;
        // Everything this preview reads (the settings, a stopped run's
        // cutoff) is as of this generation, and so is its token.
        let generation = gate.0.generation.current();
        let prior = enabled_settings(location)?;
        let (scope, upto) = scope(&prior, generation)?;
        #[cfg(test)]
        if super::control_files::take_fault(super::control_files::Fault::AdvanceBeforeTicket) {
            let _ = gate.0.generation.advance_for_test();
        }
        let ticket = gate.0.registry.try_acquire().map_err(|e| match e {
            NotAdmitted::Busy => Refused::Busy,
            NotAdmitted::ControlOperation => Refused::InProgress,
        })?;
        // A clear, delete or removal that closed the store since the read
        // above has changed what it saw: preview again.
        if gate.0.generation.current() != generation {
            return Err(Refused::Changed);
        }
        let scan = gate.scan_file_in(&ticket, &location.db_path(), scope.filter(), upto)?;
        // Confirming would stop recording, advance the generation (every
        // other preview token dies) and write a gap, to remove nothing.
        if let TokenScope::Range { from_ms, to_ms } = scope {
            if scan.checksum.rows <= 0 {
                return Err(Refused::Unavailable(
                    "no events are stored in that range".into(),
                ));
            }
            let conn = crate::sqlite_file::open_owner_only_readonly(&location.db_path())
                .map_err(|e| Refused::Unavailable(e.to_string()))?;
            conn.busy_timeout(Duration::from_millis(20))
                .map_err(|e| Refused::from(sql(e)))?;
            let cancel = ticket.cancel_token();
            cancel.attach(conn.get_interrupt_handle());
            if cancel.is_cancelled() {
                return Err(Refused::from(ScanError::Cancelled));
            }
            require_range_survivor(&conn, from_ms, to_ms, scan.max_id)?;
        }
        if let TokenScope::Retention {
            cutoff_ms,
            days,
            prior_days,
        } = scope
        {
            if days == prior_days && scan.checksum.rows <= 0 {
                // Nothing is left of the partial run: it is over.
                *gate
                    .0
                    .partial_reduction
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                return Err(Refused::Unavailable(format!(
                    "{days} days is not a reduction of {prior_days} days, \
                     and nothing older is stored"
                )));
            }
            // Nothing counted (an empty store, a cleared one): there is
            // nothing to empty, and saving the lower limit is all a confirm
            // does. Refused only when rows would go and none would stay.
            if scan.checksum.rows > 0 && !survivor_after(location, cutoff_ms)? {
                // Every stored event is older than the cutoff: either the
                // history is idle, or the wall clock is far ahead. Either way
                // the confirms would empty the store (a small one in one pass,
                // a larger one in a few), which is what clearing is for, with
                // its own preview.
                return Err(Refused::Unavailable(format!(
                    "{days} days would remove every stored event; \
                     clear the history to do that"
                )));
            }
        }
        let leftover = StoreDir::open(location.dir(), super::open::effective_uid())
            .and_then(|dir| dir.has_leftover())
            .unwrap_or(true);
        let token = self.issue_token(Token {
            scope,
            generation,
            max_id: scan.max_id,
            checksum: scan.checksum,
            leftover: Leftover::Absent,
        })?;
        Ok(Preview {
            count: u64::try_from(scan.checksum.repeat_sum).unwrap_or(0),
            from_ms: scan.from_ms,
            to_ms: scan.to_ms,
            approx_bytes: scan.bytes,
            leftover,
            token,
        })
    }

    /// Removes the events a range preview counted; returns how many.
    pub fn delete_range(&self, token: TokenId) -> Result<u64, Refused> {
        self.scoped(token, Kind::Range, &|_| {})
    }

    /// Lowers the retention to what a retention preview said and removes the
    /// events it counted; returns how many.
    pub fn reduce_retention(&self, token: TokenId) -> Result<u64, Refused> {
        self.scoped(token, Kind::Retention, &|_| {})
    }

    /// [`delete_range`](Self::delete_range) reporting each step.
    #[cfg(test)]
    pub(super) fn delete_range_observed(
        &self,
        token: TokenId,
        observe: &dyn Fn(ScopedStep),
    ) -> Result<u64, Refused> {
        self.scoped(token, Kind::Range, observe)
    }

    /// [`reduce_retention`](Self::reduce_retention) reporting each step.
    #[cfg(test)]
    pub(super) fn reduce_retention_observed(
        &self,
        token: TokenId,
        observe: &dyn Fn(ScopedStep),
    ) -> Result<u64, Refused> {
        self.scoped(token, Kind::Retention, observe)
    }

    fn scoped(
        &self,
        id: TokenId,
        kind: Kind,
        observe: &dyn Fn(ScopedStep),
    ) -> Result<u64, Refused> {
        self.check_open()?;
        let gate = &self.gate;
        let _op = gate.begin()?;
        let location = gate.owned_location()?;
        let token = self.take_token(id)?;
        // A token is authority for its own operation only.
        match (kind, token.scope) {
            (Kind::Range, TokenScope::Range { .. })
            | (Kind::Retention, TokenScope::Retention { .. }) => {}
            _ => return Err(Refused::StaleToken),
        }
        let guard = gate.quiesce()?;
        gate.check_owner()?;
        let prior = enabled_settings(&location)?;
        if let TokenScope::Retention { prior_days, .. } = token.scope {
            if prior.retention_days != prior_days {
                return Err(Refused::Changed);
            }
        }
        // What an earlier removal left (a tombstone, a staged store) holds
        // copies of rows: finished first, as the clear and delete do, so
        // that "removed" is true of every file. Nothing is closed yet, so a
        // failure changes nothing.
        StoreDir::open(location.dir(), super::open::effective_uid())
            .and_then(|dir| dir.finish_leftover())
            .map_err(files)?;
        let capture = gate.0.slot.get();
        gate.close(&guard, capture.as_ref())?;
        gate.0.slot.set(None);
        if let Some(capture) = &capture {
            // Disabled, not clean: the window in which nothing is recorded
            // must read as a gap, and the prompts pending are covered by one.
            capture.quiesce_writer(true);
        }
        observe(ScopedStep::Begin);
        let outcome = gate.remove_scoped(&location, &token, prior, capture.is_some(), observe);
        drop(guard);
        outcome
    }
}

/// The settings, only while history is on: a scoped removal runs a writable
/// engine on the store, which history being off does not allow.
fn enabled_settings(location: &Location) -> Result<Settings, Refused> {
    match load_state_read_only(location) {
        State::Enabled(settings) => Ok(settings),
        State::Off => Err(Refused::Unavailable("history is off".into())),
        State::Unavailable(reason) => Err(Refused::Unavailable(reason.to_string())),
    }
}

/// Whether an event at or after `cutoff_ms` is stored.
pub(super) fn survivor_after(location: &Location, cutoff_ms: i64) -> Result<bool, Refused> {
    let conn = crate::sqlite_file::open_owner_only_readonly(&location.db_path())
        .map_err(|e| Refused::Unavailable(e.to_string()))?;
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM events WHERE ts_ms >= ?1)",
        [cutoff_ms],
        |r| r.get(0),
    )
    // A writer holding the lock is `busy` (try again), not a broken store.
    .map_err(|e| Refused::from(sql(e)))
}

/// Keep whole-store removal behind Clear. Each predicate can seek its own
/// index, and rows newer than the token ceiling survive even inside the window.
fn require_range_survivor(
    conn: &rusqlite::Connection,
    from_ms: i64,
    to_ms: i64,
    max_id: i64,
) -> Result<(), Refused> {
    let survives = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE ts_ms < ?1)
                 OR EXISTS (SELECT 1 FROM events WHERE ts_ms >= ?2)
                 OR EXISTS (SELECT 1 FROM events WHERE id > ?3)",
            [from_ms, to_ms, max_id],
            |row| row.get(0),
        )
        .map_err(|e| Refused::from(sql(e)))?;
    if survives {
        Ok(())
    } else {
        Err(Refused::Unavailable(
            "that range would remove every stored event; clear the history to do that".into(),
        ))
    }
}

/// What the work did before it stopped.
struct Work {
    /// Chunks that committed.
    chunks: u32,
    events: u64,
    /// Rows those chunks removed.
    rows: u64,
    /// Why it stopped short, if it did.
    stopped: Option<String>,
}

impl ControlGate {
    /// With the writer stopped: check again, remove, resume.
    fn remove_scoped(
        &self,
        location: &Location,
        token: &Token,
        prior: Settings,
        was_recording: bool,
        observe: &dyn Fn(ScopedStep),
    ) -> Result<u64, Refused> {
        let mut changed = None;
        let mut current = prior.clone();
        let started = (|| {
            self.check_unchanged(location, token)?;
            if let TokenScope::Retention { days, .. } = token.scope {
                let next = Settings {
                    retention_days: days,
                    ..prior.clone()
                };
                // Before the save: it can fail after its rename took effect,
                // and then the prior settings must be written back.
                changed = Some(prior.clone());
                #[cfg(test)]
                if super::control_files::take_fault(super::control_files::Fault::SettingsSave) {
                    // A save that wrote the file and then failed (its
                    // directory sync).
                    let _ = settings::save(location, &next);
                    return Err(Refused::Settings("an injected failure".into()));
                }
                settings::save(location, &next).map_err(|e| Refused::Settings(e.to_string()))?;
                current = next;
                observe(ScopedStep::SettingsSaved);
            }
            self.engine_for(location, &current)
        })();
        let mut engine = match started {
            Ok(engine) => engine,
            // Nothing was removed: put everything back.
            Err(refused) => {
                self.keep_partial_reduction(token);
                return Err(self.undo(location, changed, was_recording, refused));
            }
        };
        // The limit covers the chunks and the vacuum after them: the whole
        // time nothing is recorded and no reader is admitted.
        let (limit, started) = (self.0.limits.removal, Instant::now());
        let work = evict(&mut engine, token, (started, limit), observe);
        if work.chunks == 0 {
            if let Some(reason) = work.stopped {
                drop(engine);
                // Not `Files`: nothing about the files is wrong, the first
                // chunk of the set did not commit and nothing was removed.
                let refused = Refused::Unavailable(format!(
                    "the first chunk failed and nothing was removed: {reason}"
                ));
                self.keep_partial_reduction(token);
                return Err(self.undo(location, changed, was_recording, refused));
            }
        }
        if let TokenScope::Retention {
            days, cutoff_ms, ..
        } = token.scope
        {
            // A run that stopped short may be continued by previewing the
            // same days again, with this cutoff; a finished one may not.
            *self
                .0
                .partial_reduction
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = work
                .stopped
                .is_some()
                .then(|| (days, cutoff_ms, token.max_id, self.0.generation.current()));
        }
        // Pages not returned in time are returned by the resumed writer.
        if let Err(error) = engine.vacuum_all_until(&mut || started.elapsed() >= limit) {
            tracing::warn!(%error, "freed history pages could not be returned");
        }
        drop(engine);
        observe(ScopedStep::Evicted);
        // History is on (`enabled_settings`), so recording is started even
        // when the slot was empty: an earlier removal that could not resume
        // must not stay unresumed after this one.
        let resumed = self.record_again(location, &current);
        let events = work.events;
        match (work.stopped, resumed) {
            (None, Ok(())) => Ok(events),
            (None, Err(reason)) => Err(Refused::RemovedNotResumed { events, reason }),
            (Some(reason), Ok(())) => Err(Refused::PartiallyRemoved { events, reason }),
            // The wire has no outcome for "partly removed and not resumed":
            // it reads as RemovedNotResumed, and a preview shows what is left.
            (Some(stopped), Err(reason)) => Err(Refused::RemovedNotResumed {
                events,
                reason: format!("{reason}; the work had also stopped early: {stopped}"),
            }),
        }
    }

    /// A refusal after the store was closed removed nothing, so a reduction
    /// that was stopped partway (as of the generation this token was issued
    /// at) is still the stopped one: stamp it with the generation the close
    /// left, or its next preview would be refused until restart. One that
    /// another removal had already ended stays ended.
    fn keep_partial_reduction(&self, token: &Token) {
        let mut partial = self
            .0
            .partial_reduction
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, _, stamped)) = partial.as_mut() {
            if *stamped == token.generation {
                *stamped = self.0.generation.current();
            }
        }
    }

    /// With the writer stopped: no journal beside the store, and the rows the
    /// preview counted are still the rows in its set.
    fn check_unchanged(&self, location: &Location, token: &Token) -> Result<(), Refused> {
        let dir = StoreDir::open(location.dir(), super::open::effective_uid()).map_err(files)?;
        dir.check_removable().map_err(files)?;
        let mut conn = crate::sqlite_file::open_owner_only_readonly(&location.db_path())
            .map_err(|e| Refused::Files(e.to_string()))?;
        // The writer is stopped and no reader is admitted: the time this
        // takes is time in which nothing is recorded, so it has a limit.
        let deadline = Instant::now() + self.0.limits.recheck;
        let scan = scan_events_in(
            &mut conn,
            Some(token.max_id),
            token.scope.filter(),
            Arc::new(move || Instant::now() >= deadline),
            None,
        )
        .map_err(|e| match e {
            // The limit ran out with the writer stopped and nothing removed.
            // Not `busy`: a retry costs the other sessions their tokens and
            // writes another gap, and a store this size never rechecks in time.
            ScanError::Cancelled => Refused::Unavailable(
                "the stored events are too many to check again in time; \
                 nothing was removed. Clear the history instead"
                    .into(),
            ),
            other => Refused::from(other),
        })?;
        // Ids are reused (no AUTOINCREMENT): if the newest row at the preview
        // is gone, a new row may carry an id the checksum already counted.
        let newest: i64 = conn
            .query_row("SELECT COALESCE(MAX(id), 0) FROM events", [], |r| r.get(0))
            .map_err(|e| Refused::from(sql(e)))?;
        if newest < token.max_id {
            return Err(Refused::Changed);
        }
        if scan.checksum != token.checksum {
            return Err(Refused::Changed);
        }
        // A survivor from preview may have expired before the writer stopped.
        if let TokenScope::Range { from_ms, to_ms } = token.scope {
            require_range_survivor(&conn, from_ms, to_ms, token.max_id)?;
        }
        // The preview refused a reduction that would leave nothing; the
        // survivors it saw may have gone since (the writer's own expiry, a
        // delete), and the confirm would then do what clearing is for.
        if let TokenScope::Retention {
            cutoff_ms, days, ..
        } = token.scope
        {
            if scan.checksum.rows > 0 && !survivor_after(location, cutoff_ms)? {
                return Err(Refused::Unavailable(format!(
                    "{days} days would remove every stored event; \
                     clear the history to do that"
                )));
            }
        }
        Ok(())
    }

    fn engine_for(&self, location: &Location, settings: &Settings) -> Result<Engine, Refused> {
        let budget = Budget::new(u64::from(settings.budget_mib) * 1024 * 1024)
            .map_err(|e| Refused::Unavailable(e.to_string()))?;
        let store = open_store(location).map_err(|e| Refused::Unavailable(e.to_string()))?;
        Engine::new(store, location, budget).map_err(|e| Refused::Unavailable(e.to_string()))
    }
}

/// Removes the token's set chunk by chunk until nothing is left, the time
/// limit is spent (at least one chunk always runs), or a chunk fails.
fn evict(
    engine: &mut Engine,
    token: &Token,
    (started, limit): (Instant, Duration),
    observe: &dyn Fn(ScopedStep),
) -> Work {
    let max_id = token.max_id;
    let mut victims = match token.scope {
        TokenScope::Range { from_ms, to_ms } => Victims::Window {
            from: from_ms,
            to: to_ms,
            max_id,
            start: None,
        },
        TokenScope::Retention { cutoff_ms, .. } => Victims::Aged {
            cutoff: cutoff_ms,
            max_id,
            start: None,
        },
        TokenScope::All => {
            return Work {
                chunks: 0,
                events: 0,
                rows: 0,
                stopped: Some("not a scoped token".into()),
            };
        }
    };
    // A confirmed reduction, like the writer's age expiry, removes at most
    // one tenth of the stored rows in a pass (owner decision 2026-12-19); a
    // range names its own bounds and has no cap.
    let cap = match victims {
        Victims::Aged { .. } => match engine.aged_pass_cap() {
            Ok(cap) => cap,
            Err(error) => {
                return Work {
                    chunks: 0,
                    events: 0,
                    rows: 0,
                    stopped: Some(error.to_string()),
                };
            }
        },
        _ => u64::MAX,
    };
    let mut work = Work {
        chunks: 0,
        events: 0,
        rows: 0,
        stopped: None,
    };
    loop {
        #[cfg(test)]
        if work.chunks == 0
            && super::control_files::take_fault(super::control_files::Fault::FirstChunk)
        {
            work.stopped = Some("an injected failure".into());
            return work;
        }
        match engine.evict_victims(victims, cap - work.rows) {
            Ok((_, removed)) if removed.rows == 0 => return work,
            Ok((_, removed)) => {
                work.events += removed.events;
                work.rows += removed.rows;
                // One run, one marker: the next chunks merge into this one.
                victims = victims.continuing_from(removed.marker_start);
                work.chunks += 1;
                observe(ScopedStep::Chunk(work.chunks));
            }
            Err(error) => {
                work.stopped = Some(error.to_string());
                return work;
            }
        }
        let capped = work.rows >= cap;
        if capped || started.elapsed() >= limit {
            if engine.victims_left(victims).unwrap_or(true) {
                work.stopped = Some(if capped {
                    "one pass removes at most a tenth of the stored events".into()
                } else {
                    "the time limit for one removal was spent".into()
                });
            }
            return work;
        }
    }
}
