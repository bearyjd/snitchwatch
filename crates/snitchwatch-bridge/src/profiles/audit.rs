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
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileRef {
    pub id: String,
    pub name: String,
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
pub fn profile_ref(_id: &str, _name: &str) -> Option<ProfileRef> {
    todo!()
}

pub fn sanitise_name(_raw: &str) -> String {
    todo!()
}

pub fn sanitise_network(_raw: &str) -> String {
    todo!()
}

pub fn sanitise_reason(_raw: &str) -> String {
    todo!()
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
        todo!()
    }

    /// Parses and validates a saved file, trimming it to the caps.
    pub fn parse(_bytes: &[u8], _now_ms: i64) -> io::Result<Self> {
        todo!()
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

    pub fn set_network_ids(&mut self, _ids: NetworkIds) {
        todo!()
    }

    /// Appends a record under the next seq (the one in `record` is
    /// ignored); returns that seq.
    pub fn push(&mut self, _record: Record, _now_ms: i64) -> u64 {
        todo!()
    }

    /// Inserts a record whose seq the producer allocated, in seq order.
    /// `false` (and nothing changes) when that seq is already in the ring.
    pub fn insert_by_seq(&mut self, _record: Record, _now_ms: i64) -> bool {
        todo!()
    }

    /// Drops records older than 90 days, then the oldest beyond 200.
    pub fn trim(&mut self, _now_ms: i64) {
        todo!()
    }

    /// Blanks `network` on every record.
    pub fn strip_network_all(&mut self) {
        todo!()
    }

    /// Up to `limit` (clamped to 1..=100) records older than `before_seq`,
    /// newest first.
    pub fn page(&self, _before_seq: Option<u64>, _limit: usize) -> Page {
        todo!()
    }

    /// The file's bytes, at most `cap`: while over it, the oldest record is
    /// dropped from the ring and the file serialised again.
    pub fn to_bytes_within(&mut self, _cap: usize) -> io::Result<Vec<u8>> {
        todo!()
    }
}

/// Replaces the file at `path` with `bytes` when it is missing or is a
/// regular file of the bridge's own with one link. Mode and size are not
/// reasons to refuse; the new file is 0600.
pub fn replace_bridge_owned(_path: &std::path::Path, _bytes: &[u8]) -> Result<(), ReplaceError> {
    todo!()
}

/// [`replace_bridge_owned`] as if the bridge ran as `euid`.
pub(crate) fn replace_as(
    _path: &std::path::Path,
    _bytes: &[u8],
    _euid: u32,
) -> Result<(), ReplaceError> {
    todo!()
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
        todo!()
    }

    pub fn load(_path: PathBuf, _now_ms: i64) -> Self {
        todo!()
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

    pub fn reason(&self) -> Option<&'static str> {
        self.reason
    }

    /// Trims, then writes the file (not when it was unreadable at load).
    pub fn save(&mut self, _now_ms: i64) {
        todo!()
    }

    /// [`Ring::push`] then [`AuditStore::save`].
    pub fn append(&mut self, _record: Record, _now_ms: i64) -> u64 {
        todo!()
    }

    /// Writes the ring over a file that could not be used, through
    /// [`replace_bridge_owned`]; on success saving is allowed again.
    pub fn save_replacing(&mut self, _now_ms: i64) -> Result<(), ReplaceError> {
        todo!()
    }
}

#[cfg(test)]
#[path = "audit_tests.rs"]
mod tests;
