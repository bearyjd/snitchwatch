//! Bounded ring of findings. Placeholder: implemented after its tests.

use serde::Serialize;

pub const FINDINGS_CAP: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub id: u64,
    pub feed_id: String,
    pub feed_name: String,
    pub matched_entry: String,
    pub list_updated_ms: i64,
    pub first_seen_ms: i64,
    pub last_seen_ms: i64,
    pub count: u32,
    pub connection: ConnectionSummary,
}

#[derive(Debug, Default)]
pub struct Ring {}

impl Ring {
    pub fn record(&mut self, _finding: Finding) {
        todo!()
    }
    pub fn snapshot(&self) -> Vec<Finding> {
        todo!()
    }
    pub fn len(&self) -> usize {
        todo!()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn clear(&mut self) {
        todo!()
    }
}
