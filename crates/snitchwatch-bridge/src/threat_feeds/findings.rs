//! Bounded ring of findings, in memory only.
//!
//! The cap is [`FINDINGS_CAP`]. Daemon pings repeat events, so the same
//! (feed, entry, destination, program) bumps a count instead of adding a row;
//! when full, the finding seen least recently goes.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

pub const FINDINGS_CAP: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionSummary {
    pub process: String,
    pub process_path: Option<String>,
    pub dst_ip: String,
    pub dst_host: String,
    pub dst_port: u16,
    pub protocol: String,
    pub action: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    /// Assigned by the ring; ignored on input.
    pub id: u64,
    pub feed_id: String,
    pub feed_name: String,
    /// The feed entry that matched, as text (`1.10.16.0/20` or one address).
    pub matched_entry: String,
    /// When the matching list was last fetched, Unix ms.
    pub list_updated_ms: i64,
    pub first_seen_ms: i64,
    pub last_seen_ms: i64,
    pub count: u32,
    pub connection: ConnectionSummary,
}

#[derive(Debug, Default)]
pub struct Ring {
    items: VecDeque<Finding>,
    next_id: u64,
}

fn same(a: &Finding, b: &Finding) -> bool {
    a.feed_id == b.feed_id
        && a.matched_entry == b.matched_entry
        && a.connection.dst_ip == b.connection.dst_ip
        && program(a) == program(b)
}

fn program(f: &Finding) -> &str {
    f.connection
        .process_path
        .as_deref()
        .unwrap_or(&f.connection.process)
}

impl Ring {
    pub fn record(&mut self, mut finding: Finding) {
        if let Some(old) = self.items.iter_mut().find(|old| same(old, &finding)) {
            old.count = old.count.saturating_add(1);
            old.last_seen_ms = old.last_seen_ms.max(finding.last_seen_ms);
            old.list_updated_ms = finding.list_updated_ms;
            old.connection = finding.connection;
            return;
        }
        self.next_id += 1;
        finding.id = self.next_id;
        finding.count = 1;
        self.items.push_back(finding);
        if self.items.len() > FINDINGS_CAP {
            if let Some(oldest) = self
                .items
                .iter()
                .enumerate()
                .min_by_key(|(_, f)| (f.last_seen_ms, f.id))
                .map(|(i, _)| i)
            {
                self.items.remove(oldest);
            }
        }
    }

    /// Most recently seen first.
    pub fn snapshot(&self) -> Vec<Finding> {
        let mut all: Vec<Finding> = self.items.iter().cloned().collect();
        all.sort_by(|a, b| (b.last_seen_ms, b.id).cmp(&(a.last_seen_ms, a.id)));
        all
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }
}
