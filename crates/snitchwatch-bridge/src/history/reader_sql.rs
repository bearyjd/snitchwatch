//! The reader's statements and the controls that keep each one short.
//!
//! Every statement runs in autocommit and is finished (reset) before the
//! next, so **no read lock is held between statements** and the writer can
//! commit (journal mode DELETE: a reader's SHARED lock blocks the writer's
//! EXCLUSIVE one, and the writer gives up after 250 ms). A progress handler
//! interrupts a statement at the statement budget, at the query deadline, or
//! on cancel; rows already read are kept.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::types::ValueRef;
use rusqlite::{Connection, ErrorCode, Row};

use super::ledger::{Gap, GapCause};
use super::reader::{EventView, Limits};
use super::reader_filter::{Param, Range, Scope, Statement};
use super::reader_registry::CancelToken;
use super::session::{Session, SessionEnd};

/// Progress-handler tick, in SQLite VM instructions: the clock is read this
/// often by a statement that is not a scan window.
const TICK_OPS: i32 = 1000;
/// The tick of a filtered scan window, which is the one statement whose rows
/// can be slow: the overrun past the statement budget is up to one tick of
/// wall time, and a worst-case row (a `LIKE` over a 4 KB path) is some 43
/// operations and 3 ms on a fast machine. A thousand operations were about
/// 70 ms of overrun, a hundred are a few rows. The handler's own cost (one
/// clock read) is nothing next to such a row. Other statements keep
/// [`TICK_OPS`]: their rows are cheap, and a spent budget must not cut them
/// before they step a row.
const WINDOW_TICK_OPS: i32 = 100;
/// `TICK_OPS` in units of `WINDOW_TICK_OPS`: how many handler calls make one
/// ordinary tick.
const TICKS_PER_ORDINARY: u32 = (TICK_OPS / WINDOW_TICK_OPS) as u32;
const _: () = assert!(WINDOW_TICK_OPS > 0 && TICK_OPS % WINDOW_TICK_OPS == 0);
/// More rows than the ledger's own ceiling (L1): never a reason to read on.
pub(super) const LEDGER_ROWS_MAX: usize = 4096;

/// Candidates the duplicate lookup may examine for one event, at most. One
/// value for every page and client: a row's `possible_duplicate` is a fact of
/// the store, never of the page size. A page's total is therefore at most its
/// rows times `DUPLICATE_PROBE_CAP + 1` index entries (about 51 000 for the
/// default 200), and the statement budget and the query deadline cut a slower
/// page short, with the rows read so far.
pub(super) const DUPLICATE_PROBE_CAP: usize = 256;

const WHY_NONE: u8 = 0;
const WHY_CANCELLED: u8 = 1;
const WHY_STATEMENT: u8 = 2;
const WHY_DEADLINE: u8 = 3;

/// Why a statement or the query stopped early.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Stop {
    Cancelled,
    /// The statement ran past its budget.
    Statement,
    /// The query ran past its deadline.
    Deadline,
    /// A writer's commit held the file past the short busy wait.
    Busy,
    /// Anything else: the file is not readable.
    Fail {
        reason: String,
        retry: bool,
    },
}

pub(super) fn classify_error(e: &rusqlite::Error) -> Stop {
    let code = match e {
        rusqlite::Error::SqliteFailure(f, _) => f.code,
        _ => {
            return Stop::Fail {
                reason: e.to_string(),
                retry: false,
            }
        }
    };
    match code {
        ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => Stop::Busy,
        // A hot journal a read-only connection cannot roll back, or a file
        // that vanished under us: worth another try.
        ErrorCode::ReadOnly | ErrorCode::CannotOpen => Stop::Fail {
            reason: e.to_string(),
            retry: true,
        },
        _ => Stop::Fail {
            reason: e.to_string(),
            retry: false,
        },
    }
}

/// Cancel, statement budget and deadline for one query.
pub(super) struct Control {
    token: CancelToken,
    base: Instant,
    statement_start_ns: Arc<AtomicU64>,
    why: Arc<AtomicU8>,
    /// Handler calls since the statement began, and whether the statement
    /// checks its budget at every one (see [`WINDOW_TICK_OPS`]).
    calls: Arc<AtomicU32>,
    fine: Arc<AtomicBool>,
    budget: Duration,
    deadline: Duration,
    /// What the progress handler enforces now: the page's, or a validation's.
    live_budget_ns: Arc<AtomicU64>,
    live_deadline_ns: Arc<AtomicU64>,
}

/// The least a statement of the schema check may run, whatever the page
/// budget: the check is a fixed handful of statements over a bounded catalog,
/// and a budget a test shrinks to nothing is meant for the page statements.
const VALIDATION_FLOOR: Duration = Duration::from_millis(100);

fn ns(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

impl Control {
    pub(super) fn new(token: &CancelToken, limits: &Limits) -> Self {
        Self {
            token: token.clone(),
            base: Instant::now(),
            statement_start_ns: Arc::new(AtomicU64::new(0)),
            why: Arc::new(AtomicU8::new(WHY_NONE)),
            calls: Arc::new(AtomicU32::new(0)),
            fine: Arc::new(AtomicBool::new(false)),
            budget: limits.statement_budget,
            deadline: limits.query_deadline,
            live_budget_ns: Arc::new(AtomicU64::new(ns(limits.statement_budget))),
            live_deadline_ns: Arc::new(AtomicU64::new(ns(limits.query_deadline))),
        }
    }

    /// Interrupts a running statement at the budget, the deadline or a
    /// cancel, and records which.
    pub(super) fn install(&self, conn: &mut Connection) -> rusqlite::Result<()> {
        let token = self.token.clone();
        let base = self.base;
        let start = Arc::clone(&self.statement_start_ns);
        let why = Arc::clone(&self.why);
        let (calls, fine) = (Arc::clone(&self.calls), Arc::clone(&self.fine));
        let (budget, deadline) = (
            Arc::clone(&self.live_budget_ns),
            Arc::clone(&self.live_deadline_ns),
        );
        conn.progress_handler(
            WINDOW_TICK_OPS,
            Some(move || {
                // Every call checks the statement budget; cancel and the
                // deadline are read at the ordinary tick only, as before.
                let call = calls.fetch_add(1, Ordering::Relaxed) + 1;
                let ordinary = call % TICKS_PER_ORDINARY == 0;
                if !ordinary && !fine.load(Ordering::Relaxed) {
                    return false;
                }
                let now = ns(base.elapsed());
                let reason = if ordinary && token.is_cancelled() {
                    WHY_CANCELLED
                } else if now.saturating_sub(start.load(Ordering::Relaxed))
                    > budget.load(Ordering::Relaxed)
                {
                    WHY_STATEMENT
                } else if ordinary && now > deadline.load(Ordering::Relaxed) {
                    WHY_DEADLINE
                } else {
                    return false;
                };
                why.store(reason, Ordering::SeqCst);
                true
            }),
        )
    }

    /// The schema check's terms: its own statement budget, and no query
    /// deadline (the deadline is for the page).
    pub(super) fn validating(&self) {
        let floor = self.budget.max(VALIDATION_FLOOR);
        self.live_budget_ns.store(ns(floor), Ordering::Relaxed);
        self.live_deadline_ns.store(u64::MAX, Ordering::Relaxed);
    }

    /// Back to the page's terms.
    pub(super) fn paging(&self) {
        self.live_budget_ns
            .store(ns(self.budget), Ordering::Relaxed);
        self.live_deadline_ns
            .store(ns(self.deadline), Ordering::Relaxed);
    }

    pub(super) fn begin_statement(&self) {
        self.why.store(WHY_NONE, Ordering::SeqCst);
        self.calls.store(0, Ordering::Relaxed);
        self.fine.store(false, Ordering::Relaxed);
        self.statement_start_ns
            .store(ns(self.base.elapsed()), Ordering::Relaxed);
    }

    /// The statement just begun reads the clock at every
    /// [`WINDOW_TICK_OPS`] (a filtered scan window): for the statement budget
    /// only, which is what bounds how long the file is held.
    pub(super) fn fine_ticks(&self) {
        self.fine.store(true, Ordering::Relaxed);
    }

    pub(super) fn cancelled(&self) -> bool {
        self.token.is_cancelled()
    }

    pub(super) fn deadline_passed(&self) -> bool {
        self.base.elapsed() >= self.deadline
    }

    /// What an error from a statement means.
    pub(super) fn stop_for(&self, e: &rusqlite::Error) -> Stop {
        let interrupted = matches!(
            e,
            rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::OperationInterrupted
        );
        if !interrupted {
            return classify_error(e);
        }
        match self.why.load(Ordering::SeqCst) {
            WHY_STATEMENT => Stop::Statement,
            WHY_DEADLINE => Stop::Deadline,
            _ => Stop::Cancelled,
        }
    }
}

/// The longest text the reader keeps of any stored field, in characters: the
/// writer's own longest cap (a process path). A malformed file can hold a
/// value of any size; SQL cuts it to one more than this before it reaches
/// Rust, and the row is marked [`EventView::truncated`].
pub(super) const FIELD_CAP: usize = super::caps::PROCESS_PATH;

/// `column`, cut by SQLite to `FIELD_CAP + 1` characters (or bytes, for a
/// blob): the copy into Rust is bounded whatever the stored value.
fn bounded(column: &str) -> String {
    format!("substr({column}, 1, {})", FIELD_CAP + 1)
}

/// Lossy text: a crafted file with invalid UTF-8 must not break a read. A
/// value past [`FIELD_CAP`] is cut and sets `cut`.
fn text(row: &Row<'_>, i: usize, cut: &mut bool) -> rusqlite::Result<Option<String>> {
    Ok(match row.get_ref(i)? {
        ValueRef::Null => None,
        ValueRef::Text(b) | ValueRef::Blob(b) => {
            let lossy = String::from_utf8_lossy(b);
            Some(match lossy.char_indices().nth(FIELD_CAP) {
                Some((end, _)) => {
                    *cut = true;
                    lossy[..end].to_owned()
                }
                None => lossy.into_owned(),
            })
        }
        ValueRef::Integer(n) => Some(n.to_string()),
        ValueRef::Real(f) => Some(f.to_string()),
    })
}

fn event_from_row(row: &Row<'_>) -> rusqlite::Result<EventView> {
    let mut cut = false;
    let c = &mut cut;
    let mut view = EventView {
        id: row.get(0)?,
        ts_ms: row.get(1)?,
        decided_ts_ms: row.get(2)?,
        process_path: text(row, 3, c)?,
        dst_host: text(row, 4, c)?,
        dst_ip: text(row, 5, c)?,
        dst_port: row.get(6)?,
        protocol: text(row, 7, c)?,
        action: text(row, 8, c)?.unwrap_or_default(),
        answered_by: text(row, 9, c)?.unwrap_or_default(),
        rule_name: text(row, 10, c)?,
        rule_hash: text(row, 11, c)?,
        rule_class: text(row, 12, c)?,
        repeat_count: row.get(13)?,
        src_port: row.get(14)?,
        src_ip: text(row, 15, c)?,
        prompt_outcome: text(row, 16, c)?,
        possible_duplicate: row.get::<_, i64>(17)? != 0,
        truncated: false,
    };
    view.truncated = cut;
    Ok(view)
}

fn event_columns() -> String {
    let text = ["process_path", "dst_host", "dst_ip"]
        .map(bounded)
        .join(", ");
    let more = ["protocol", "action", "answered_by", "rule_name"]
        .map(bounded)
        .join(", ");
    let tail = ["rule_class"].map(bounded).join(", ");
    let last = ["src_ip", "prompt_outcome"].map(bounded).join(", ");
    format!(
        "id, ts_ms, decided_ts_ms, {text}, dst_port, {more}, \
         lower(hex({hash})), {tail}, repeat_count, src_port, {last}",
        hash = bounded("rule_hash")
    )
}

/// `possible_duplicate`, with the view's lookup bounded. The view examines
/// every event within two seconds of a prompt (or every prompt within two
/// seconds of a ping): tens of thousands in a burst, per returned row. First
/// count those candidates with an unfiltered index range capped at
/// [`DUPLICATE_PROBE_CAP`] + 1 entries (cost bounded whatever the burst); past
/// the cap the lookup is not run and the flag is **true**: it says "possible",
/// and a pair cannot be ruled out without the scan. Within the cap it is the
/// view's own answer.
fn possible_duplicate_sql(cap: usize) -> String {
    let limit = cap + 1;
    // Only a prompt (an outcome) or a ping (no outcome and no decision) can
    // be half of a pair: any other row keeps the view's answer, which is no.
    format!(
        "CASE WHEN CASE \
             WHEN h.prompt_outcome IS NOT NULL \
             THEN (SELECT count(*) FROM (SELECT 1 FROM events x \
                   WHERE x.ts_ms BETWEEN h.decided_ts_ms - 2000 AND h.decided_ts_ms + 2000 \
                   LIMIT {limit})) \
             WHEN h.decided_ts_ms IS NULL \
             THEN (SELECT count(*) FROM (SELECT 1 FROM events x \
                   WHERE x.prompt_outcome IS NOT NULL \
                   AND x.decided_ts_ms BETWEEN h.ts_ms - 2000 AND h.ts_ms + 2000 \
                   LIMIT {limit})) \
             ELSE 0 END > {cap} \
         THEN 1 ELSE h.possible_duplicate END"
    )
}

/// One statement's rows and why it ended early, if it did.
pub(super) struct Chunk {
    pub rows: Vec<EventView>,
    pub stop: Option<Stop>,
}

/// The page statements. A keyset seek on `(ts_ms, id)` is two statements,
/// because SQLite cannot use `(ts_ms, id) < (?, ?)` as an index range over
/// `events_ts` (its implicit rowid): it would walk every row tied at the
/// cursor's instant on every page. Each of the two is a pure index range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Seek {
    /// The newest events.
    Head,
    /// Older events at the cursor's own instant (`id` below the cursor's).
    Ties,
    /// Events at earlier instants.
    Older,
}

/// The seek's `WHERE`. With a range, `Head` and `Older` also stop at its start
/// and `Head` at its end (`to` exclusive, `from` inclusive); `Ties` stays at
/// one instant already inside the range. Each is a pure range on `events_ts`.
fn seek_where(seek: Seek, ranged: bool) -> &'static str {
    match (seek, ranged) {
        (Seek::Head, false) => "",
        (Seek::Head, true) => "WHERE ts_ms < ?2 AND ts_ms >= ?3",
        (Seek::Ties, _) => "WHERE ts_ms = ?1 AND id < ?2",
        (Seek::Older, false) => "WHERE ts_ms < ?1",
        (Seek::Older, true) => "WHERE ts_ms < ?1 AND ts_ms >= ?3",
    }
}

fn seek_limit(seek: Seek) -> &'static str {
    match seek {
        Seek::Head => "?1",
        Seek::Ties => "?3",
        Seek::Older => "?2",
    }
}

/// How many parameters the seek binds; a filter's follow.
fn seek_param_count(seek: Seek, ranged: bool) -> usize {
    match (seek, ranged) {
        (Seek::Head, false) => 1,
        (Seek::Older, false) => 2,
        _ => 3,
    }
}

/// The seek's parameters, in the order [`seek_where`] and [`seek_limit`] number
/// them: Head `limit` (+ `to`, `from`); Ties `ts`, `id`, `limit`; Older `ts`,
/// `limit` (+ `from`).
fn seek_params(seek: Seek, after: (i64, i64), limit: usize, range: Option<Range>) -> Vec<Param> {
    let limit = Param::Int(i64::try_from(limit).unwrap_or(i64::MAX));
    let mut params = match seek {
        Seek::Head => vec![limit],
        Seek::Ties => vec![Param::Int(after.0), Param::Int(after.1), limit],
        Seek::Older => vec![Param::Int(after.0), limit],
    };
    if let Some(r) = range {
        match seek {
            Seek::Head => params.extend([Param::Int(r.to_ms), Param::Int(r.from_ms)]),
            Seek::Ties => {}
            Seek::Older => params.push(Param::Int(r.from_ms)),
        }
    }
    params
}

pub(super) fn events_sql(seek: Seek, cap: usize) -> String {
    events_sql_ranged(seek, cap, false)
}

/// [`events_sql`], narrowed to a time range when `ranged`. Unranged, the text
/// is today's, byte for byte.
pub(super) fn events_sql_ranged(seek: Seek, cap: usize, ranged: bool) -> String {
    format!(
        "SELECT {columns}, {flag} FROM history_events h {filter} \
         ORDER BY ts_ms DESC, id DESC LIMIT {limit}",
        columns = event_columns(),
        flag = possible_duplicate_sql(cap),
        filter = seek_where(seek, ranged),
        limit = seek_limit(seek)
    )
}

/// The filtered page's first statement: `ts_ms`, `id` and whether the row
/// matches, for up to `limit` rows of the seek's range, read from the base
/// table through the `events_ts` range (not the `history_events` view, whose
/// duplicate lookup the match does not need). The seek's parameters come
/// first, then the filter's.
pub(super) fn window_statement(
    seek: Seek,
    after: (i64, i64),
    limit: usize,
    scope: &Scope,
) -> Statement {
    let range = scope.range();
    let mut params = seek_params(seek, after, limit, range);
    let first = seek_param_count(seek, range.is_some()) + 1;
    let predicate = scope.predicate(first);
    let (matches, filter_params) = match predicate {
        Some(p) => (p.sql, p.params),
        None => ("1".to_owned(), Vec::new()),
    };
    params.extend(filter_params);
    let filter = seek_where(seek, range.is_some());
    let gap = if filter.is_empty() { "" } else { " " };
    Statement {
        sql: format!(
            "SELECT ts_ms, id, ({matches}) AS m FROM events{gap}{filter} \
             ORDER BY ts_ms DESC, id DESC LIMIT {limit}",
            limit = seek_limit(seek)
        ),
        params,
    }
}

/// The filtered page's second statement: the full rows of the matched ids,
/// from the view, in page order. An id evicted since the window statement is
/// simply absent. The caller bounds `ids` (at most the page limit plus one).
pub(super) fn fetch_statement(cap: usize, ids: &[i64]) -> Statement {
    let marks: Vec<String> = (1..=ids.len()).map(|n| format!("?{n}")).collect();
    Statement {
        sql: format!(
            "SELECT {columns}, {flag} FROM history_events h WHERE id IN ({marks}) \
             ORDER BY ts_ms DESC, id DESC",
            columns = event_columns(),
            flag = possible_duplicate_sql(cap),
            marks = marks.join(", ")
        ),
        params: ids.iter().map(|id| Param::Int(*id)).collect(),
    }
}

/// One statement's rows into `chunk`.
fn run_events(
    conn: &Connection,
    ctl: &Control,
    seek: Seek,
    after: (i64, i64),
    (n, cap): (usize, usize),
    chunk: &mut Chunk,
) -> Result<(), rusqlite::Error> {
    let limit = i64::try_from(n).unwrap_or(i64::MAX);
    let mut stmt = conn.prepare(&events_sql(seek, cap))?;
    ctl.begin_statement();
    let mut rows = match seek {
        Seek::Head => stmt.query(rusqlite::params![limit])?,
        Seek::Ties => stmt.query(rusqlite::params![after.0, after.1, limit])?,
        Seek::Older => stmt.query(rusqlite::params![after.0, limit])?,
    };
    while let Some(row) = rows.next()? {
        chunk.rows.push(event_from_row(row)?);
    }
    Ok(())
}

/// Up to `n` events older than `after` (newest first): the ties at its
/// instant, then earlier instants, each its own statement and so its own
/// short lock. Rows read before an interruption are kept.
pub(super) fn events_chunk(
    conn: &Connection,
    ctl: &Control,
    after: Option<(i64, i64)>,
    n: usize,
    cap: usize,
) -> Chunk {
    let mut chunk = Chunk {
        rows: Vec::new(),
        stop: None,
    };
    let steps: &[Seek] = if after.is_some() {
        &[Seek::Ties, Seek::Older]
    } else {
        &[Seek::Head]
    };
    for seek in steps {
        let want = n - chunk.rows.len();
        if want == 0 || ctl.cancelled() {
            break;
        }
        if let Err(e) = run_events(
            conn,
            ctl,
            *seek,
            after.unwrap_or((0, 0)),
            (want, cap),
            &mut chunk,
        ) {
            chunk.stop = Some(ctl.stop_for(&e));
            break;
        }
        if !conn.is_autocommit() {
            chunk.stop = Some(Stop::Fail {
                reason: "a read transaction was left open".into(),
                retry: false,
            });
            break;
        }
    }
    chunk
}

/// One row a window statement stepped: its key, and whether the filter matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Stepped {
    pub ts_ms: i64,
    pub id: i64,
    pub matched: bool,
}

/// What a filtered read's window statements stepped, in `(ts_ms, id)` order,
/// and why they ended early, if they did. Rows are pushed as they are
/// stepped, so an interruption keeps every row before it.
pub(super) struct Window {
    pub rows: Vec<Stepped>,
    pub stop: Option<Stop>,
}

fn run_window(
    conn: &Connection,
    ctl: &Control,
    seek: Seek,
    after: (i64, i64),
    n: usize,
    scope: &Scope,
    window: &mut Window,
) -> Result<(), rusqlite::Error> {
    let st = window_statement(seek, after, n, scope);
    let mut stmt = conn.prepare(&st.sql)?;
    ctl.begin_statement();
    ctl.fine_ticks();
    let mut rows = stmt.query(rusqlite::params_from_iter(st.params.iter()))?;
    while let Some(row) = rows.next()? {
        window.rows.push(Stepped {
            ts_ms: row.get(0)?,
            id: row.get(1)?,
            // The expression is NULL for a NULL column: not a match.
            matched: row.get::<_, Option<i64>>(2)? == Some(1),
        });
    }
    Ok(())
}

/// Up to `n` index entries older than `after`, as [`events_chunk`] reads
/// events: the ties at its instant, then earlier instants, each its own
/// statement.
pub(super) fn window_chunk(
    conn: &Connection,
    ctl: &Control,
    after: Option<(i64, i64)>,
    n: usize,
    scope: &Scope,
) -> Window {
    let mut window = Window {
        rows: Vec::new(),
        stop: None,
    };
    let steps: &[Seek] = if after.is_some() {
        &[Seek::Ties, Seek::Older]
    } else {
        &[Seek::Head]
    };
    for seek in steps {
        let want = n - window.rows.len();
        if want == 0 || ctl.cancelled() {
            break;
        }
        let after = after.unwrap_or((0, 0));
        if let Err(e) = run_window(conn, ctl, *seek, after, want, scope, &mut window) {
            window.stop = Some(ctl.stop_for(&e));
            break;
        }
        if !conn.is_autocommit() {
            window.stop = Some(Stop::Fail {
                reason: "a read transaction was left open".into(),
                retry: false,
            });
            break;
        }
    }
    window
}

/// The full rows of the matched `keys`, newest first. A key that is gone (an
/// eviction since the window statement) is simply absent, and so is a row
/// that now holds one of its ids under another timestamp: event ids are reused
/// after an eviction (no AUTOINCREMENT), so the id alone is not the row. Only
/// a row whose whole `(ts_ms, id)` the window stepped is delivered.
pub(super) fn fetch_events(
    conn: &Connection,
    ctl: &Control,
    cap: usize,
    keys: &[(i64, i64)],
) -> Result<Vec<EventView>, Stop> {
    let ids: Vec<i64> = keys.iter().map(|k| k.1).collect();
    let mut rows = run(conn, ctl, || {
        let st = fetch_statement(cap, &ids);
        let mut stmt = conn.prepare(&st.sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(st.params.iter()), event_from_row)?;
        rows.collect::<rusqlite::Result<Vec<EventView>>>()
    })?;
    rows.retain(|r| keys.contains(&(r.ts_ms, r.id)));
    Ok(rows)
}

fn finish_statement<T>(
    conn: &Connection,
    ctl: &Control,
    result: rusqlite::Result<T>,
) -> Result<T, Stop> {
    let value = result.map_err(|e| ctl.stop_for(&e))?;
    // No transaction may outlive a statement: the lock would block a commit.
    if conn.is_autocommit() {
        Ok(value)
    } else {
        Err(Stop::Fail {
            reason: "a read transaction was left open".into(),
            retry: false,
        })
    }
}

fn run<T>(
    conn: &Connection,
    ctl: &Control,
    body: impl FnOnce() -> rusqlite::Result<T>,
) -> Result<T, Stop> {
    if ctl.cancelled() {
        return Err(Stop::Cancelled);
    }
    ctl.begin_statement();
    finish_statement(conn, ctl, body())
}

/// The earliest surviving event: the retention floor.
pub(super) fn floor(conn: &Connection, ctl: &Control) -> Result<Option<i64>, Stop> {
    run(conn, ctl, || {
        conn.query_row("SELECT min(ts_ms) FROM events", [], |r| r.get(0))
    })
}

/// The earliest start of any ledger row.
pub(super) fn ledger_start(conn: &Connection, ctl: &Control) -> Result<Option<i64>, Stop> {
    run(conn, ctl, || {
        conn.query_row(
            "SELECT min(m) FROM (SELECT min(start_ms) AS m FROM gaps \
             UNION ALL SELECT min(start_ms) FROM sessions)",
            [],
            |r| r.get(0),
        )
    })
}

pub(super) fn watermark(conn: &Connection, ctl: &Control) -> Result<Option<i64>, Stop> {
    run(conn, ctl, || super::session::read_watermark(conn))
}

/// Gap rows overlapping `[lo, hi]`, newest start first. `gaps` has no index
/// on its bounds: this scans it, bounded by the ledger ceiling (L1) and the
/// statement budget.
pub(super) fn gaps_overlapping(
    conn: &Connection,
    ctl: &Control,
    lo: i64,
    hi: i64,
) -> Result<Vec<Gap>, Stop> {
    run(conn, ctl, || {
        let mut stmt = conn.prepare(
            "SELECT start_ms, end_ms, start_exact, cause, count FROM gaps \
             WHERE end_ms >= ?1 AND start_ms <= ?2 ORDER BY start_ms DESC, id DESC LIMIT ?3",
        )?;
        let limit = i64::try_from(LEDGER_ROWS_MAX).unwrap_or(i64::MAX);
        let rows = stmt.query_map(rusqlite::params![lo, hi, limit], |r| {
            let cause: String = r.get(3)?;
            let count: i64 = r.get(4)?;
            Ok(Gap {
                start_ms: r.get(0)?,
                end_ms: r.get(1)?,
                start_exact: r.get::<_, i64>(2)? != 0,
                // The schema's CHECK keeps this to the known causes.
                cause: GapCause::parse(&cause).unwrap_or(GapCause::Uncertain),
                count: u64::try_from(count).unwrap_or(1),
            })
        })?;
        rows.collect()
    })
}

fn end_kind(text: Option<&str>) -> Option<SessionEnd> {
    [SessionEnd::Clean, SessionEnd::Disabled, SessionEnd::Unclean]
        .into_iter()
        .find(|k| Some(k.as_str()) == text)
}

/// Session rows overlapping `[lo, hi]`, newest first. An open session
/// (`end_ms` NULL) always overlaps what follows its start.
pub(super) fn sessions_overlapping(
    conn: &Connection,
    ctl: &Control,
    lo: i64,
    hi: i64,
) -> Result<Vec<Session>, Stop> {
    run(conn, ctl, || {
        let mut stmt = conn.prepare(
            "SELECT start_ms, end_ms, end_kind FROM sessions \
             WHERE start_ms <= ?2 AND (end_ms IS NULL OR end_ms >= ?1) \
             ORDER BY start_ms DESC, id DESC LIMIT ?3",
        )?;
        let limit = i64::try_from(LEDGER_ROWS_MAX).unwrap_or(i64::MAX);
        let rows = stmt.query_map(rusqlite::params![lo, hi, limit], |r| {
            let kind: Option<String> = r.get(2)?;
            Ok(Session {
                start_ms: r.get(0)?,
                end_ms: r.get(1)?,
                end: end_kind(kind.as_deref()),
            })
        })?;
        rows.collect()
    })
}

/// A statement that is not rows: the schema checks of [`super::reader_open`].
pub(super) fn scalar_i64(conn: &Connection, ctl: &Control, sql: &str) -> Result<i64, Stop> {
    run(conn, ctl, || conn.query_row(sql, [], |r| r.get(0)))
}
