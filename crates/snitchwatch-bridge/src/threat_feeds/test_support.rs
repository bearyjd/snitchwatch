//! A fake fetcher and row builder shared by the threat feed tests. No test
//! reaches the network: the service only ever sees a [`FakeFetcher`].

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use super::feeds::FEEDS;
use super::fetch::ThreatFeedFetch;
use crate::ws_messages::ConnectionRow;

pub const FEODO: &str = "https://feodotracker.abuse.ch/downloads/ipblocklist_recommended.txt";
pub const DROP4: &str = "https://www.spamhaus.org/drop/drop_v4.json";
pub const DROP6: &str = "https://www.spamhaus.org/drop/drop_v6.json";

pub const FEODO_BODY: &str = "# Feodo\n50.16.16.211\n198.51.100.7\n";
pub const DROP4_BODY: &str = "{\"cidr\":\"1.10.16.0/20\",\"sblid\":\"SBL1\",\"rir\":\"apnic\"}\n{\"type\":\"metadata\",\"records\":1}\n";
pub const DROP6_BODY: &str =
    "{\"cidr\":\"2001:db8::/32\",\"sblid\":\"SBL2\",\"rir\":\"ripencc\"}\n";

type Reply = Result<Vec<u8>, String>;

#[derive(Default)]
pub struct FakeFetcher {
    script: Mutex<HashMap<String, VecDeque<Reply>>>,
    last: Mutex<HashMap<String, Reply>>,
    calls: Mutex<Vec<String>>,
}

impl FakeFetcher {
    /// All three feeds answering their sample bodies.
    pub fn healthy() -> Arc<Self> {
        let f = Arc::new(Self::default());
        f.set(FEODO, Ok(FEODO_BODY.as_bytes().to_vec()));
        f.set(DROP4, Ok(DROP4_BODY.as_bytes().to_vec()));
        f.set(DROP6, Ok(DROP6_BODY.as_bytes().to_vec()));
        f
    }

    /// From now on `url` answers `result` (until set again).
    pub fn set(&self, url: &str, result: Result<Vec<u8>, String>) {
        self.script.lock().unwrap().remove(url);
        self.last.lock().unwrap().insert(url.to_owned(), result);
    }

    pub fn fail_all(&self, reason: &str) {
        for feed in FEEDS {
            self.set(feed.url, Err(reason.to_owned()));
        }
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    pub fn call_count(&self, url: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|u| *u == url)
            .count()
    }
}

#[async_trait::async_trait]
impl ThreatFeedFetch for FakeFetcher {
    async fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        self.calls.lock().unwrap().push(url.to_owned());
        if let Some(next) = self
            .script
            .lock()
            .unwrap()
            .get_mut(url)
            .and_then(VecDeque::pop_front)
        {
            return next;
        }
        self.last
            .lock()
            .unwrap()
            .get(url)
            .cloned()
            .unwrap_or_else(|| Err("no such fake url".into()))
    }
}

pub fn row(dst_ip: &str) -> ConnectionRow {
    ConnectionRow {
        id: "r1".into(),
        process: "curl".into(),
        process_path: Some("/usr/bin/curl".into()),
        dst_host: "example.test".into(),
        dst_ip: dst_ip.into(),
        dst_port: 443,
        protocol: "tcp".into(),
        src_ip: None,
        src_port: None,
        direction: "outgoing".into(),
        action: Some("allow".into()),
        bytes_sent: 0,
        bytes_received: 0,
        started_at_ms: 1,
        matched_rule: None,
        auto_answer: None,
        answer_deadline_ms: None,
        deferred: false,
        decided_by_default: false,
    }
}
