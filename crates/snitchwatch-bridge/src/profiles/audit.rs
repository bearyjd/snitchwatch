//! The profile transition audit: record types, the file codec and a bounded
//! ring (P07-1b; spec `2026-12-19-p07-profile-transition-audit-log.md`).
//!
//! A pure, synchronous data layer. No task, channel or hook uses it yet.
//!
//! The file is `<state>/profile_audit.json`, read and written only through
//! [`crate::state_file`]. At most [`MAX_RECORDS`] records are kept, none older
//! than [`MAX_AGE_DAYS`], and the file is at most [`MAX_FILE_BYTES`]: the
//! writer serialises and, while the result is over the cap, drops the oldest
//! record and serialises again (the `rule_hits_file` rule), so what is saved
//! always loads back. Fields this bridge doesn't know are ignored; a higher
//! `v` is refused.
//!
//! A file that can't be read is left alone: the ring stays in memory, nothing
//! is written this run, and [`AuditStore::persistent`] is false. Only the
//! replace primitive ([`replace_bridge_owned`]) may overwrite it, and only
//! when it is a regular file of the bridge's own with a single link.
//!
//! Logs name only an error kind, never a record, a name or a network id.

use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::sqlite_file::{file_problem, FileFacts};
use crate::state_file::{self, invalid};
use crate::translator::display::strip_display_hazards;

pub const AUDIT_FILE_NAME: &str = "profile_audit.json";
pub const FORMAT_VERSION: u32 = 1;
pub const MAX_RECORDS: usize = 200;
pub const MAX_AGE_DAYS: i64 = 90;
pub const MAX_AGE_MS: i64 = MAX_AGE_DAYS * 24 * 60 * 60 * 1000;
/// The read cap and the size every write stays within.
pub const MAX_FILE_BYTES: u64 = 512 * 1024;
/// Profile name, network id and consent text id, in characters.
pub const MAX_NAME_CHARS: usize = 64;
pub const MAX_NETWORK_CHARS: usize = 64;
/// Matches `MAX_DAEMON_TEXT_CHARS` in `profiles/enforcer.rs`.
pub const MAX_REASON_CHARS: usize = 200;
pub const MAX_PAGE_LIMIT: usize = 100;

pub const UNREADABLE_REASON: &str = "the saved profile history couldn't be read";
pub const SAVE_FAILED_REASON: &str = "the profile history couldn't be saved";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Activated,
    Deactivated,
    ManualChoiceCleared,
    Startup,
    Enforced,
    Cleared,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Trigger {
    Manual,
    Network,
    ProfileDeleted,
    Startup,
    Enforcement,
}

/// A profile as the log names it. Built only by [`profile_ref`], so its id is
/// always one [`Ring::parse`] accepts; a loaded file's ids are checked there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileRef {
    id: String,
    name: String,
}

impl ProfileRef {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnforcementSummary {
    pub installed: u32,
    pub not_enforced: u32,
    pub pending: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_sample: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub seq: u64,
    pub at_ms: i64,
    pub kind: Kind,
    pub from: Option<ProfileRef>,
    pub to: Option<ProfileRef>,
    pub trigger: Trigger,
    pub network: Option<String>,
    pub actor_uid: Option<u32>,
    pub enforcement: Option<EnforcementSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_before: Option<u64>,
}

/// The consent record for network ids, kept in the same file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkIds {
    pub enabled: bool,
    pub consent_text_id: Option<String>,
    pub accepted_ms: Option<i64>,
    pub accepted_by_uid: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileIn {
    v: u32,
    next_seq: u64,
    #[serde(default)]
    network_ids: NetworkIds,
    records: Vec<Record>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileOut<'a> {
    v: u32,
    next_seq: u64,
    network_ids: &'a NetworkIds,
    records: &'a [Record],
}

/// One page of the log, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub records: Vec<Record>,
    /// Pass as `before_seq` for the next (older) page; `None` at the end.
    pub next_before_seq: Option<u64>,
}

/// Why [`replace_bridge_owned`] didn't replace the file.
#[derive(Debug)]
pub enum ReplaceError {
    /// The file is not the bridge's own regular, single-link file; it was
    /// left untouched.
    Unsafe(&'static str),
    Io(io::Error),
}

/// `ProfileRef` for a profile id (1 to 64 of `[A-Za-z0-9_-]`); `None` for
/// any other id. The name is sanitised and cut.
pub fn profile_ref(id: &str, name: &str) -> Option<ProfileRef> {
    valid_id(id).then(|| ProfileRef {
        id: id.to_string(),
        name: sanitise_name(name),
    })
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Display hazards removed, then cut to `max` characters.
fn clean(raw: &str, max: usize) -> String {
    strip_display_hazards(raw).chars().take(max).collect()
}

pub fn sanitise_name(raw: &str) -> String {
    clean(raw, MAX_NAME_CHARS)
}

pub fn sanitise_network(raw: &str) -> String {
    clean(raw, MAX_NETWORK_CHARS)
}

pub fn sanitise_reason(raw: &str) -> String {
    clean(raw, MAX_REASON_CHARS)
}

/// Cuts every text field of `record` to its cap. Idempotent.
fn normalise(record: &mut Record) {
    for profile in record.from.iter_mut().chain(record.to.iter_mut()) {
        profile.name = sanitise_name(&profile.name);
    }
    if let Some(network) = &mut record.network {
        *network = sanitise_network(network);
    }
    if let Some(sample) = record
        .enforcement
        .as_mut()
        .and_then(|e| e.reason_sample.as_mut())
    {
        *sample = sanitise_reason(sample);
    }
}

fn validate(record: &Record) -> io::Result<()> {
    for profile in record.from.iter().chain(record.to.iter()) {
        if !valid_id(&profile.id) {
            return Err(invalid("a record has an invalid profile id"));
        }
    }
    Ok(())
}

/// The records and counters of the log, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ring {
    records: Vec<Record>,
    next_seq: u64,
    network_ids: NetworkIds,
}

impl Default for Ring {
    fn default() -> Self {
        Self::new()
    }
}

impl Ring {
    pub fn new() -> Self {
        Self {
            records: Vec::new(),
            next_seq: 1,
            network_ids: NetworkIds::default(),
        }
    }

    /// Parses and validates a saved file, trimming it to the caps.
    pub fn parse(bytes: &[u8], now_ms: i64) -> io::Result<Self> {
        let file: FileIn = serde_json::from_slice(bytes)
            .map_err(|e| invalid(format!("couldn't parse the file: {e}")))?;
        if file.v != FORMAT_VERSION {
            return Err(invalid(format!("unsupported version {}", file.v)));
        }
        let mut ring = Self {
            records: file.records,
            next_seq: file.next_seq,
            network_ids: file.network_ids,
        };
        ring.network_ids.consent_text_id = ring
            .network_ids
            .consent_text_id
            .take()
            .map(|id| sanitise_name(&id));
        let mut last = 0;
        for record in &mut ring.records {
            validate(record)?;
            if record.seq <= last {
                return Err(invalid("the records' seqs don't rise"));
            }
            last = record.seq;
            normalise(record);
        }
        ring.next_seq = ring.next_seq.max(last.saturating_add(1)).max(1);
        ring.trim(now_ms);
        Ok(ring)
    }

    pub fn records(&self) -> &[Record] {
        &self.records
    }

    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    pub fn network_ids(&self) -> &NetworkIds {
        &self.network_ids
    }

    pub fn set_network_ids(&mut self, mut ids: NetworkIds) {
        ids.consent_text_id = ids.consent_text_id.map(|id| sanitise_name(&id));
        self.network_ids = ids;
    }

    /// Appends a record under the next seq (the one in `record` is
    /// ignored); returns that seq.
    pub fn push(&mut self, mut record: Record, now_ms: i64) -> u64 {
        let seq = self.next_seq;
        self.next_seq = seq.saturating_add(1);
        record.seq = seq;
        normalise(&mut record);
        self.records.push(record);
        self.trim(now_ms);
        seq
    }

    /// Inserts a record whose seq the producer allocated, in seq order.
    /// `false` (and nothing changes) when that seq is already in the ring.
    pub fn insert_by_seq(&mut self, mut record: Record, now_ms: i64) -> bool {
        let at = match self.records.binary_search_by_key(&record.seq, |r| r.seq) {
            Ok(_) => return false,
            Err(at) => at,
        };
        self.next_seq = self.next_seq.max(record.seq.saturating_add(1));
        normalise(&mut record);
        self.records.insert(at, record);
        self.trim(now_ms);
        true
    }

    /// Drops records older than 90 days, then the oldest beyond 200.
    pub fn trim(&mut self, now_ms: i64) {
        let oldest = now_ms.saturating_sub(MAX_AGE_MS);
        self.records.retain(|r| r.at_ms >= oldest);
        let excess = self.records.len().saturating_sub(MAX_RECORDS);
        self.records.drain(..excess);
    }

    /// Keeps only the records `keep` accepts.
    pub fn retain(&mut self, keep: impl FnMut(&Record) -> bool) {
        self.records.retain(keep);
    }

    /// Blanks `network` on every record.
    pub fn strip_network_all(&mut self) {
        for record in &mut self.records {
            record.network = None;
        }
    }

    /// Up to `limit` (clamped to 1..=100) records older than `before_seq`,
    /// newest first.
    pub fn page(&self, before_seq: Option<u64>, limit: usize) -> Page {
        let limit = limit.clamp(1, MAX_PAGE_LIMIT);
        let older: Vec<&Record> = self
            .records
            .iter()
            .rev()
            .filter(|r| before_seq.is_none_or(|before| r.seq < before))
            .collect();
        let records: Vec<Record> = older.iter().take(limit).map(|r| (*r).clone()).collect();
        let next_before_seq = (older.len() > records.len())
            .then(|| records.last().map(|r| r.seq))
            .flatten();
        Page {
            records,
            next_before_seq,
        }
    }

    /// The file's bytes, at most `cap`: while over it, the oldest record is
    /// dropped from the ring and the file serialised again.
    pub fn to_bytes_within(&mut self, cap: usize) -> io::Result<Vec<u8>> {
        loop {
            let bytes = serde_json::to_vec(&FileOut {
                v: FORMAT_VERSION,
                next_seq: self.next_seq,
                network_ids: &self.network_ids,
                records: &self.records,
            })?;
            if bytes.len() <= cap {
                return Ok(bytes);
            }
            if self.records.is_empty() {
                return Err(invalid("the history file is over its size cap"));
            }
            self.records.remove(0);
        }
    }
}

/// Replaces the file at `path` with `bytes` when it is missing or is a
/// regular file of the bridge's own with one link. Mode and size are not
/// reasons to refuse; the new file is 0600.
pub fn replace_bridge_owned(path: &Path, bytes: &[u8]) -> Result<(), ReplaceError> {
    replace_as(path, bytes, state_file::effective_uid())
}

/// [`replace_bridge_owned`] as if the bridge ran as `euid`.
///
/// `state_file::write` alone refuses only a non-regular file, so the owner and
/// the link count are checked here, on the path itself (no symlink followed),
/// with the same `file_problem` the readers use.
pub(crate) fn replace_as(path: &Path, bytes: &[u8], euid: u32) -> Result<(), ReplaceError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            let facts = FileFacts {
                regular: meta.file_type().is_file(),
                uid: meta.uid(),
                links: meta.nlink(),
            };
            if let Some(why) = file_problem(&facts, euid) {
                return Err(ReplaceError::Unsafe(why));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(ReplaceError::Io(e)),
    }
    state_file::write(path, bytes).map_err(ReplaceError::Io)
}

/// The ring plus where it is saved and whether saving works.
#[derive(Debug)]
pub struct AuditStore {
    path: Option<PathBuf>,
    ring: Ring,
    persistent: bool,
    reason: Option<&'static str>,
    read_blocked: bool,
}

impl AuditStore {
    /// No state directory: the ring stays in memory.
    pub fn in_memory() -> Self {
        Self {
            path: None,
            ring: Ring::new(),
            persistent: false,
            reason: None,
            read_blocked: false,
        }
    }

    /// Reads the file. A missing file is an empty log; one that can't be
    /// read leaves an in-memory ring, `persistent() == false`, and no write
    /// this run.
    pub fn load(path: PathBuf, now_ms: i64) -> Self {
        let read = state_file::read(&path, MAX_FILE_BYTES)
            .and_then(|bytes| bytes.map(|b| Ring::parse(&b, now_ms)).transpose());
        let (ring, ok) = match read {
            Ok(ring) => (ring.unwrap_or_default(), true),
            Err(e) => {
                warn!(kind = ?e.kind(), "the profile history file couldn't be read; keeping it in memory only");
                (Ring::new(), false)
            }
        };
        Self {
            path: Some(path),
            ring,
            persistent: ok,
            reason: (!ok).then_some(UNREADABLE_REASON),
            read_blocked: !ok,
        }
    }

    pub fn ring(&self) -> &Ring {
        &self.ring
    }

    pub fn ring_mut(&mut self) -> &mut Ring {
        &mut self.ring
    }

    pub fn persistent(&self) -> bool {
        self.persistent
    }

    /// The file could not be read at load and has not been replaced since,
    /// so plain saves write nothing.
    pub fn read_blocked(&self) -> bool {
        self.read_blocked
    }

    pub fn reason(&self) -> Option<&'static str> {
        self.reason
    }

    /// Trims, then writes the file (not when it was unreadable at load).
    pub fn save(&mut self, now_ms: i64) {
        self.ring.trim(now_ms);
        let Some(path) = self.path.as_deref().filter(|_| !self.read_blocked) else {
            return;
        };
        let written = self
            .ring
            .to_bytes_within(MAX_FILE_BYTES as usize)
            .and_then(|bytes| state_file::write(path, &bytes));
        self.record_write(written);
    }

    /// Notes a write's outcome. One `warn!` per run of failures, naming
    /// only the error kind.
    fn record_write(&mut self, written: io::Result<()>) {
        match written {
            Ok(()) => {
                self.persistent = true;
                self.reason = None;
            }
            Err(e) => {
                if self.persistent {
                    warn!(kind = ?e.kind(), "the profile history couldn't be saved; keeping it in memory");
                }
                self.persistent = false;
                self.reason = Some(SAVE_FAILED_REASON);
            }
        }
    }

    /// [`Ring::push`] then [`AuditStore::save`].
    pub fn append(&mut self, record: Record, now_ms: i64) -> u64 {
        let seq = self.ring.push(record, now_ms);
        self.save(now_ms);
        seq
    }

    /// Writes the ring over a file that could not be used, through
    /// [`replace_bridge_owned`]; on success saving is allowed again.
    pub fn save_replacing(&mut self, now_ms: i64) -> Result<(), ReplaceError> {
        self.ring.trim(now_ms);
        let Some(path) = self.path.clone() else {
            return Ok(());
        };
        let bytes = self
            .ring
            .to_bytes_within(MAX_FILE_BYTES as usize)
            .map_err(ReplaceError::Io)?;
        match replace_bridge_owned(&path, &bytes) {
            Ok(()) => {
                self.read_blocked = false;
                self.record_write(Ok(()));
                Ok(())
            }
            Err(e) => {
                let kind = match &e {
                    ReplaceError::Unsafe(_) => io::ErrorKind::InvalidData,
                    ReplaceError::Io(io) => io.kind(),
                };
                if !self.read_blocked {
                    self.record_write(Err(io::Error::from(kind)));
                }
                Err(e)
            }
        }
    }
}

#[cfg(test)]
#[path = "audit_tests.rs"]
mod tests;
