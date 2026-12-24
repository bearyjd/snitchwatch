//! Connection history PR 8: retention and eviction (design D5, D6/L1, D7, S4).
//!
//! Three kinds of victim, one deletion path. [`Victims`] says which rows a
//! chunk removes; [`Engine::evict_victims`] removes at most `rows_per_txn` of
//! them, **in one transaction** (S2 keeps it short) that also
//!
//! * deletes every snapshot none of the remaining events refers to (D7,
//!   [`delete_unreferenced`]: one helper, so no victim kind can skip it), and
//! * writes the `evicted` gap row (D6), so a crash leaves both the rows and
//!   no marker, or the marker and no rows, never one without the other.
//!
//! The marker's span is what the chunk can honestly claim. A chunk that took
//! the oldest events (age, or global order) says everything up to the oldest
//! event that is left is gone: `[0, earliest remaining]`, start unknown. A
//! chunk that took one process's events from among others' says only that
//! events of the span between its first and last removed row are gone, since
//! other processes' events inside it remain.

use rusqlite::{params_from_iter, Connection};

use super::expiry_budget::{write_debt, ExpiryBudget};
use super::ledger::{record_eviction, EvictionKind, Gap, GapCause, LedgerLimits};
use super::measure::row_bytes_sql;
use super::snapshots::delete_unreferenced;
use super::writer::{Engine, TxnKind, TxnReport, WriteError};

/// Which rows one eviction chunk removes, oldest `(ts_ms, id)` first.
#[derive(Debug, Clone, Copy)]
pub(super) enum Victims<'a> {
    /// The oldest events of all (tier 3).
    Oldest,
    /// The oldest events of one process (tier 2). A process with no path is
    /// `""`, as admission keys it.
    Process(&'a str),
    /// Events older than the cutoff (tier 1).
    Before(i64),
    /// A confirmed range delete (PR 10b): events with `from <= ts_ms < to`
    /// and `id <= max_id`, the rows the preview counted. Spends no expiry
    /// budget: the user approved exactly this set. `start` is where the
    /// run's first chunk began its marker: later chunks start theirs there
    /// too, so one run leaves one merged marker, not one per chunk.
    Window {
        from: i64,
        to: i64,
        max_id: i64,
        start: Option<i64>,
    },
    /// A confirmed retention reduction (PR 10b): events older than the
    /// cutoff frozen at the preview, `id <= max_id`. Like `Before`, but the
    /// user approved the set, so it spends no expiry budget; the caller
    /// caps a pass at one tenth of the stored rows (`pass_cap`, owner
    /// decision 2026-12-19). `start` is as for `Window`.
    Aged {
        cutoff: i64,
        max_id: i64,
        start: Option<i64>,
    },
}

impl Victims<'_> {
    /// The same victims, their markers starting at `start` (the first
    /// chunk's, see [`Removed::marker_start`]) so that they merge into it.
    pub(super) fn continuing_from(self, start: i64) -> Self {
        match self {
            Victims::Window {
                from, to, max_id, ..
            } => Victims::Window {
                from,
                to,
                max_id,
                start: Some(start),
            },
            Victims::Aged { cutoff, max_id, .. } => Victims::Aged {
                cutoff,
                max_id,
                start: Some(start),
            },
            other => other,
        }
    }
}

/// A row picked for deletion.
struct Picked {
    id: i64,
    ts_ms: i64,
    process: String,
    rule_hash: Option<Vec<u8>>,
    bytes: u64,
    repeat_count: u32,
}

/// What one chunk removed.
#[derive(Debug, Default)]
pub(super) struct Removed {
    pub(super) rows: u64,
    /// Events removed, repeats counted (the preview's unit).
    pub(super) events: u64,
    pub(super) first_ts: i64,
    pub(super) last_ts: i64,
    /// Event bytes per process, by [`row_bytes_sql`].
    pub(super) by_process: Vec<(String, u64)>,
    /// Bytes of the snapshots the chunk left unreferenced and deleted.
    pub(super) snapshot_bytes: u64,
    /// A retained snapshot became exclusive to another process.
    pub(super) snapshot_owner_changed: bool,
    /// `(ts_ms, id)` of the last row removed: where the next chunk of the
    /// same victims may start.
    pub(super) cursor: Option<(i64, i64)>,
    /// Where the chunk's marker starts.
    pub(super) marker_start: i64,
}

impl Removed {
    /// Everything the chunk freed that counts toward its process's share.
    pub(super) fn bytes(&self) -> u64 {
        let events: u64 = self.by_process.iter().map(|(_, b)| b).sum();
        events + self.snapshot_bytes
    }
}

/// The query that picks a chunk of victims. Its parameters are the filter's
/// (none, the process, or the cutoff), then with a `cursor` the `ts_ms` and
/// `id` the previous chunk ended at, then the limit. With a cursor SQLite
/// seeks by timestamp and rowid for ties, and by timestamp for later rows.
pub(super) fn pick_sql(victims: Victims<'_>, cursor: bool) -> String {
    let (filter, args) = match victims {
        Victims::Oldest => ("1", 0),
        Victims::Process(_) => ("coalesce(process_path, '') = ?1", 1),
        Victims::Before(_) => ("ts_ms < ?1", 1),
        Victims::Window { .. } => ("ts_ms >= ?1 AND ts_ms < ?2 AND id <= ?3", 3),
        Victims::Aged { .. } => ("ts_ms < ?1 AND id <= ?2", 2),
    };
    let select = format!(
        "SELECT id, ts_ms, coalesce(process_path, ''), rule_hash, {}, repeat_count FROM events \
         WHERE {filter}",
        row_bytes_sql()
    );
    if cursor {
        // Ties can seek on the rowid suffix of events_ts. Read later
        // timestamps only if the tied rows leave space in the chunk.
        let (ts, id, limit) = (args + 1, args + 2, args + 3);
        format!(
            "WITH tied AS MATERIALIZED (\
                {select} AND ts_ms = ?{ts} AND id > ?{id} ORDER BY ts_ms, id LIMIT ?{limit}\
             ), later AS (\
                {select} AND ts_ms > ?{ts} ORDER BY ts_ms, id \
                LIMIT (?{limit} - (SELECT count(*) FROM tied))\
             ) SELECT * FROM tied UNION ALL SELECT * FROM later ORDER BY ts_ms, id"
        )
    } else {
        let limit = args + 1;
        format!("{select} ORDER BY ts_ms, id LIMIT ?{limit}")
    }
}

fn pick(
    conn: &Connection,
    victims: Victims<'_>,
    n: u64,
    after: Option<(i64, i64)>,
) -> rusqlite::Result<Vec<Picked>> {
    let mut args: Vec<rusqlite::types::Value> = match victims {
        Victims::Oldest => vec![],
        Victims::Process(p) => vec![p.to_string().into()],
        Victims::Before(cutoff) => vec![cutoff.into()],
        Victims::Window {
            from, to, max_id, ..
        } => vec![from.into(), to.into(), max_id.into()],
        Victims::Aged { cutoff, max_id, .. } => vec![cutoff.into(), max_id.into()],
    };
    if let Some((ts, id)) = after {
        args.extend([ts.into(), id.into()]);
    }
    let n = i64::try_from(n).unwrap_or(i64::MAX);
    args.push(n.into());
    conn.prepare(&pick_sql(victims, after.is_some()))?
        .query_map(params_from_iter(args), |r| {
            Ok(Picked {
                id: r.get(0)?,
                ts_ms: r.get(1)?,
                process: r.get(2)?,
                rule_hash: r.get(3)?,
                bytes: u64::try_from(r.get::<_, i64>(4)?).unwrap_or(0),
                repeat_count: r.get(5)?,
            })
        })?
        .collect()
}

/// The marker for a chunk (see the module docs).
fn marker(
    victims: Victims<'_>,
    removed: &Removed,
    earliest_remaining: Option<i64>,
    count: u64,
) -> (Gap, EvictionKind) {
    let (start_ms, end_ms, kind) = match victims {
        // A window may leave rows accepted after its preview inside the span,
        // so it claims no more than a sparse span, as a process does.
        Victims::Process(_) => (removed.first_ts, removed.last_ts, EvictionKind::Process),
        Victims::Window { start, .. } => (
            start.map_or(removed.first_ts, |s| s.min(removed.first_ts)),
            removed.last_ts,
            EvictionKind::Process,
        ),
        // A prefix: everything before the earliest survivor, pre-epoch
        // events (a bad clock) included. A survivor older than what was
        // removed (an event accepted after an aged set was previewed, with
        // the clock stepped back) must not end the span before the removal:
        // that is `Aged` only, the writer's own evictions are as they were.
        Victims::Aged { start, .. } => (
            removed.first_ts.min(0).min(start.unwrap_or(i64::MAX)),
            earliest_remaining.map_or(removed.last_ts, |e| e.max(removed.last_ts)),
            EvictionKind::Prefix,
        ),
        Victims::Oldest | Victims::Before(_) => (
            removed.first_ts.min(0),
            earliest_remaining.unwrap_or(removed.last_ts),
            EvictionKind::Prefix,
        ),
    };
    (
        Gap {
            start_ms,
            end_ms,
            start_exact: false,
            cause: GapCause::Evicted,
            count,
        },
        kind,
    )
}

/// After removing one process's events, look only at snapshots it
/// referenced. An exclusive surviving owner other than that process was
/// sharing the snapshot before the deletion.
fn snapshot_owner_changed(
    conn: &Connection,
    hashes: &[&[u8]],
    process: &str,
) -> rusqlite::Result<bool> {
    if hashes.is_empty() {
        return Ok(false);
    }
    let mut query = conn.prepare(
        "WITH survivor AS ( \
             SELECT coalesce(process_path, '') AS process \
             FROM events WHERE rule_hash = ?1 LIMIT 1 \
         ) \
         SELECT CASE WHEN EXISTS (SELECT 1 FROM rules_seen WHERE rule_hash = ?1) \
             THEN EXISTS ( \
                 SELECT 1 FROM survivor WHERE survivor.process <> ?2 \
                   AND NOT EXISTS ( \
                       SELECT 1 FROM events \
                       WHERE rule_hash = ?1 AND coalesce(process_path, '') <> survivor.process \
                   ) \
             ) ELSE 0 END",
    )?;
    for (index, hash) in hashes.iter().enumerate() {
        if !hashes[..index].contains(hash) && query.query_row((hash, process), |row| row.get(0))? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Deletes `picked`, the snapshots they leave unreferenced, and writes the
/// marker; all on `conn`, so the caller's transaction makes them one.
fn delete_chunk(
    conn: &Connection,
    victims: Victims<'_>,
    picked: &[Picked],
    limits: &LedgerLimits,
) -> rusqlite::Result<Removed> {
    let mut delete = conn.prepare("DELETE FROM events WHERE id = ?1")?;
    let mut removed = Removed::default();
    let mut count = 0;
    for row in picked {
        delete.execute([row.id])?;
        removed.rows += 1;
        count += u64::from(row.repeat_count);
        removed.first_ts = if removed.rows == 1 {
            row.ts_ms
        } else {
            removed.first_ts.min(row.ts_ms)
        };
        removed.last_ts = removed.last_ts.max(row.ts_ms);
        removed.cursor = Some((row.ts_ms, row.id));
        match removed
            .by_process
            .iter_mut()
            .find(|(p, _)| *p == row.process)
        {
            Some((_, bytes)) => *bytes += row.bytes,
            None => removed.by_process.push((row.process.clone(), row.bytes)),
        }
    }
    let hashes: Vec<&[u8]> = picked
        .iter()
        .filter_map(|r| r.rule_hash.as_deref())
        .collect();
    removed.snapshot_bytes = delete_unreferenced(conn, &hashes)?;
    if let Victims::Process(process) = victims {
        removed.snapshot_owner_changed = snapshot_owner_changed(conn, &hashes, process)?;
    }
    removed.events = count;
    if removed.rows > 0 {
        let earliest: Option<i64> =
            conn.query_row("SELECT min(ts_ms) FROM events", [], |r| r.get(0))?;
        let (marker, kind) = marker(victims, &removed, earliest, count);
        removed.marker_start = marker.start_ms;
        record_eviction(conn, &marker, kind, limits)?;
    }
    Ok(removed)
}

impl Engine {
    /// Removes up to `rows_per_txn` of `victims` in one transaction, with
    /// their orphaned snapshots and the `evicted` marker.
    pub(super) fn evict_victims(
        &mut self,
        victims: Victims<'_>,
        limit: u64,
    ) -> Result<(TxnReport, Removed), WriteError> {
        self.evict_victims_after(victims, limit, None)
    }

    /// [`evict_victims`](Self::evict_victims) for the victims after `after`,
    /// the `(ts_ms, id)` the previous chunk of the same victims ended at.
    pub(super) fn evict_victims_after(
        &mut self,
        victims: Victims<'_>,
        limit: u64,
        after: Option<(i64, i64)>,
    ) -> Result<(TxnReport, Removed), WriteError> {
        let n = limit.min(self.budget().rows_per_txn);
        let limits = LedgerLimits::from_budget(self.budget());
        let mut removed = Removed::default();
        // Tier 1 spends the expiry budget in the transaction that deletes.
        let (now_ms, spends) = (self.expiry.now_ms(), matches!(victims, Victims::Before(_)));
        let base = self.expiry.debt_at(now_ms);
        let mut debt = None;
        let report = self.transact(TxnKind::Evict, |conn| {
            let picked = pick(conn, victims, n, after)?;
            removed = delete_chunk(conn, victims, &picked, &limits)?;
            if spends && removed.rows > 0 {
                let after = ExpiryBudget::debt_after(base, removed.rows);
                write_debt(conn, after)?;
                debt = Some(after);
            }
            Ok(removed.rows)
        })?;
        if let Some(debt) = debt {
            self.expiry.settle(debt, now_ms);
        }
        self.note_released(&removed);
        self.tally.removed(&removed.by_process);
        Ok((report, removed))
    }

    /// How many rows one confirmed age reduction may remove: the writer's
    /// own one-tenth pass cap (owner decision 2026-12-19: a confirmed
    /// reduction obeys it too, and previewing the same days again continues).
    pub(super) fn aged_pass_cap(&self) -> Result<u64, WriteError> {
        let total: i64 = self
            .connection()
            .query_row("SELECT count(*) FROM events", [], |r| r.get(0))?;
        Ok(pass_cap(total.max(0) as u64, self.budget().rows_per_txn))
    }

    /// Whether any of `victims` is left (a confirmed scoped removal that ran
    /// out of time asks, so that it does not call a finished job partial).
    pub(super) fn victims_left(&self, victims: Victims<'_>) -> Result<bool, WriteError> {
        Ok(!pick(self.connection(), victims, 1, None)?.is_empty())
    }

    /// One chunk of the oldest events of all (tier 3).
    pub fn evict_chunk(&mut self) -> Result<TxnReport, WriteError> {
        self.evict_victims(Victims::Oldest, u64::MAX)
            .map(|(report, _)| report)
    }
}

/// Milliseconds in a day.
const DAY_MS: i64 = 86_400_000;
/// An expiry pass removes at most this share of the events (one in ten),
/// whatever the clock says (owner decision 2026-11-24, item 4): a wall clock
/// stepped far forward cannot erase history in one pass.
const PASS_DIVISOR: u64 = 10;

/// Rows one pass may remove from a store of `events` rows: one tenth, and
/// at least one chunk when the whole store fits in one.
pub(super) fn pass_cap(events: u64, chunk_rows: u64) -> u64 {
    let floor = if events <= chunk_rows { chunk_rows } else { 0 };
    (events / PASS_DIVISOR).max(floor)
}

/// Most processes the released-bytes log keeps: admission's ledger holds no
/// more.
const MAX_RELEASED: usize = super::admission::MAX_BUCKETS;

/// What one age-expiry pass did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Expiry {
    pub removed: u64,
    /// The pass was skipped because the wall clock had jumped.
    pub skipped_for_jump: bool,
    /// The pass gave way before it was done: shutdown or its time limit.
    pub stopped: bool,
}

impl Engine {
    /// Sets the age limit, in days.
    pub fn set_retention_days(&mut self, days: u16) {
        self.retention_days = days;
    }

    fn note_released(&mut self, removed: &Removed) {
        for (process, bytes) in &removed.by_process {
            if self.released.len() >= MAX_RELEASED && !self.released.contains_key(process) {
                continue;
            }
            *self.released.entry(process.clone()).or_insert(0) += bytes;
        }
    }

    /// The event bytes eviction removed per process since the last call.
    pub fn take_released(&mut self) -> Vec<(String, u64)> {
        std::mem::take(&mut self.released).into_iter().collect()
    }

    /// One age-expiry pass at wall time `now_ms` (tier 1): removes events
    /// older than the retention limit, at most a tenth of the events, in
    /// `rows_per_txn` chunks. Skipped while the clock is known to have
    /// jumped (`clock_jumped`).
    #[cfg(test)]
    pub(super) fn expire_aged(
        &mut self,
        now_ms: i64,
        clock_jumped: bool,
    ) -> Result<Expiry, WriteError> {
        self.expire_aged_until(now_ms, clock_jumped, &mut || false)
    }

    /// [`expire_aged`](Self::expire_aged), asking `stop` before each chunk and
    /// giving way (the next pass carries on) when it says so, vacuuming included.
    pub(super) fn expire_aged_until(
        &mut self,
        now_ms: i64,
        clock_jumped: bool,
        stop: &mut dyn FnMut() -> bool,
    ) -> Result<Expiry, WriteError> {
        if clock_jumped {
            return Ok(Expiry {
                skipped_for_jump: true,
                ..Expiry::default()
            });
        }
        let age = i64::from(self.retention_days).saturating_mul(DAY_MS);
        let cutoff = now_ms.saturating_sub(age);
        let total: i64 = self
            .connection()
            .query_row("SELECT count(*) FROM events", [], |r| r.get(0))?;
        let events = total.max(0) as u64;
        let chunk = self.budget().rows_per_txn;
        let now = self.expiry.now_ms();
        let cap = pass_cap(events, chunk).min(self.expiry.allowance(
            now,
            events,
            chunk,
            self.retention_days,
        ));
        let mut removed = 0;
        let mut stopped = false;
        while removed < cap {
            if stop() {
                stopped = true;
                break;
            }
            let (_, chunk) = self.evict_victims(Victims::Before(cutoff), cap - removed)?;
            if chunk.rows == 0 {
                break;
            }
            removed += chunk.rows;
        }
        // Whatever the pass freed, or an earlier one left, goes back to the
        // filesystem, a step at a time, giving way as the chunks did.
        stopped |= self.vacuum_all_until(stop)?;
        Ok(Expiry {
            removed,
            stopped,
            ..Expiry::default()
        })
    }
}

/// The pause after eviction could not make room (D5): recording stops for
/// `delay`, which doubles on each failed attempt up to `max` and starts over
/// after a success.
#[derive(Debug, Clone, Copy)]
pub(super) struct Pause {
    min: std::time::Duration,
    max: std::time::Duration,
    next: std::time::Duration,
    until: Option<std::time::Instant>,
}

impl Pause {
    pub(super) fn new(min: std::time::Duration, max: std::time::Duration) -> Self {
        Self {
            min,
            max,
            next: min,
            until: None,
        }
    }

    /// Whether recording is paused at `now`.
    pub(super) fn active(&self, now: std::time::Instant) -> bool {
        self.until.is_some_and(|until| now < until)
    }

    /// An attempt failed at `now`: pause for the next delay, which is
    /// returned.
    pub(super) fn enter(&mut self, now: std::time::Instant) -> std::time::Duration {
        let delay = self.next;
        self.until = Some(now + delay);
        self.next = delay.saturating_mul(2).min(self.max);
        delay
    }

    /// A batch was written: the next failure starts from the minimum again.
    /// Whether recording had been paused.
    pub(super) fn reset(&mut self) -> bool {
        let was = self.until.is_some();
        self.next = self.min;
        self.until = None;
        was
    }
}

/// When the writer next runs an age-expiry pass: every `every` after the
/// start (a clock that jumped is given a heartbeat to be noticed first).
#[derive(Debug, Clone, Copy)]
pub(super) struct Schedule {
    every: std::time::Duration,
    last: std::time::Instant,
}

impl Schedule {
    pub(super) fn new(every: std::time::Duration, start: std::time::Instant) -> Self {
        Self { every, last: start }
    }

    /// Whether a pass is due at `now`; asking again starts the next period.
    pub(super) fn due(&mut self, now: std::time::Instant) -> bool {
        let due = now.saturating_duration_since(self.last) >= self.every;
        if due {
            self.last = now;
        }
        due
    }

    /// How long until the next pass is due.
    pub(super) fn remaining(&self) -> std::time::Duration {
        self.every.saturating_sub(self.last.elapsed())
    }
}
