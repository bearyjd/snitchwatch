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
    scan_events_in, Leftover, Preview, PreviewSession, ScanError, Token, TokenId, TokenScope,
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
        self.preview_scoped(|_| Ok(TokenScope::Range { from_ms, to_ms }))
    }

    /// Counts the events a retention of `days` would evict: those older than
    /// `days`, as of now. The cutoff is fixed in the token.
    ///
    /// `days` equal to the current limit is a reduction only while events
    /// older than it are stored: it is how a reduction that stopped partway
    /// (its limit is already saved) is continued.
    pub fn preview_retention(&self, days: u16) -> Result<Preview, Refused> {
        self.preview_scoped(|prior| {
            if !settings::RETENTION_DAYS.contains(&days) || days > prior.retention_days {
                return Err(Refused::Unavailable(format!(
                    "{days} days is not a reduction of {} days",
                    prior.retention_days
                )));
            }
            Ok(TokenScope::Retention {
                cutoff_ms: now_ms().saturating_sub(i64::from(days) * DAY_MS),
                prior_days: prior.retention_days,
                days,
            })
        })
    }

    fn preview_scoped(
        &self,
        scope: impl FnOnce(&Settings) -> Result<TokenScope, Refused>,
    ) -> Result<Preview, Refused> {
        self.check_open()?;
        let gate = &self.gate;
        let location = &gate.owned_location()?;
        let prior = enabled_settings(location)?;
        let scope = scope(&prior)?;
        let ticket = gate.0.registry.try_acquire().map_err(|e| match e {
            NotAdmitted::Busy => Refused::Busy,
            NotAdmitted::ControlOperation => Refused::InProgress,
        })?;
        let generation = gate.0.generation.current();
        let scan = gate.scan_file_in(&ticket, &location.db_path(), scope.filter())?;
        // Confirming would stop recording, advance the generation (every
        // other preview token dies) and write a gap, to remove nothing.
        if matches!(scope, TokenScope::Range { .. }) && scan.checksum.repeat_sum <= 0 {
            return Err(Refused::Unavailable(
                "no events are stored in that range".into(),
            ));
        }
        if let TokenScope::Retention {
            days, prior_days, ..
        } = scope
        {
            if days == prior_days && scan.checksum.repeat_sum <= 0 {
                return Err(Refused::Unavailable(format!(
                    "{days} days is not a reduction of {prior_days} days, \
                     and nothing older is stored"
                )));
            }
        }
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
            leftover: false,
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

/// What the work did before it stopped.
struct Work {
    events: u64,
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
                #[cfg(test)]
                if super::control_files::take_fault(super::control_files::Fault::SettingsSave) {
                    return Err(Refused::Settings("an injected failure".into()));
                }
                settings::save(location, &next).map_err(|e| Refused::Settings(e.to_string()))?;
                changed = Some(prior.clone());
                current = next;
                observe(ScopedStep::SettingsSaved);
            }
            self.engine_for(location, &current)
        })();
        let mut engine = match started {
            Ok(engine) => engine,
            // Nothing was removed: put everything back.
            Err(refused) => return Err(self.undo(location, changed, was_recording, refused)),
        };
        // The limit covers the chunks and the vacuum after them: the whole
        // time nothing is recorded and no reader is admitted.
        let (limit, started) = (self.0.limits.removal, Instant::now());
        let work = evict(&mut engine, token, (started, limit), observe);
        if work.events == 0 {
            if let Some(reason) = work.stopped {
                drop(engine);
                // Not `Files`: nothing about the files is wrong, the first
                // chunk of the set did not commit and nothing was removed.
                let refused = Refused::Unavailable(format!(
                    "the first chunk failed and nothing was removed: {reason}"
                ));
                return Err(self.undo(location, changed, was_recording, refused));
            }
        }
        // Pages not returned in time are returned by the resumed writer.
        if let Err(error) = engine.vacuum_all_until(&mut || started.elapsed() >= limit) {
            tracing::warn!(%error, "freed history pages could not be returned");
        }
        drop(engine);
        observe(ScopedStep::Evicted);
        let resumed = if was_recording {
            self.record_again(location, &current)
        } else {
            Ok(())
        };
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

    /// With the writer stopped: no journal beside the store, and the rows the
    /// preview counted are still the rows in its set.
    fn check_unchanged(&self, location: &Location, token: &Token) -> Result<(), Refused> {
        let dir = StoreDir::open(location.dir(), super::open::effective_uid()).map_err(files)?;
        dir.check_removable().map_err(files)?;
        let mut conn = crate::sqlite_file::open_owner_only_readonly(&location.db_path())
            .map_err(|e| Refused::Files(e.to_string()))?;
        let scan = scan_events_in(
            &mut conn,
            Some(token.max_id),
            token.scope.filter(),
            Arc::new(|| false),
            None,
        )
        .map_err(|e| match e {
            ScanError::Cancelled => Refused::Busy,
            ScanError::Failed(reason) => Refused::Unavailable(reason),
        })?;
        if scan.checksum == token.checksum {
            Ok(())
        } else {
            Err(Refused::Changed)
        }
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
                events: 0,
                stopped: Some("not a scoped token".into()),
            };
        }
    };
    let mut work = Work {
        events: 0,
        stopped: None,
    };
    let mut chunks = 0;
    loop {
        #[cfg(test)]
        if chunks == 0 && super::control_files::take_fault(super::control_files::Fault::FirstChunk)
        {
            work.stopped = Some("an injected failure".into());
            return work;
        }
        match engine.evict_victims(victims, u64::MAX) {
            Ok((_, removed)) if removed.rows == 0 => return work,
            Ok((_, removed)) => {
                work.events += removed.events;
                // One run, one marker: the next chunks merge into this one.
                victims = victims.continuing_from(removed.marker_start);
                chunks += 1;
                observe(ScopedStep::Chunk(chunks));
            }
            Err(error) => {
                work.stopped = Some(error.to_string());
                return work;
            }
        }
        if started.elapsed() >= limit {
            if engine.victims_left(victims).unwrap_or(true) {
                work.stopped = Some("the time limit for one removal was spent".into());
            }
            return work;
        }
    }
}
