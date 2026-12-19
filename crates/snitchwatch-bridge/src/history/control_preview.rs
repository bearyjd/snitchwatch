//! PR 10: preview. Counts what a clear or delete would remove and issues a
//! token bound to the connection that requested it and the current history
//! generation.
//!
//! The scan is advisory and bounded the way the reader is: windows of ids,
//! each statement cut at 100 ms in autocommit, no lock held between
//! statements, on a read-only connection that holds a **reader slot** (so a
//! control operation's quiesce cancels it). The authoritative checksum is
//! recomputed at confirm, with the writer stopped.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::Connection;

use super::control::{ControlGate, Refused};
use super::reader_registry::{NotAdmitted, ReaderTicket};

/// Live preview tokens across the gate, and within a single connection.
pub const MAX_TOKENS: usize = 4;
const MAX_TOKENS_PER_SESSION: usize = 2;
/// Ids per statement window.
const CHUNK: i64 = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    /// Events that a clear would remove (repeats counted).
    pub count: u64,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    /// An estimate: the size of the store file.
    pub approx_bytes: u64,
    /// A tombstone of a removal that did not finish is still on disk: its
    /// rows are counted above (unless it could not be scanned, then the
    /// count is short) and a clear or delete removes it.
    pub leftover: bool,
    pub token: TokenId,
}

/// What the previewed rows add up to; compared again at confirm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Checksum {
    pub rows: i64,
    pub id_sum: i64,
    pub repeat_sum: i64,
    /// Sum of one term per row that binds its id to its timestamp
    /// ([`ROW_TERM_SQL`]): a reused id that now carries another timestamp (the
    /// writer deleted rows and new events took their ids), timestamps swapped
    /// between rows, or one moved by a multiple of the modulus, all move it.
    pub row_sum: i64,
}

/// One row's term of [`Checksum::row_sum`]. `ts_ms` is unbounded and SQLite's
/// integer `SUM` errors on overflow, so the term is reduced modulo the prime
/// `p = 1000000007` (each is below `p`): the id, as a multiplier that is never
/// zero mod `p`, times a mix of three base-`p` limbs of the timestamp (so a
/// shift by `p` changes it too). Every product stays below 2^63.
const ROW_TERM_SQL: &str = "(((id % 1000000006) + 1) * \
     ((ts_ms % 1000000007 + (ts_ms / 1000000007 % 1000000007) * 65599 \
       + (ts_ms / 1000000007 / 1000000007 % 1000000007) * 7) % 1000000007) % 1000000007)";

pub(super) struct Scan {
    pub max_id: i64,
    pub checksum: Checksum,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    /// Stored size of the scanned rows, an estimate; only a filtered scan
    /// (PR 10b) measures it.
    pub bytes: u64,
}

/// Which events a scan counts: `from <= ts_ms < to`, an absent bound open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Filter {
    pub from: Option<i64>,
    pub to: Option<i64>,
}

/// What a token is authority for. Every confirm checks the kind: a clear or
/// delete spends only an `All` token, a range delete only a `Range`, a
/// retention reduction only a `Retention` (PR 10b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TokenScope {
    All,
    Range {
        from_ms: i64,
        to_ms: i64,
    },
    /// The cutoff is fixed at the preview: confirm never reads the clock.
    Retention {
        cutoff_ms: i64,
        /// The retention the preview was made against, and the lower one it
        /// is for.
        prior_days: u16,
        days: u16,
    },
}

impl TokenScope {
    pub(super) fn filter(self) -> Filter {
        match self {
            Self::All => Filter::default(),
            Self::Range { from_ms, to_ms } => Filter {
                from: Some(from_ms),
                to: Some(to_ms),
            },
            Self::Retention { cutoff_ms, .. } => Filter {
                from: None,
                to: Some(cutoff_ms),
            },
        }
    }
}

/// What a preview saw of the tombstone, checked again at confirm before the
/// tombstone is unlinked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Leftover {
    /// None was there: one that appears since is a change.
    Absent,
    /// One was there that could not be scanned: finishing it needs no
    /// recheck, so a retry can still start.
    Unchecked,
    /// One was there and these rows were counted.
    Counted(Checksum),
}

pub(super) struct Token {
    pub scope: TokenScope,
    pub generation: u64,
    pub max_id: i64,
    pub checksum: Checksum,
    pub leftover: Leftover,
}

/// The handler keeps the guard until the connection closes. Queued jobs
/// receive clones of the handle instead, so they cannot keep its tokens alive.
pub struct PreviewSessionGuard(PreviewSession);

impl PreviewSessionGuard {
    pub fn handle(&self) -> PreviewSession {
        self.0.clone()
    }
}

impl Drop for PreviewSessionGuard {
    fn drop(&mut self) {
        self.0.gate.0.tokens.close(&self.0.owner);
    }
}

/// A server-side handle for one connection, bound to the gate that minted it.
#[derive(Clone)]
pub struct PreviewSession {
    pub(super) gate: ControlGate,
    owner: Arc<SessionOwner>,
}

#[derive(Default)]
struct SessionOwner {
    // Every access holds the gate's token mutex.
    closed: AtomicBool,
}

impl ControlGate {
    /// Opens a session for a connection. Keep the returned guard with the
    /// connection and pass only its handle to workers.
    pub fn open_preview_session(&self) -> PreviewSessionGuard {
        PreviewSessionGuard(PreviewSession {
            gate: self.clone(),
            owner: Arc::new(SessionOwner::default()),
        })
    }
}

impl PreviewSession {
    pub(super) fn check_open(&self) -> Result<(), Refused> {
        self.gate.0.tokens.check_open(&self.owner)
    }

    pub(super) fn issue_token(&self, token: Token) -> Result<TokenId, Refused> {
        self.gate
            .0
            .tokens
            .issue(&self.owner, token, self.gate.0.limits.token_ttl)
    }

    pub(super) fn take_token(&self, id: TokenId) -> Result<Token, Refused> {
        self.gate.0.tokens.take(
            &self.owner,
            id,
            self.gate.0.generation.current(),
            self.gate.0.limits.token_ttl,
        )
    }
}

struct Entry {
    id: TokenId,
    owner: Arc<SessionOwner>,
    issued: Instant,
    token: Token,
}

impl Entry {
    fn is_live(&self, generation: u64, ttl: Duration) -> bool {
        self.token.generation == generation && self.issued.elapsed() <= ttl
    }
}

#[derive(Default)]
pub(super) struct Tokens(Mutex<Vec<Entry>>);

impl Tokens {
    fn close(&self, owner: &Arc<SessionOwner>) {
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        owner.closed.store(true, Ordering::Relaxed);
        entries.retain(|entry| !Arc::ptr_eq(&entry.owner, owner));
    }

    fn check_open(&self, owner: &SessionOwner) -> Result<(), Refused> {
        let _lock = self.0.lock().unwrap_or_else(|e| e.into_inner());
        ensure_open(owner)
    }

    fn issue(
        &self,
        owner: &Arc<SessionOwner>,
        token: Token,
        ttl: Duration,
    ) -> Result<TokenId, Refused> {
        let mut live = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // The connection may have closed during the scan.
        ensure_open(owner)?;
        live.retain(|entry| entry.is_live(token.generation, ttl));
        if live.len() >= MAX_TOKENS
            || live
                .iter()
                .filter(|entry| Arc::ptr_eq(&entry.owner, owner))
                .count()
                >= MAX_TOKENS_PER_SESSION
        {
            return Err(Refused::Busy);
        }
        let id = loop {
            let id = TokenId(rand::random());
            if live.iter().all(|entry| entry.id != id) {
                break id;
            }
        };
        live.push(Entry {
            id,
            owner: owner.clone(),
            issued: Instant::now(),
            token,
        });
        Ok(id)
    }

    fn take(
        &self,
        owner: &Arc<SessionOwner>,
        id: TokenId,
        generation: u64,
        ttl: Duration,
    ) -> Result<Token, Refused> {
        let mut live = self.0.lock().unwrap_or_else(|e| e.into_inner());
        ensure_open(owner)?;
        let at = live
            .iter()
            .position(|entry| Arc::ptr_eq(&entry.owner, owner) && entry.id == id)
            .ok_or(Refused::StaleToken)?;
        let entry = live.swap_remove(at);
        entry
            .is_live(generation, ttl)
            .then_some(entry.token)
            .ok_or(Refused::StaleToken)
    }
}

fn ensure_open(owner: &SessionOwner) -> Result<(), Refused> {
    if owner.closed.load(Ordering::Relaxed) {
        Err(Refused::StaleToken)
    } else {
        Ok(())
    }
}

/// Asked between statements and from the progress handler.
pub(super) type Cancelled = Arc<dyn Fn() -> bool + Send + Sync>;

/// Why a scan gave no answer.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ScanError {
    Cancelled,
    /// The store was locked by a writer (`SQLITE_BUSY`/`SQLITE_LOCKED`): the
    /// history is not broken, the scan lost a race and may be retried.
    Contended,
    Failed(String),
}

impl From<ScanError> for Refused {
    fn from(error: ScanError) -> Self {
        match error {
            ScanError::Cancelled | ScanError::Contended => Refused::Busy,
            ScanError::Failed(reason) => Refused::Unavailable(reason),
        }
    }
}

pub(super) fn sql(e: rusqlite::Error) -> ScanError {
    match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
            ScanError::Contended
        }
        _ => ScanError::Failed(e.to_string()),
    }
}

/// Scans `events` with `id <= upto` (the current max when `None`), window by
/// window. Each statement is cut after `budget` (never, when `None`) or on
/// `cancelled`.
pub(super) fn scan_events(
    conn: &mut Connection,
    upto: Option<i64>,
    cancelled: Cancelled,
    budget: Option<Duration>,
) -> Result<Scan, ScanError> {
    scan_events_in(conn, upto, Filter::default(), cancelled, budget)
}

/// [`scan_events`] counting only the events `filter` admits.
pub(super) fn scan_events_in(
    conn: &mut Connection,
    upto: Option<i64>,
    filter: Filter,
    cancelled: Cancelled,
    budget: Option<Duration>,
) -> Result<Scan, ScanError> {
    let window = Arc::new(Mutex::new(Instant::now()));
    let (flag, started) = (cancelled.clone(), window.clone());
    conn.progress_handler(
        1000,
        Some(move || {
            flag()
                || started
                    .lock()
                    .map_or(true, |at| budget.is_some_and(|b| at.elapsed() > b))
        }),
    )
    .map_err(sql)?;
    let newest: i64 = conn
        .query_row("SELECT COALESCE(MAX(id), 0) FROM events", [], |r| r.get(0))
        .map_err(sql)?;
    // Never past the newest stored row: ids above it hold nothing, and a
    // bound that the newest rows have since fallen below must not outlive them.
    let max_id = upto.map_or(newest, |max| max.min(newest));
    let mut scan = Scan {
        max_id,
        checksum: Checksum::default(),
        from_ms: None,
        to_ms: None,
        bytes: 0,
    };
    let mut low = 0;
    while low < max_id {
        if cancelled() {
            return Err(ScanError::Cancelled);
        }
        *window.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        let high = (low + CHUNK).min(max_id);
        add_window(conn, &mut scan, filter, (low, high))?;
        low = high;
    }
    conn.progress_handler(0, None::<fn() -> bool>)
        .map_err(sql)?;
    Ok(scan)
}

fn add_window(
    conn: &Connection,
    scan: &mut Scan,
    filter: Filter,
    (low, high): (i64, i64),
) -> Result<(), ScanError> {
    // Only a filtered scan (a scoped preview) measures bytes.
    let bytes = if filter == Filter::default() {
        "0".to_owned()
    } else {
        format!("SUM({})", super::measure::row_bytes_sql())
    };
    let (rows, ids, repeats, stamps, from, to, size): (
        i64,
        i64,
        i64,
        i64,
        Option<i64>,
        Option<i64>,
        Option<i64>,
    ) = conn
        .query_row(
            &format!(
                "SELECT COUNT(*), COALESCE(SUM(id), 0), COALESCE(SUM(repeat_count), 0), \
                 COALESCE(SUM({ROW_TERM_SQL}), 0), MIN(ts_ms), MAX(ts_ms), {bytes} FROM events \
                 WHERE id > ?1 AND id <= ?2 AND (?3 IS NULL OR ts_ms >= ?3) \
                 AND (?4 IS NULL OR ts_ms < ?4)"
            ),
            rusqlite::params![low, high, filter.from, filter.to],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .map_err(|e| {
            if e.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) {
                ScanError::Cancelled
            } else {
                sql(e)
            }
        })?;
    let sum = &mut scan.checksum;
    sum.rows += rows;
    sum.id_sum += ids;
    sum.repeat_sum += repeats;
    sum.row_sum = sum.row_sum.wrapping_add(stamps);
    scan.from_ms = [scan.from_ms, from].into_iter().flatten().min();
    scan.to_ms = [scan.to_ms, to].into_iter().flatten().max();
    scan.bytes += u64::try_from(size.unwrap_or(0)).unwrap_or(0);
    Ok(())
}

fn empty_scan() -> Scan {
    Scan {
        max_id: 0,
        checksum: Checksum::default(),
        from_ms: None,
        to_ms: None,
        bytes: 0,
    }
}

/// At confirm, before the tombstone is unlinked: it still holds the rows the
/// preview counted. Runs with the readers quiesced, so it is not bounded.
pub(super) fn recheck_tombstone(location: &super::Location, token: &Token) -> Result<(), Refused> {
    let path = location.dir().join(super::control_files::TOMBSTONE);
    check_tombstone_sidecars(&path)?;
    let present = path.symlink_metadata().is_ok();
    let want = match (token.leftover, present) {
        (Leftover::Unchecked, _) | (Leftover::Absent, false) => return Ok(()),
        (Leftover::Absent, true) => return Err(Refused::Changed),
        (Leftover::Counted(want), _) => want,
    };
    let have = if present {
        let mut conn = crate::sqlite_file::open_owner_only_readonly(&path)
            .map_err(|e| Refused::Unavailable(e.to_string()))?;
        scan_events(&mut conn, None, Arc::new(|| false), None)
            .map_err(Refused::from)?
            .checksum
    } else {
        Checksum::default()
    };
    if have == want {
        Ok(())
    } else {
        Err(Refused::Changed)
    }
}

fn check_tombstone_sidecars(path: &Path) -> Result<(), Refused> {
    // These SQLite names are outside the cleanup allowlist and may outlast
    // the tombstone itself.
    crate::sqlite_file::refuse_unsafe_sidecars(path).map_err(|error| {
        let guidance = if matches!(error, crate::sqlite_file::OpenError::Refused(_)) {
            ". Stop the bridge that owns history before removing the entry by hand"
        } else {
            ""
        };
        Refused::Unavailable(format!("{error}{guidance}"))
    })
}

/// Why a tombstone beside a store could not be checked, and what removes it.
fn unchecked_reason(meta: &std::fs::Metadata) -> &'static str {
    use std::os::unix::fs::MetadataExt;

    if meta.nlink() > 1 {
        "history.db.deleting could not be checked. Stop the bridge that owns history or wait \
         for it to exit, then restart the bridge to retry removal. Another link may keep its \
         rows. If removal keeps failing, stop the bridge and remove the leftover by hand"
    } else {
        "history.db.deleting could not be checked. Stop the bridge that owns history or wait \
         for it to exit, then restart the bridge to retry removal. If removal keeps failing, \
         stop the bridge and remove the leftover by hand"
    }
}

impl ControlGate {
    /// Scans one file with a reader slot's cancel token; a missing file is
    /// an empty scan.
    fn scan_file(&self, ticket: &ReaderTicket, path: &Path) -> Result<Scan, Refused> {
        self.scan_file_in(ticket, path, Filter::default(), None)
    }

    /// [`scan_file`](Self::scan_file) counting only what `filter` admits.
    pub(super) fn scan_file_in(
        &self,
        ticket: &ReaderTicket,
        path: &Path,
        filter: Filter,
        upto: Option<i64>,
    ) -> Result<Scan, Refused> {
        match crate::sqlite_file::open_owner_only_readonly(path) {
            Ok(mut conn) => {
                let _ = conn.busy_timeout(Duration::from_millis(20));
                let cancel = ticket.cancel_token();
                cancel.attach(conn.get_interrupt_handle());
                let seen = cancel.clone();
                scan_events_in(
                    &mut conn,
                    upto,
                    filter,
                    Arc::new(move || seen.is_cancelled()),
                    Some(self.0.limits.statement),
                )
                .map_err(Refused::from)
            }
            Err(crate::sqlite_file::OpenError::Io(e))
                if e.kind() == std::io::ErrorKind::NotFound =>
            {
                Ok(empty_scan())
            }
            Err(e) => Err(Refused::Unavailable(e.to_string())),
        }
    }

    /// The tombstone's scan, if there is one. With no store beside it, one
    /// that cannot be scanned (a second link, a failure, a timeout) is
    /// reported unchecked and uncounted rather than refused: the delete that
    /// `DataLeft` says to retry must be able to start. Beside a store the
    /// preview is refused, so no clear unlinks rows it never counted.
    fn scan_tombstone(
        &self,
        ticket: &ReaderTicket,
        location: &super::Location,
        store_present: bool,
    ) -> Result<(Scan, Leftover), Refused> {
        let path = location.dir().join(super::control_files::TOMBSTONE);
        check_tombstone_sidecars(&path)?;
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok((empty_scan(), Leftover::Absent));
            }
            Err(error) => return Err(Refused::Unavailable(error.to_string())),
        };
        if !meta.is_file() {
            return Err(Refused::Unavailable(
                super::control_files::FilesError::UnsafeLeftover(super::control_files::TOMBSTONE)
                    .to_string(),
            ));
        }
        match self.scan_file(ticket, &path) {
            Ok(scan) => {
                let counted = Leftover::Counted(scan.checksum);
                Ok((scan, counted))
            }
            Err(Refused::Busy) if ticket.cancel_token().is_cancelled() => Err(Refused::Busy),
            Err(Refused::Busy | Refused::Unavailable(_)) if !store_present => {
                Ok((empty_scan(), Leftover::Unchecked))
            }
            Err(Refused::Busy | Refused::Unavailable(_)) => {
                Err(Refused::Unavailable(unchecked_reason(&meta).into()))
            }
            Err(other) => Err(other),
        }
    }
}

impl PreviewSession {
    /// Counts what a clear would remove: the store and a tombstone beside
    /// it. Takes a reader slot while it scans, so a control operation sees
    /// it (and cancels it); changes no row, pins nothing and numbers
    /// nothing. It may run [`recover`](super::control_files::recover) and
    /// resume recording, as any first use of the gate does (the writer lock
    /// is taken lazily).
    pub fn preview(&self) -> Result<Preview, Refused> {
        self.check_open()?;
        let gate = &self.gate;
        let location = &gate.owned_location()?;
        let ticket = gate.0.registry.try_acquire().map_err(|e| match e {
            NotAdmitted::Busy => Refused::Busy,
            NotAdmitted::ControlOperation => Refused::InProgress,
        })?;
        let generation = gate.0.generation.current();
        let db = location.db_path();
        let tomb = location.dir().join(super::control_files::TOMBSTONE);
        let approx_bytes = [&db, &tomb]
            .iter()
            .map(|p| std::fs::symlink_metadata(p).map_or(0, |m| m.len()))
            .sum();
        let store = gate.scan_file(&ticket, &db)?;
        let (left, leftover) =
            gate.scan_tombstone(&ticket, location, db.symlink_metadata().is_ok())?;
        let rows = |s: &Scan| u64::try_from(s.checksum.repeat_sum).unwrap_or(0);
        // Legacy live stores and tombstones can contain separate copies of
        // the same rows. Both files are checked and both copies can be removed.
        let count = rows(&store) + rows(&left);
        let token = self.issue_token(Token {
            scope: TokenScope::All,
            generation,
            max_id: store.max_id,
            checksum: store.checksum,
            leftover,
        })?;
        Ok(Preview {
            count,
            from_ms: [store.from_ms, left.from_ms].into_iter().flatten().min(),
            to_ms: [store.to_ms, left.to_ms].into_iter().flatten().max(),
            approx_bytes,
            leftover: leftover != Leftover::Absent,
            token,
        })
    }
}
