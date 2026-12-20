//! Bounded redacted entries, indexed by the cache's row IDs.
use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};

use tokio::time::Instant;

use super::{Details, Prepared};
use zeroize::Zeroize;

pub(super) const MAX_ENTRIES: usize = 512;
pub(super) const MAX_BYTES: usize = 2 * 1024 * 1024;
pub(super) const MAX_AGE: Duration = Duration::from_secs(15 * 60);

struct Entry {
    at: Instant,
    len: usize,
    details: Prepared,
}

#[derive(Default)]
pub(crate) struct Store {
    order: VecDeque<String>,
    items: HashMap<String, Entry>,
    bytes: usize,
}

impl Store {
    pub(crate) fn insert(&mut self, row_id: String, details: Prepared, now: Instant) {
        self.expire(now);
        self.remove(&row_id);
        let len = details.value.string_bytes();
        if len > MAX_BYTES {
            return;
        }
        while self.items.len() >= MAX_ENTRIES || self.bytes + len > MAX_BYTES {
            self.pop();
        }
        self.bytes += len;
        self.order.push_back(row_id.clone());
        self.items.insert(
            row_id,
            Entry {
                at: now,
                len,
                details,
            },
        );
    }

    pub(super) fn get(&mut self, row_id: &str, now: Instant) -> Option<&Prepared> {
        self.expire(now);
        self.items.get(row_id).map(|entry| &entry.details)
    }

    fn pop(&mut self) {
        if let Some(id) = self.order.pop_front() {
            self.remove_entry(&id);
        }
    }

    fn remove_entry(&mut self, row_id: &str) -> Option<Entry> {
        let removed = self.items.remove(row_id)?;
        self.bytes -= removed.len;
        Some(removed)
    }

    pub(crate) fn take(&mut self, row_id: &str) -> Option<Prepared> {
        let removed = self.remove_entry(row_id)?;
        self.order.retain(|id| id != row_id);
        Some(removed.details)
    }

    pub(super) fn remove(&mut self, row_id: &str) {
        drop(self.take(row_id));
    }

    pub(super) fn next_expiration(&self) -> Option<Instant> {
        self.order.front().map(|id| self.items[id].at + MAX_AGE)
    }

    pub(super) fn expire(&mut self, now: Instant) {
        while self
            .order
            .front()
            .is_some_and(|id| now.duration_since(self.items[id].at) >= MAX_AGE)
        {
            self.pop();
        }
    }
}

impl Details {
    fn string_bytes(&self) -> usize {
        self.args.iter().flatten().map(String::len).sum::<usize>()
            + self.cwd.as_ref().map_or(0, String::len)
            + self
                .tree
                .iter()
                .flatten()
                .map(|entry| entry.path.len())
                .sum::<usize>()
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        self.value.args.zeroize();
        self.value.cwd.zeroize();
        for entry in self.value.tree.iter_mut().flatten() {
            entry.path.zeroize();
        }
    }
}
