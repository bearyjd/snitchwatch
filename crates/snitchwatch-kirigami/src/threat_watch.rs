//! One desktop notification for new threat-feed findings (slice 2).
//!
//! The bridge keeps findings in memory and answers `threatFeedsFindings` to
//! the asking connection only, so the GUI asks (see [`run`]) and this gate
//! decides what to say. It is pure (the clock is passed in) and Qt-free.
//! What it posts is fixed words and a number: never an address, host,
//! program or feed name, which are untrusted and private.
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;
use snitchwatch_bridge::ws_messages::{ClientMessage, ServerMessage};
use tokio::sync::broadcast::error::RecvError;

use crate::bridge_runtime::BridgeHandles;
use crate::threat_deny::clean;

/// At most one notice per this long; findings in between are told together.
pub(crate) const MIN_GAP: Duration = Duration::from_secs(600);
pub(crate) const POLL_ENABLED: Duration = Duration::from_secs(60);
/// Between asks while the feeds are off or the bridge cannot answer.
pub(crate) const POLL_DISABLED: Duration = Duration::from_secs(300);
const NO_SESSION_RECHECK: Duration = Duration::from_secs(15);
const REPLY_TIMEOUT: Duration = Duration::from_secs(15);
/// Entries remembered as told; the oldest go first.
const MAX_TOLD: usize = 1024;
/// Entries read from one reply (the bridge keeps 200).
const MAX_PER_REPLY: usize = 500;
const KEY_CHARS: usize = 64;

type Key = (String, String);

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Observed {
    /// How many entries the notice to post tells of, if one is due.
    pub post: Option<usize>,
    /// How long to wait before asking again.
    pub delay: Duration,
}

#[derive(Default)]
pub(crate) struct ThreatNotifier {
    told: HashSet<Key>,
    order: VecDeque<Key>,
    last_posted: Option<Instant>,
}

impl ThreatNotifier {
    /// One `threatFeedsFindings` reply. New entries are those whose
    /// (feed id, matched entry) was not told yet. Nothing is told while
    /// `quiet` (silent mode) or inside [`MIN_GAP`] of the last notice; they
    /// stay new, so the next notice counts them.
    pub fn observe(&mut self, reply: &Value, now: Instant, quiet: bool) -> Observed {
        let slow = Observed {
            post: None,
            delay: POLL_DISABLED,
        };
        let enabled = reply["status"]["enabled"].as_bool();
        if reply["outcome"] != "findings" || enabled.is_none() {
            return slow;
        }
        if enabled == Some(false) {
            // Disabling forgets the findings; what comes back later is new.
            self.told.clear();
            self.order.clear();
            return slow;
        }
        let Some(findings) = reply["findings"].as_array() else {
            return slow;
        };
        let mut fresh: Vec<Key> = Vec::new();
        for finding in findings.iter().take(MAX_PER_REPLY) {
            let (Some(feed), Some(entry)) =
                (finding["feedId"].as_str(), finding["matchedEntry"].as_str())
            else {
                continue;
            };
            let key = (clean(feed, KEY_CHARS), clean(entry, KEY_CHARS));
            if !self.told.contains(&key) && !fresh.contains(&key) {
                fresh.push(key);
            }
        }
        let due = !quiet
            && !fresh.is_empty()
            && self
                .last_posted
                .is_none_or(|last| now.saturating_duration_since(last) >= MIN_GAP);
        let post = due.then_some(fresh.len());
        if due {
            self.last_posted = Some(now);
            for key in fresh {
                self.told.insert(key.clone());
                self.order.push_back(key);
            }
            while self.order.len() > MAX_TOLD {
                if let Some(old) = self.order.pop_front() {
                    self.told.remove(&old);
                }
            }
        }
        Observed {
            post,
            delay: POLL_ENABLED,
        }
    }

    #[cfg(test)]
    pub fn told_len(&self) -> usize {
        self.told.len()
    }
}

/// Summary and body of the notice: fixed words and the number of entries.
pub(crate) fn notice_text(count: usize) -> (&'static str, String) {
    let body = if count == 1 {
        "A connection matched a public threat list. Open Threat Feeds to review it. \
         A match is a lead, not proof."
            .to_string()
    } else {
        format!(
            "{count} new connections matched public threat lists. Open Threat Feeds to \
             review them. A match is a lead, not proof."
        )
    };
    ("Snitchwatch \u{2014} threat list match", body)
}

/// The request for findings, as the bridge decodes it.
pub(crate) fn findings_request(id: &str) -> Option<ClientMessage> {
    serde_json::from_value(serde_json::json!({"action": "threatFeedsFindings", "requestId": id}))
        .ok()
}

/// `received` as JSON if it is the findings answer to request `id` on
/// `session`; `None` for anything else (another request, session or message).
pub(crate) fn reply_value(
    received: &crate::bridge_runtime::ReceivedServerMessage,
    session: u64,
    id: &str,
) -> Option<Value> {
    if received.connection_id != session
        || !matches!(&received.message,
            ServerMessage::ThreatFeedsResult { request_id, .. } if request_id == id)
    {
        return None;
    }
    let text = crate::bridge_dispatch::encode_server(&received.message).ok()?;
    serde_json::from_str(&text).ok()
}

/// Ask the bridge for findings now and then, and post the notice the gate
/// allows. Runs for the life of the GUI on the bridge runtime; nothing here
/// touches Qt. Posting is `show_plain` on a scratch thread.
pub(crate) async fn run(handles: BridgeHandles) {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    let mut gate = ThreatNotifier::default();
    let mut delay = POLL_ENABLED;
    loop {
        tokio::time::sleep(delay).await;
        delay = POLL_DISABLED;
        let Some(session) = handles.threat_feeds_session() else {
            // No bridge with the capability yet: looking costs nothing.
            delay = NO_SESSION_RECHECK;
            continue;
        };
        let id = format!("threat-watch-{}", NEXT_ID.fetch_add(1, Ordering::Relaxed));
        let Some(message) = findings_request(&id) else {
            continue;
        };
        // Only what arrives after the ask matters.
        let mut replies = crate::threat_feeds_controller::subscribe_replies();
        if handles.try_send_for_session(session, message).is_err() {
            continue;
        }
        let Some(reply) = await_reply(&mut replies, session, &id).await else {
            continue;
        };
        let quiet = crate::silent_mode::current_choice().is_some();
        let seen = gate.observe(&reply, Instant::now(), quiet);
        delay = seen.delay;
        if let Some(count) = seen.post {
            let (summary, body) = notice_text(count);
            std::thread::spawn(move || crate::pending_notice::show_plain(summary, &body));
        }
    }
}

async fn await_reply(
    replies: &mut tokio::sync::broadcast::Receiver<crate::bridge_runtime::ReceivedServerMessage>,
    session: u64,
    id: &str,
) -> Option<Value> {
    let wait = async {
        loop {
            match replies.recv().await {
                Ok(received) => {
                    if let Some(value) = reply_value(&received, session, id) {
                        return Some(value);
                    }
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return None,
            }
        }
    };
    tokio::time::timeout(REPLY_TIMEOUT, wait)
        .await
        .ok()
        .flatten()
}

#[cfg(test)]
#[path = "threat_watch/tests.rs"]
mod tests;
