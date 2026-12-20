//! Opt-in, in-memory process details. Incoming protobuf fields are borrowed
//! only while building a bounded, display-safe, redacted entry.
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};

use serde::{Deserialize, Serialize};
use snitchwatch_proto::protocol::Connection;
use tokio::time::Instant;

mod router;
mod settings;
mod store;
#[cfg(test)]
mod tests;

pub use router::ProcessDetailsRouter;
pub use settings::{Consent, CONSENT_TEXT_ID, FILE_NAME};
pub(crate) use store::Store;

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    Prompt,
    Event,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TreeOrder {
    SelfFirst,
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeEntry {
    pub path: String,
    pub pid: u32,
}

/// A detached reply value, containing no fields that the requesting peer may
/// not see. Debug formatting is deliberately unavailable.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    pub pid: u32,
    pub observed_ms: i64,
    pub source: Source,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tree: Option<Vec<TreeEntry>>,
    pub tree_order: TreeOrder,
    pub tree_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    pub args_truncated: bool,
    pub args_omitted: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub redactions: usize,
    pub rules_version: String,
    pub withheld: Vec<String>,
}

pub enum Lookup {
    Off,
    NotRetained,
    Details(Details),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub enabled: bool,
    pub consent: Option<Consent>,
    pub persistent: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Epoch(u64);

pub(crate) struct Prepared {
    epoch: Epoch,
    uid: u32,
    value: Details,
}

#[derive(Default)]
struct State {
    epoch: u64,
    saved: Option<Consent>,
    persistent: bool,
    store: Store,
}

pub struct ProcessDetails {
    /// Zero when off, so the common path never takes a lock or inspects argv.
    enabled_epoch: AtomicU64,
    state: Mutex<State>,
    file: Option<PathBuf>,
    /// Only settings mutations take this. Filesystem I/O never holds state.
    changes: Mutex<()>,
    wake_expiry: tokio::sync::Notify,
}

impl ProcessDetails {
    /// Read consent on a blocking thread or during startup.
    pub fn load(directory: Option<&Path>) -> Self {
        let file = directory.map(|directory| directory.join(FILE_NAME));
        let (saved, persistent) = match file.as_deref().map(settings::load) {
            Some(Ok(saved)) => (saved, true),
            Some(Err(_)) => {
                tracing::warn!("could not read saved process-details settings");
                (None, false)
            }
            None => (None, false),
        };
        let epoch = u64::from(saved.is_some());
        Self {
            enabled_epoch: AtomicU64::new(epoch),
            state: Mutex::new(State {
                epoch,
                saved,
                persistent,
                store: Store::default(),
            }),
            file,
            changes: Mutex::new(()),
            wake_expiry: tokio::sync::Notify::new(),
        }
    }

    pub fn settings(&self) -> Settings {
        let state = lock(&self.state);
        Settings {
            enabled: state.saved.is_some(),
            consent: state.saved.clone(),
            persistent: state.persistent,
        }
    }

    /// Settings updates can perform filesystem I/O. Call on a blocking thread.
    pub fn enable(&self, text_id: &str, uid: Option<u32>, now_ms: i64) -> io::Result<()> {
        if text_id != CONSENT_TEXT_ID || now_ms < 0 {
            return Err(crate::state_file::invalid(
                "invalid process-details consent",
            ));
        }
        let _changes = lock(&self.changes);
        let saved = Consent {
            text_id: text_id.to_owned(),
            accepted_by_uid: settings::trusted_uid(uid),
            accepted_ms: now_ms,
        };
        if let Some(path) = &self.file {
            settings::save(path, Some(&saved))?;
        }
        let mut state = lock(&self.state);
        if state.saved.is_none() {
            state.epoch = state.epoch.wrapping_add(1).max(1);
            self.enabled_epoch.store(state.epoch, Ordering::Release);
        }
        state.saved = Some(saved);
        state.persistent = self.file.is_some();
        Ok(())
    }

    /// Clear live details before attempting to save Off.
    pub fn disable(&self) -> io::Result<()> {
        let _changes = lock(&self.changes);
        {
            let mut state = lock(&self.state);
            self.enabled_epoch.store(0, Ordering::Release);
            state.saved = None;
            state.persistent = false;
            state.store = Store::default();
        }
        if let Some(path) = &self.file {
            settings::save(path, None)?;
            lock(&self.state).persistent = true;
        }
        Ok(())
    }

    pub(crate) fn capture_epoch(&self) -> Option<Epoch> {
        let epoch = self.enabled_epoch.load(Ordering::Acquire);
        (epoch != 0).then_some(Epoch(epoch))
    }

    pub(crate) fn insert(&self, row_id: &str, prepared: Prepared) {
        let mut state = lock(&self.state);
        if state.saved.is_some() && prepared.epoch.0 == state.epoch {
            let previous = state.store.next_expiration();
            state
                .store
                .insert(row_id.to_owned(), prepared, Instant::now());
            let deadline_changed = state.store.next_expiration() != previous;
            drop(state);
            if deadline_changed {
                // A stored notification also wakes a worker that has not
                // yet reached its empty-store wait.
                self.wake_expiry.notify_one();
            }
        }
    }

    pub(crate) fn remove(&self, row_id: &str) {
        lock(&self.state).store.remove(row_id);
    }

    /// Run for the lifetime of the bridge so idle entries expire too.
    pub async fn expire_entries(&self) {
        loop {
            let next = {
                let mut state = lock(&self.state);
                state.store.expire(Instant::now());
                state.store.next_expiration()
            };
            if let Some(next) = next {
                tokio::select! {
                    _ = tokio::time::sleep_until(next) => {}
                    _ = self.wake_expiry.notified() => {}
                }
            } else {
                self.wake_expiry.notified().await;
            }
        }
    }

    pub fn lookup(&self, row_id: &str, peer_uid: Option<u32>) -> Lookup {
        let mut state = lock(&self.state);
        if state.saved.is_none() {
            return Lookup::Off;
        }
        let Some(details) = state.store.get(row_id, Instant::now()) else {
            return Lookup::NotRetained;
        };
        let reason = match settings::trusted_uid(peer_uid) {
            Some(uid) if uid == details.uid => return Lookup::Details(details.value.clone()),
            Some(_) => ["args:otherUser", "cwd:otherUser", "tree:otherUser"],
            None => ["args:unknownPeer", "cwd:unknownPeer", "tree:unknownPeer"],
        };
        let value = &details.value;
        Lookup::Details(Details {
            pid: value.pid,
            observed_ms: value.observed_ms,
            source: value.source,
            tree: None,
            tree_order: TreeOrder::Unknown,
            tree_truncated: false,
            args: None,
            args_truncated: false,
            args_omitted: 0,
            cwd: None,
            redactions: 0,
            rules_version: value.rules_version.clone(),
            withheld: reason.map(str::to_owned).to_vec(),
        })
    }
}

pub(crate) fn prepare(
    epoch: Epoch,
    connection: &Connection,
    home: Option<&str>,
    source: Source,
    observed_ms: i64,
) -> Prepared {
    use crate::redact::{self, MAX_CWD_CHARS, MAX_PATH_CHARS, MAX_TREE_ENTRIES};
    let redacted = redact::redact_argv(&connection.process_args, home);
    let mut withheld = redacted.withheld;
    if connection.process_args.is_empty() {
        withheld.push("args:notSent");
    }
    let args = (!connection.process_args.is_empty() && !withheld.contains(&"args:redactionFailed"))
        .then_some(redacted.args);
    let path = |raw: &str, cap: usize| -> String {
        redact::redact_text(raw, home).chars().take(cap).collect()
    };
    let cwd = if connection.process_cwd.is_empty() {
        withheld.push("cwd:notSent");
        None
    } else {
        Some(path(&connection.process_cwd, MAX_CWD_CHARS))
    };
    let tree = if connection.process_tree.is_empty() {
        withheld.push("tree:notSent");
        None
    } else {
        Some(
            connection
                .process_tree
                .iter()
                .take(MAX_TREE_ENTRIES)
                .map(|item| TreeEntry {
                    path: path(&item.key, MAX_PATH_CHARS),
                    pid: item.value,
                })
                .collect(),
        )
    };
    let tree_order = match connection.process_tree.first() {
        Some(item) if item.value == connection.process_id => TreeOrder::SelfFirst,
        _ => TreeOrder::Unknown,
    };
    Prepared {
        epoch,
        uid: connection.user_id,
        value: Details {
            pid: connection.process_id,
            observed_ms,
            source,
            tree,
            tree_order,
            tree_truncated: connection.process_tree.len() > MAX_TREE_ENTRIES,
            args,
            args_truncated: redacted.args_truncated,
            args_omitted: redacted.args_omitted,
            cwd,
            redactions: redacted.redactions,
            rules_version: redacted.rules_version.to_owned(),
            withheld: withheld.into_iter().map(str::to_owned).collect(),
        },
    }
}
